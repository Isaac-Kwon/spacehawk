use std::io::{self, BufRead, BufReader, Cursor, PipeWriter, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use hawk_model::json::Json;

use super::calls::MAX_CALLS;
use super::lines::MAX_LINE;
use super::messages::{LEGACY, MODERN};
use super::{Call, ToolError, Tools, serve};
use crate::parse::parse;
use crate::test_rng::Rng;

/// Long enough for a slow machine; only reached when a test fails.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Default)]
struct Fake {
    /// Lets the tool `wait` end without being cancelled.
    release: AtomicBool,
    /// Calls of `wait` that saw the cancellation.
    cancelled: AtomicUsize,
}

impl Tools for Fake {
    fn instructions(&self) -> String {
        "Read\nthis.".to_string()
    }

    fn list(&self) -> Vec<Json> {
        vec![Json::object([("name", "echo".into())])]
    }

    fn call(&self, name: &str, arguments: &Json, call: &dyn Call) -> Result<Json, ToolError> {
        match name {
            "echo" => Ok(arguments.clone()),
            "list" => Ok(Json::Array(vec![1u32.into()])),
            "fail" => Err(ToolError::Failed("Try something else.".to_string())),
            "panic" => panic!("on purpose: secret"),
            "wait" => {
                while !self.release.load(Ordering::SeqCst) {
                    if call.is_cancelled() {
                        self.cancelled.fetch_add(1, Ordering::SeqCst);
                        call.progress(1_000, None, "too late");
                        return Err(ToolError::Failed("cancelled".to_string()));
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                Ok("released".into())
            }
            // Reports for a little over a second, sometimes going back.
            "progress" => {
                for step in 0..240u64 {
                    call.progress(step - step % 3 * 2 % (step + 1), Some(240), "working");
                    thread::sleep(Duration::from_millis(5));
                }
                Ok(Json::Null)
            }
            _ => Err(ToolError::Unknown),
        }
    }
}

/// A client on the other end of two pipes.
struct Client {
    input: Option<PipeWriter>,
    output: Receiver<Json>,
    tools: Arc<Fake>,
    server: JoinHandle<io::Result<()>>,
}

impl Client {
    fn new() -> Self {
        let (server_input, input) = io::pipe().expect("a pipe");
        let (output, server_output) = io::pipe().expect("a pipe");
        let tools = Arc::new(Fake::default());
        let shared = Arc::clone(&tools);
        let server =
            thread::spawn(move || serve(BufReader::new(server_input), server_output, &*shared));
        let (sender, receiver) = channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let line = line.expect("reading the answers");
                let message = parse(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        Self {
            input: Some(input),
            output: receiver,
            tools,
            server,
        }
    }

    /// A client that has done the handshake.
    fn legacy(version: &str) -> Self {
        let mut client = Self::new();
        let answer = client.ask(&format!(
            r#"{{"jsonrpc":"2.0","id":"i","method":"initialize","params":{{"protocolVersion":"{version}","capabilities":{{}},"clientInfo":{{"name":"t","version":"1"}}}}}}"#
        ));
        assert_eq!(text(&answer, "/result/protocolVersion"), version);
        client.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        client
    }

    fn send(&mut self, line: &str) {
        self.send_bytes(format!("{line}\n").as_bytes());
    }

    fn send_bytes(&mut self, bytes: &[u8]) {
        let input = self.input.as_mut().expect("the input is open");
        input.write_all(bytes).expect("writing to the server");
    }

    #[track_caller]
    fn receive(&self) -> Json {
        self.output.recv_timeout(PATIENCE).expect("an answer")
    }

    #[track_caller]
    fn ask(&mut self, line: &str) -> Json {
        self.send(line);
        self.receive()
    }

    /// Closes the input, and returns what still came and how the server ended.
    #[track_caller]
    fn finish(mut self) -> (Vec<Json>, io::Result<()>) {
        self.input = None;
        let mut rest = Vec::new();
        while let Ok(message) = self.output.recv_timeout(PATIENCE) {
            rest.push(message);
        }
        (rest, self.server.join().expect("the server panicked"))
    }

    /// Ends a test after which nothing more may come.
    #[track_caller]
    fn done(self) {
        let (rest, result) = self.finish();
        assert_eq!(rest, []);
        result.expect("serving");
    }
}

/// The value at a path such as `/result/content/0/text`.
#[track_caller]
fn at<'a>(message: &'a Json, path: &str) -> &'a Json {
    find(message, path).unwrap_or_else(|| panic!("no {path} in {message}"))
}

fn find<'a>(message: &'a Json, path: &str) -> Option<&'a Json> {
    path.split('/')
        .skip(1)
        .try_fold(message, |value, key| match value {
            Json::Array(items) => items.get(key.parse::<usize>().ok()?),
            value => value.get(key),
        })
}

