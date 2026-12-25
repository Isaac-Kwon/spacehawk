#![forbid(unsafe_code)]

//! A client talks to the real tools over pipes.

use std::fs;
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Write, pipe};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};

use hawk_mcp::access::Access;
use hawk_mcp::parse::parse;
use hawk_mcp::server::serve;
use hawk_mcp::tools::HawkTools;
use hawk_model::json::Json;

/// A folder that is deleted at the end of the test.
struct TempFolder(PathBuf);

impl TempFolder {
    fn new(name: &str) -> Self {
        let name = format!("hawk-mcp-session-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(path.join("sub")).expect("create the fixture");
        fs::write(path.join("sub").join("한글.iso"), vec![1; 300_000]).expect("write");
        fs::write(path.join("small.txt"), vec![1; 5_000]).expect("write");
        Self(path)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Client {
    input: PipeWriter,
    output: BufReader<PipeReader>,
    server: JoinHandle<std::io::Result<()>>,
    last: i64,
}

impl Client {
    fn new(allowed: &[PathBuf]) -> Self {
        let tools = HawkTools::new(Access::new(allowed).expect("allowed"));
        let (server_input, input) = pipe().expect("pipe");
        let (output, server_output) = pipe().expect("pipe");
        let server =
            thread::spawn(move || serve(BufReader::new(server_input), server_output, &tools));
        let mut client = Self {
            input,
            output: BufReader::new(output),
            server,
            last: 0,
        };
        let answer = client.request(
            "initialize",
            Json::object([("protocolVersion", "2025-11-25".into())]),
        );
        let version = answer.get("result").and_then(|r| r.get("protocolVersion"));
        assert_eq!(version, Some(&"2025-11-25".into()));
        client
    }

    fn request(&mut self, method: &str, params: Json) -> Json {
        self.last += 1;
        let request = Json::object([
            ("jsonrpc", "2.0".into()),
            ("id", self.last.into()),
            ("method", method.into()),
            ("params", params),
        ]);
        writeln!(self.input, "{request}").expect("send");
        let mut line = String::new();
        self.output.read_line(&mut line).expect("receive");
        let answer = parse(&line).expect("JSON");
        assert_eq!(answer.get("id"), Some(&self.last.into()), "{line}");
        answer
    }

    /// The result of a tool, or its message if it failed.
    fn call(&mut self, tool: &str, arguments: Json) -> Result<Json, String> {
        let params = Json::object([("name", tool.into()), ("arguments", arguments)]);
        let answer = self.request("tools/call", params);
        let result = answer.get("result").expect("a result");
        if result.get("isError") == Some(&true.into()) {
            return Err(result.to_string());
        }
        Ok(result.get("structuredContent").expect("content").clone())
    }

    /// Closes the input, after which the server must end.
    fn finish(self) {
        drop(self.input);
        self.server.join().expect("no panic").expect("no error");
    }
}

fn path_argument(path: &Path) -> Json {
    Json::object([("path", path.to_str().expect("Unicode").into())])
}

#[test]
fn a_folder_is_scanned_and_looked_at() {
    let temp = TempFolder::new("scan");
    let mut client = Client::new(&[]);
    let summary = client.call("scan", path_argument(&temp.0)).expect("scan");
    assert_eq!(summary.get("state"), Some(&"done".into()), "{summary}");
    assert_eq!(summary.get("files"), Some(&2u64.into()), "{summary}");
    let id = || ("scan_id", summary.get("scan_id").expect("an id").clone());

    let found = client
        .call("search", Json::object([id(), ("query", "*.iso".into())]))
        .expect("search");
    let text = found.to_string();
    assert!(text.contains("한글.iso"), "{text}");
    assert!(text.contains("\"logical_bytes\":300000"), "{text}");

    for tool in [
        "list_folder",
        "largest_files",
        "file_types",
        "cleanup_hints",
        "old_files",
        "build_output",
        "empty_folders",
        "close_scan",
    ] {
        let result = client.call(tool, Json::object([id()]));
        assert!(result.is_ok(), "{tool}: {result:?}");
    }
    let closed = client.call("list_folder", Json::object([id()]));
    assert!(closed.expect_err("closed").contains("was dropped"));
    client.finish();
}

#[test]
fn only_allowed_local_folders_are_scanned() {
    let temp = TempFolder::new("allow");
    let mut client = Client::new(&[temp.0.join("sub")]);
    let inside = client.call("scan", path_argument(&temp.0.join("sub")));
    assert!(inside.is_ok(), "{inside:?}");
    let outside = client.call("scan", path_argument(&temp.0));
    let error = outside.expect_err("outside");
    assert!(error.contains("outside the folders"), "{error}");

    for path in ["//server/share", r"\\server\share", r"\\?\C:\", "relative"] {
        let refused = client.call("scan", path_argument(Path::new(path)));
        assert!(refused.is_err(), "{path}");
    }
    client.finish();
}