#[track_caller]
fn text<'a>(message: &'a Json, path: &str) -> &'a str {
    match at(message, path) {
        Json::String(text) => text,
        other => panic!("{path} is {other}"),
    }
}

#[track_caller]
fn error(message: &Json, code: i128) {
    assert_eq!(at(message, "/error/code"), &Json::Int(code), "{message}");
    assert!(find(message, "/result").is_none(), "{message}");
}

/// A request of the modern kind; `params` are more entries, each followed by a comma.
fn modern(id: &str, method: &str, params: &str) -> String {
    versioned(MODERN, id, method, params, "")
}

fn versioned(version: &str, id: &str, method: &str, params: &str, meta: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{{{params}"_meta":{{{meta}"io.modelcontextprotocol/protocolVersion":"{version}","io.modelcontextprotocol/clientCapabilities":{{}}}}}}}}"#
    )
}

fn modern_call(id: &str, tool: &str) -> String {
    modern(id, "tools/call", &format!(r#""name":"{tool}","#))
}

fn plain(id: &str, method: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}"}}"#)
}

fn plain_call(id: &str, tool: &str, params: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{tool}"{params}}}}}"#
    )
}

fn cancel(id: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","method":"notifications/cancelled","params":{{"requestId":{id},"reason":"x"}}}}"#
    )
}

#[test]
fn modern_discovery_and_list() {
    let mut client = Client::new();
    for (method, own) in [
        ("server/discover", "/result/supportedVersions/0"),
        ("tools/list", "/result/tools/0/name"),
    ] {
        let answer = client.ask(&modern("7", method, ""));
        assert_eq!(at(&answer, "/id"), &Json::Int(7));
        assert_eq!(text(&answer, "/result/resultType"), "complete");
        assert_eq!(at(&answer, "/result/ttlMs"), &Json::Int(300_000));
        assert_eq!(text(&answer, "/result/cacheScope"), "private");
        let info = answer.get("result").and_then(|result| result.get("_meta"));
        let info = info.and_then(|meta| meta.get("io.modelcontextprotocol/serverInfo"));
        assert_eq!(text(info.expect("server info"), "/name"), "spacehawk");
        text(&answer, own);
    }
    let answer = client.ask(&modern("8", "server/discover", ""));
    let mut all = vec![Json::from(MODERN)];
    all.extend(LEGACY.map(Json::from));
    assert_eq!(at(&answer, "/result/supportedVersions"), &Json::Array(all));
    assert_eq!(text(&answer, "/result/instructions"), "Read\nthis.");
    assert_eq!(at(&answer, "/result/capabilities/tools"), &Json::object([]));
    client.done();
}

#[test]
fn modern_calls() {
    let mut client = Client::new();
    let answer = client.ask(&modern(
        r#""a""#,
        "tools/call",
        r#""name":"echo","arguments":{"x":"\n"},"#,
    ));
    assert_eq!(text(&answer, "/id"), "a");
    assert_eq!(text(&answer, "/result/resultType"), "complete");
    assert_eq!(text(&answer, "/result/content/0/type"), "text");
    assert_eq!(
        parse(text(&answer, "/result/content/0/text")),
        Ok(Json::object([("x", "\n".into())]))
    );
    assert_eq!(text(&answer, "/result/structuredContent/x"), "\n");
    assert_eq!(at(&answer, "/result/isError"), &Json::Bool(false));
    assert!(find(&answer, "/result/ttlMs").is_none());

    let answer = client.ask(&modern_call("2", "list"));
    assert_eq!(at(&answer, "/result/structuredContent/0"), &Json::Int(1));

    let answer = client.ask(&modern_call("3", "fail"));
    assert_eq!(at(&answer, "/result/isError"), &Json::Bool(true));
    assert_eq!(
        text(&answer, "/result/content/0/text"),
        "Try something else."
    );
    assert_eq!(text(&answer, "/result/resultType"), "complete");

    error(&client.ask(&modern_call("4", "nothing")), -32602);
    client.done();
}

#[test]
fn modern_refusals() {
    let mut client = Client::new();
    let answer = client.ask(&versioned("1900-01-01", "1", "tools/list", "", ""));
    error(&answer, -32022);
    assert_eq!(text(&answer, "/error/data/requested"), "1900-01-01");
    assert_eq!(text(&answer, "/error/data/supported/0"), MODERN);

    // Nothing says which version applies.
    for method in ["server/discover", "tools/list", "tools/call", "other"] {
        error(&client.ask(&plain("1", method)), -32602);
    }
    for meta in [
        r#"{}"#,
        r#"[]"#,
        r#"{"io.modelcontextprotocol/protocolVersion":1}"#,
        r#"{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}"#,
        r#"{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":1}"#,
        r#"{"io.modelcontextprotocol/clientCapabilities":{}}"#,
    ] {
        let answer = client.ask(&format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{{"_meta":{meta}}}}}"#
        ));
        error(&answer, -32602);
    }
    for method in [
        "ping",
        "initialize",
        "subscriptions/listen",
        "resources/list",
        "prompts/list",
        "",
    ] {
        error(&client.ask(&modern("1", method, "")), -32601);
    }
    error(
        &client.ask(&modern("1", "tools/list", r#""cursor":"x","#)),
        -32602,
    );
    for params in [r#""name":1,"#, "", r#""name":"echo","arguments":[],"#] {
        error(&client.ask(&modern("1", "tools/call", params)), -32602);
    }
    client.done();
}

#[test]
fn legacy_handshake_and_calls() {
    for version in LEGACY {
        let mut client = Client::legacy(version);
        assert_eq!(
            client.ask(&plain("1", "ping")),
            Json::object([
                ("jsonrpc", "2.0".into()),
                ("id", 1u32.into()),
                ("result", Json::object([])),
            ])
        );
        let answer = client.ask(&plain("2", "tools/list"));
        let Json::Object(entries) = at(&answer, "/result") else {
            panic!("{answer}");
        };
        assert_eq!(entries.len(), 1, "only the tools: {answer}");

        let answer = client.ask(&plain_call("3", "echo", r#","arguments":{"x":1}"#));
        assert_eq!(text(&answer, "/result/content/0/text"), r#"{"x":1}"#);
        assert_eq!(
            find(&answer, "/result/structuredContent").is_some(),
            version >= "2025-06-18"
        );
        assert!(find(&answer, "/result/resultType").is_none());
        assert!(find(&answer, "/result/_meta").is_none());

        let answer = client.ask(&plain_call("4", "echo", r#","arguments":null"#));
        assert_eq!(text(&answer, "/result/content/0/text"), "{}");
        // Only objects were allowed there.
        let answer = client.ask(&plain_call("5", "list", ""));
        assert!(find(&answer, "/result/structuredContent").is_none());

        for method in ["server/discover", "resources/list", "logging/setLevel"] {
            error(&client.ask(&plain("6", method)), -32601);
        }
        // A request with its own version is served beside the negotiated one.
        let answer = client.ask(&modern("7", "tools/list", ""));
        assert_eq!(text(&answer, "/result/resultType"), "complete");
        client.done();
    }
}

#[test]
fn negotiation() {
    let mut client = Client::new();
    assert_eq!(
        at(&client.ask(&plain("1", "ping")), "/result"),
        &Json::object([])
    );
    for requested in [MODERN, "2099-01-01", ""] {
        let answer = client.ask(&format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"{requested}"}}}}"#
        ));
        assert_eq!(text(&answer, "/result/protocolVersion"), LEGACY[0]);
        assert_eq!(text(&answer, "/result/serverInfo/name"), "spacehawk");
        assert_eq!(text(&answer, "/result/instructions"), "Read\nthis.");
        assert_eq!(at(&answer, "/result/capabilities/tools"), &Json::object([]));
    }
    error(&client.ask(&plain("1", "initialize")), -32602);
    // An old version from the list of supported ones works in `_meta` too.
    let answer = client.ask(&versioned("2025-06-18", "1", "tools/list", "", ""));
    assert!(find(&answer, "/result/resultType").is_none());
    client.done();
}

#[test]
fn malformed_messages() {
    let mut client = Client::legacy("2025-11-25");
    for (line, code) in [
        ("{", -32700),
        ("hello", -32700),
        ("1", -32600),
        ("{}", -32600),
        (r#"{"jsonrpc":"2.0","method":5}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":[1],"method":"ping"}"#, -32600),
        ("[]", -32600),
        (r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#, -32600),
    ] {
        let answer = client.ask(line);
        error(&answer, code);
        assert!(answer.get("id").is_none(), "{answer}");
    }
    for (line, code) in [
        (r#"{"id":1,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":1}"#, -32600),
        (
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[]}"#,
            -32602,
        ),
    ] {
        let answer = client.ask(line);
        error(&answer, code);
        assert_eq!(at(&answer, "/id"), &Json::Int(1));
    }
    client.send_bytes(b"{\"a\":\"\xff\"}\n");
    error(&client.receive(), -32700);
    client.done();
}

#[test]
fn what_is_never_answered() {
    let mut client = Client::legacy("2025-03-26");
    client.send("");
    client.send(" \t\r");
    client.send(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#);
    client.send(r#"{"jsonrpc":"2.0","id":1,"error":{"code":1,"message":""}}"#);
    client.send(r#"{"jsonrpc":"2.0","method":"notifications/unknown"}"#);
    client.send(r#"{"jsonrpc":"2.0","method":"tools/call","params":7}"#);
    client.send(r#"{"jsonrpc":"2.0","method":"notifications/cancelled"}"#);
    client.send(&cancel("99"));
    client.done();
}

#[test]
fn byte_order_mark_and_line_ends() {
    let mut client = Client::new();
    client.send_bytes(b"\xef\xbb\xbf{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\r\n");
    assert_eq!(at(&client.receive(), "/id"), &Json::Int(1));
    client.send_bytes(plain("2", "ping").as_bytes());
    let (rest, result) = client.finish();
    result.expect("serving");
    assert_eq!(rest.len(), 1, "the last line may lack its end");
}

#[test]
fn batches() {
    let ping = plain("1", "ping");
    let initialize = plain("2", "initialize");
    let note = r#"{"jsonrpc":"2.0","method":"notifications/unknown"}"#;
    let batch = format!("[{ping},{note},{initialize},5,[]]");

    let mut client = Client::legacy("2025-03-26");
    client.send(&batch);
    assert_eq!(at(&client.receive(), "/result"), &Json::object([]));
    for _ in 0..3 {
        error(&client.receive(), -32600);
    }
    error(&client.ask("[]"), -32600);
    client.done();
}

#[test]
fn oversized_lines() {
    let mut client = Client::new();
    let chunk = vec![b'x'; 1024 * 1024];
    for _ in 0..=MAX_LINE / chunk.len() {
        client.send_bytes(&chunk);
    }
    // The answer does not wait for the end of the line.
    error(&client.receive(), -32600);
    for _ in 0..10 {
        client.send_bytes(&chunk);
    }
    client.send_bytes(b"\n");
    assert_eq!(at(&client.ask(&plain("1", "ping")), "/id"), &Json::Int(1));
    client.done();
}

#[test]
fn ping_and_cancel_during_a_call() {
    let mut client = Client::legacy("2025-11-25");
    client.send(&plain_call(
        "1",
        "wait",
        r#","_meta":{"progressToken":"p"}"#,
    ));
    client.send(&plain_call(r#""1""#, "wait", ""));
    assert_eq!(at(&client.ask(&plain("2", "ping")), "/id"), &Json::Int(2));
    let answer = client.ask(&plain("1", "ping"));
    error(&answer, -32600);

    // Only the call with the number, and its id is free again.
    client.send(&cancel("1"));
    assert_eq!(at(&client.ask(&plain("1", "ping")), "/id"), &Json::Int(1));
    while client.tools.cancelled.load(Ordering::SeqCst) < 1 {
        thread::sleep(Duration::from_millis(1));
    }
    client.tools.release.store(true, Ordering::SeqCst);
    let answer = client.receive();
    assert_eq!(text(&answer, "/id"), "1");
    assert_eq!(text(&answer, "/result/content/0/text"), r#""released""#);
    assert_eq!(client.tools.cancelled.load(Ordering::SeqCst), 1);
    client.done();
}

#[test]
fn too_many_calls() {
    let mut client = Client::legacy("2025-11-25");
    for id in 0..MAX_CALLS {
        client.send(&plain_call(&id.to_string(), "wait", ""));
    }
    let answer = client.ask(&plain_call("100", "echo", ""));
    assert_eq!(at(&answer, "/id"), &Json::Int(100));
    assert_eq!(at(&answer, "/result/isError"), &Json::Bool(true));

    client.tools.release.store(true, Ordering::SeqCst);
    for id in 0..MAX_CALLS {
        assert!(find(&client.receive(), "/result").is_some(), "{id}");
    }
    // An answer means that the place is free.
    for _ in 0..100 {
        let answer = client.ask(&plain_call("1", "echo", ""));
        assert_eq!(at(&answer, "/result/isError"), &Json::Bool(false));
    }
    client.done();
}

#[test]
fn the_end_of_the_input_ends_the_calls() {
    let mut client = Client::legacy("2025-11-25");
    client.send(&plain_call("1", "wait", ""));
    client.send(&modern_call("2", "wait"));
    client.ask(&plain("3", "ping"));
    let tools = Arc::clone(&client.tools);
    client.done();
    assert_eq!(tools.cancelled.load(Ordering::SeqCst), 2);
}

#[test]
fn a_panic_costs_one_answer() {
    let mut client = Client::legacy("2025-11-25");
    let answer = client.ask(&plain_call("1", "panic", ""));
    error(&answer, -32603);
    assert!(!answer.to_string().contains("secret"));
    let answer = client.ask(&plain_call("1", "echo", ""));
    assert_eq!(at(&answer, "/result/isError"), &Json::Bool(false));
    client.done();
}

#[test]
fn progress_grows_and_is_rare() {
    let mut client = Client::new();
    let meta = r#""progressToken":5,"#;
    let call = r#""name":"progress","#;
    client.send(&versioned(MODERN, "1", "tools/call", call, meta));
    let mut last = -1;
    let mut count = 0;
    loop {
        let message = client.receive();
        if message.get("id").is_some() {
            break;
        }
        assert_eq!(text(&message, "/method"), "notifications/progress");
        assert_eq!(at(&message, "/params/progressToken"), &Json::Int(5));
        assert_eq!(at(&message, "/params/total"), &Json::Int(240));
        assert_eq!(text(&message, "/params/message"), "working");
        let Json::Int(done) = at(&message, "/params/progress") else {
            panic!("{message}");
        };
        assert!(*done > last, "{done} after {last}");
        last = *done;
        count += 1;
    }
    // 1.2 seconds, but a slow machine may take longer.
    assert!((2..60).contains(&count), "{count} reports");

    // Without a token, or with one that is none, nothing is reported.
    client.send(&modern_call("2", "progress"));
    let call = versioned(MODERN, "3", "tools/call", call, r#""progressToken":1.5,"#);
    client.send(&call);
    for _ in 0..2 {
        assert!(client.receive().get("id").is_some());
    }
    client.done();
}

/// An output that breaks after a number of writes.
struct Broken(usize);

impl Write for Broken {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.checked_sub(1).ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_broken_output_ends_the_server() {
    let ping = plain("1", "ping");
    let input = format!(
        "{}\n{}",
        modern_call("2", "wait"),
        format!("{ping}\n").repeat(9)
    );
    let mut input = Cursor::new(input);
    let tools = Fake::default();
    let error = serve(&mut input, Broken(3), &tools).expect_err("the output is broken");
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(tools.cancelled.load(Ordering::SeqCst), 1);
    let unread = input.get_ref().len() as u64 - input.position();
    assert_eq!(unread as usize, 5 * (ping.len() + 1), "reading stopped");
}

/// An output that the test can look at afterwards.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<u8>>>);

impl Write for Kept {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("the output").write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn garbage() {
    let seed = 0x5EED_0A02;
    println!("seed: {seed:#x}");
    let mut rng = Rng::new(seed);
    let good = [
        modern("1", "server/discover", ""),
        modern("2", "tools/list", ""),
        modern_call("3", "echo"),
        modern_call("4", "wait"),
        versioned(MODERN, "5", "tools/call", r#""name":"wait","#, r#""progressToken":"p","#),
        plain("6", "ping"),
        plain_call("7", "echo", r#","arguments":{"a":[1,2.5,"\ud83d"]}"#),
        plain_call("8", "nothing", ""),
        cancel("4"),
        cancel("5"),
        r#"{"jsonrpc":"2.0","id":9,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#.to_string(),
        format!("[{},{}]", plain("10", "ping"), modern_call("11", "fail")),
    ];
    for case in 0..300 {
        let mut input = Vec::new();
        for _ in 0..rng.below(40) {
            let mut line = good[rng.below(good.len())].clone().into_bytes();
            for _ in 0..rng.below(4) {
                rng.damage(&mut line);
            }
            input.extend(line);
            input.push(b'\n');
        }
        let output = Kept::default();
        serve(&*input, output.clone(), &Fake::default())
            .unwrap_or_else(|e| panic!("case {case}: {e}"));
        let output = output.0.lock().expect("the output").clone();
        let output = String::from_utf8(output).unwrap_or_else(|e| panic!("case {case}: {e}"));
        assert!(output.is_empty() || output.ends_with('\n'), "case {case}");
        for line in output.lines() {
            let message = parse(line).unwrap_or_else(|e| panic!("case {case}: {e}: {line}"));
            assert_eq!(text(&message, "/jsonrpc"), "2.0", "case {case}");
        }
    }
}
