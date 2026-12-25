use std::collections::HashSet;

use super::*;
use crate::names::{lossy, wide};
use crate::synth::Rng;
use crate::{NewNode, synth};

/// 2026-12-25 10:04:05 UTC.
const TIME: u64 = 13_442_666_645 * 10_000_000;

fn add(tree: &mut Tree, parent: NodeId, name: &[u16], kind: NodeKind, size: u64) -> NodeId {
    let node = NewNode {
        name,
        kind,
        flags: NodeFlags::default(),
        logical: size,
        allocated: size,
        modified: 0,
        created: 0,
        attributes: 0,
    };
    tree.add_child(parent, &node).expect("add")
}

fn csv(tree: &Tree, options: &ExportOptions) -> String {
    let mut out: Vec<u8> = Vec::new();
    write_csv(tree, options, &mut out).expect("write CSV");
    String::from_utf8(out).expect("UTF-8")
}

fn json(tree: &Tree, options: &ExportOptions) -> String {
    let mut out: Vec<u8> = Vec::new();
    write_json(tree, options, &mut out).expect("write JSON");
    String::from_utf8(out).expect("UTF-8")
}

/// The records of a CSV text. Accepts only what RFC 4180 allows.
fn read_csv(text: &str) -> Result<Vec<Vec<String>>, String> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut chars = text.chars().peekable();
    while chars.peek().is_some() {
        let mut cell = String::new();
        if chars.next_if_eq(&'"').is_some() {
            loop {
                match chars.next() {
                    Some('"') if chars.next_if_eq(&'"').is_some() => cell.push('"'),
                    Some('"') => break,
                    Some(c) => cell.push(c),
                    None => return Err("unclosed quote".to_string()),
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| !matches!(c, ',' | '\r' | '\n' | '"')) {
                cell.push(c);
            }
        }
        record.push(cell);
        match (chars.next(), chars.peek().copied()) {
            (Some(','), _) => {}
            (Some('\r'), Some('\n')) => {
                chars.next();
                records.push(std::mem::take(&mut record));
            }
            (other, _) => return Err(format!("unexpected {other:?} after a cell")),
        }
    }
    if record.is_empty() {
        Ok(records)
    } else {
        Err("no line end after the last record".to_string())
    }
}

/// Undoes the protection against formulas.
fn unescape(cell: &str) -> &str {
    cell.strip_prefix('\'').unwrap_or(cell)
}

#[derive(Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(u64),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn list(&self) -> &[Json] {
        match self {
            Json::List(items) => items,
            other => panic!("not a list: {other:?}"),
        }
    }

    fn text(&self) -> &str {
        match self {
            Json::Text(text) => text,
            other => panic!("not a text: {other:?}"),
        }
    }

    fn number(&self) -> u64 {
        match self {
            Json::Number(number) => *number,
            other => panic!("not a number: {other:?}"),
        }
    }
}

/// A JSON reader that is stricter than the standard: only unsigned whole numbers, no
/// repeated keys and no lone surrogates.
struct Reader<'a> {
    rest: &'a str,
}

impl Reader<'_> {
    fn read(text: &str) -> Result<Json, String> {
        let mut reader = Reader { rest: text };
        let value = reader.value()?;
        reader.space();
        if reader.rest.is_empty() {
            Ok(value)
        } else {
            Err(reader.error("text after the value"))
        }
    }

    fn error(&self, message: &str) -> String {
        let near: String = self.rest.chars().take(40).collect();
        format!("{message} at {near:?}")
    }

    fn space(&mut self) {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\r', '\n']);
    }

    fn accept(&mut self, token: &str) -> bool {
        self.space();
        match self.rest.strip_prefix(token) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn expect(&mut self, token: &str) -> Result<(), String> {
        if self.accept(token) {
            Ok(())
        } else {
            Err(self.error(&format!("expected {token:?}")))
        }
    }

    fn next_char(&mut self) -> Result<char, String> {
        let mut chars = self.rest.chars();
        let next = chars.next().ok_or("unexpected end")?;
        self.rest = chars.as_str();
        Ok(next)
    }

    fn value(&mut self) -> Result<Json, String> {
        if self.accept("null") {
            Ok(Json::Null)
        } else if self.accept("true") {
            Ok(Json::Bool(true))
        } else if self.accept("false") {
            Ok(Json::Bool(false))
        } else if self.accept("\"") {
            self.string().map(Json::Text)
        } else if self.accept("[") {
            let mut items = Vec::new();
            if self.accept("]") {
                return Ok(Json::List(items));
            }
            loop {
                items.push(self.value()?);
                if self.accept("]") {
                    return Ok(Json::List(items));
                }
                self.expect(",")?;
            }
        } else if self.accept("{") {
            let mut fields: Vec<(String, Json)> = Vec::new();
            if self.accept("}") {
                return Ok(Json::Object(fields));
            }
            loop {
                self.expect("\"")?;
                let key = self.string()?;
                if fields.iter().any(|(known, _)| *known == key) {
                    return Err(self.error("repeated key"));
                }
                self.expect(":")?;
                fields.push((key, self.value()?));
                if self.accept("}") {
                    return Ok(Json::Object(fields));
                }
                self.expect(",")?;
            }
        } else {
            self.number()
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let after = self.rest.trim_start_matches(|c: char| c.is_ascii_digit());
        let digits = &self.rest[..self.rest.len() - after.len()];
        if digits.len() > 1 && digits.starts_with('0') {
            return Err(self.error("leading zero"));
        }
        let number = digits.parse().map_err(|_| self.error("bad value"))?;
        self.rest = after;
        Ok(Json::Number(number))
    }

    /// The rest of a string whose opening quote was read.
    fn string(&mut self) -> Result<String, String> {
        let mut text = String::new();
        loop {
            match self.next_char()? {
                '"' => return Ok(text),
                '\\' => text.push(match self.next_char()? {
                    c @ ('"' | '\\' | '/') => c,
                    'b' => '\u{8}',
                    'f' => '\u{C}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'u' => self.escaped_char()?,
                    _ => return Err(self.error("bad escape")),
                }),
                c if c < ' ' => return Err(self.error("control character")),
                c => text.push(c),
            }
        }
    }

    fn escaped_char(&mut self) -> Result<char, String> {
        let mut units = vec![self.hex_unit()?];
        if (0xD800..0xDC00).contains(&units[0]) {
            if self.next_char()? != '\\' || self.next_char()? != 'u' {
                return Err(self.error("lone surrogate"));
            }
            units.push(self.hex_unit()?);
        }
        let text = String::from_utf16(&units).map_err(|_| self.error("lone surrogate"))?;
        text.chars()
            .next()
            .ok_or_else(|| self.error("no character"))
    }

    fn hex_unit(&mut self) -> Result<u16, String> {
        let mut unit = 0;
        for _ in 0..4 {
            let digit = self.next_char()?.to_digit(16);
            let digit = digit.and_then(|digit| u16::try_from(digit).ok());
            unit = unit * 16 + digit.ok_or_else(|| self.error("bad hex digit"))?;
        }
        Ok(unit)
    }
}

#[test]
fn the_json_reader_is_strict() {
    assert_eq!(
        Reader::read(r#" {"a":[1,null,true],"b":"\u00e9\ud83d\ude00\n"} "#),
        Ok(Json::Object(vec![
            (
                "a".to_string(),
                Json::List(vec![Json::Number(1), Json::Null, Json::Bool(true)])
            ),
            ("b".to_string(), Json::Text("é\u{1F600}\n".to_string())),
        ]))
    );
    for bad in [
        "",
        "[1,]",
        "[1] 2",
        "{\"a\":1,}",
        "{\"a\":1,\"a\":2}",
        "01",
        "\"a",
        "\"\n\"",
        "\"\\x\"",
        "\"\\ud800\"",
        "\"\\udc00\"",
        "'a'",
    ] {
        assert!(Reader::read(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn the_csv_reader_is_strict() {
    assert_eq!(
        read_csv("a,\"b\"\"\r\n\",\r\n"),
        Ok(vec![vec![
            "a".to_string(),
            "b\"\r\n".to_string(),
            String::new()
        ]])
    );
    for bad in ["a", "a\n", "a\"b\r\n", "\"a\"b\r\n", "\"a\r\n"] {
        assert!(read_csv(bad).is_err(), "{bad:?}");
    }
}

fn sample() -> (Tree, NodeId) {
    let mut tree = Tree::new(&wide("C:\\"));
    let root = tree.root();
    let docs = add(&mut tree, root, &wide("문서"), NodeKind::Dir, 0);
    let file = NewNode {
        name: &wide("a,b.txt"),
        kind: NodeKind::File,
        flags: NodeFlags::ONLINE_ONLY.union(NodeFlags::ESTIMATED),
        logical: 10,
        allocated: 4096,
        modified: TIME,
        created: 0,
        attributes: 32,
    };
    tree.add_child(docs, &file).expect("add");
    add(&mut tree, root, &wide("z"), NodeKind::File, 5);
    (tree, docs)
}

#[test]
fn csv_has_the_documented_form() {
    let (tree, _) = sample();
    let options = ExportOptions {
        estimated: true,
        ..ExportOptions::default()
    };
    assert_eq!(
        csv(&tree, &options),
        "\u{FEFF}path,kind,allocated,logical,files,modified,created,attributes,flags\r\n\
         C:\\,folder,4101,15,2,,,0,estimated\r\n\
         C:\\문서,folder,4096,10,1,,,0,estimated\r\n\
         \"C:\\문서\\a,b.txt\",file,4096,10,,2026-12-25T10:04:05Z,,32,online-only estimated\r\n\
         C:\\z,file,5,5,,,,0,\r\n"
    );
}

#[test]
fn json_has_the_documented_form() {
    let (tree, docs) = sample();
    let options = ExportOptions {
        root: Some(docs),
        ..ExportOptions::default()
    };
    let text = json(&tree, &options);
    assert_eq!(
        text,
        "{\"format\":\"spacehawk-export\",\"version\":1,\"estimated\":false,\"entries\":[\n\
         {\"path\":\"C:\\\\문서\",\"kind\":\"folder\",\"allocated\":4096,\"logical\":10,\
         \"files\":1,\"modified\":null,\"created\":null,\"attributes\":0,\"flags\":[]},\n\
         {\"path\":\"C:\\\\문서\\\\a,b.txt\",\"kind\":\"file\",\"allocated\":4096,\
         \"logical\":10,\"files\":null,\"modified\":\"2026-12-25T10:04:05Z\",\
         \"created\":null,\"attributes\":32,\"flags\":[\"online-only\",\"estimated\"]}\n]}\n"
    );
    Reader::read(&text).expect("valid JSON");
}

#[test]
fn options_select_the_rows() {
    let (tree, docs) = sample();
    let paths = |options: ExportOptions| -> Vec<String> {
        let document = Reader::read(&json(&tree, &options)).expect("valid JSON");
        let entries = document.get("entries").expect("entries").list();
        let path = |entry: &Json| entry.get("path").expect("path").text().to_string();
        entries.iter().map(path).collect()
    };
    let folders = ExportOptions {
        folders_only: true,
        separator: '/',
        ..ExportOptions::default()
    };
    assert_eq!(paths(folders), ["C:\\", "C:\\/문서"]);
    let filter = Filter {
        name_contains: Some("Z".to_string()),
        ..Filter::default()
    };
    let filtered = ExportOptions {
        filter: Some(filter.clone()),
        ..ExportOptions::default()
    };
    assert_eq!(paths(filtered), ["C:\\z"]);
    let nothing = ExportOptions {
        filter: Some(filter.clone()),
        root: Some(docs),
        ..ExportOptions::default()
    };
    assert!(paths(nothing).is_empty());

    let contradiction = ExportOptions {
        filter: Some(filter),
        folders_only: true,
        ..ExportOptions::default()
    };
    let missing = ExportOptions {
        root: Some(NodeId(1000)),
        ..ExportOptions::default()
    };
    for options in [contradiction, missing] {
        let mut out: Vec<u8> = Vec::new();
        for result in [
            write_csv(&tree, &options, &mut out),
            write_json(&tree, &options, &mut out),
        ] {
            let kind = result.map_err(|error| error.kind());
            assert_eq!(kind, Err(io::ErrorKind::InvalidInput));
        }
        assert!(out.is_empty());
    }
}

#[test]
fn formulas_are_disarmed() {
    let cell = |text: &str| {
        let mut out: Vec<u8> = Vec::new();
        csv_text(&mut out, text).expect("write");
        String::from_utf8(out).expect("UTF-8")
    };
    assert_eq!(cell("=1+1"), "'=1+1");
    assert_eq!(cell("+a"), "'+a");
    assert_eq!(cell("-a"), "'-a");
    assert_eq!(cell("@a"), "'@a");
    assert_eq!(cell("\ta"), "\"'\ta\"");
    assert_eq!(cell("\ra"), "\"'\ra\"");
    assert_eq!(cell("＝a"), "'＝a");
    assert_eq!(cell("=\"a\",b"), "\"'=\"\"a\"\",b\"");
    assert_eq!(cell("'a"), "''a");
    assert_eq!(cell("a=b"), "a=b");
    assert_eq!(cell("a;=b"), "\"a;=b\"");
    assert_eq!(cell(""), "");
}

fn random_name(rng: &mut Rng) -> Vec<u16> {
    const SPECIAL: [&str; 20] = [
        "=",
        "+",
        "-",
        "@",
        "\t",
        "\r",
        "\n",
        "\"",
        "'",
        ",",
        ";",
        " ",
        "\0",
        "\u{1F}",
        "\u{7F}",
        "\u{2028}",
        "한글",
        "\u{1F600}",
        "\u{FEFF}",
        "＝",
    ];
    let mut name = Vec::new();
    for _ in 0..=rng.below(6) {
        match rng.below(4) {
            0 => name.push(0xD800 + rng.below(0x800) as u16),
            1 => name.push(0x61 + rng.below(26) as u16),
            _ => name.extend(wide(SPECIAL[rng.below(20) as usize])),
        }
    }
    name
}

/// Every name must come back exactly, whatever it contains.
#[test]
fn random_trees_round_trip() {
    for seed in 0..60 {
        println!("seed: {seed}");
        let mut rng = Rng::new(seed);
        // Without a separator of its own, the root's name shows leading characters too.
        let mut tree = Tree::new(&random_name(&mut rng));
        let mut folders = vec![tree.root()];
        for _ in 0..150 {
            let parent = folders[rng.below(folders.len() as u64) as usize];
            let kind = if rng.below(3) == 0 {
                NodeKind::Dir
            } else {
                NodeKind::File
            };
            let node = NewNode {
                name: &random_name(&mut rng),
                kind,
                flags: NodeFlags(rng.below(256) as u16),
                logical: rng.next_u64() >> 12,
                allocated: rng.next_u64() >> 12,
                modified: rng.next_u64(),
                created: rng.next_u64(),
                attributes: rng.next_u64() as u32,
            };
            let id = tree.add_child(parent, &node).expect("add");
            if kind == NodeKind::Dir {
                folders.push(id);
            }
        }

        let options = ExportOptions::default();
        let table = csv(&tree, &options);
        let records = read_csv(table.strip_prefix('\u{FEFF}').expect("BOM")).expect("valid CSV");
        let document = Reader::read(&json(&tree, &options)).expect("valid JSON");
        let entries = document.get("entries").expect("entries").list();
        let order = parents_first(&tree);
        assert_eq!(order.len(), tree.len());
        assert_eq!(records.len(), order.len() + 1);
        assert_eq!(entries.len(), order.len());

        for ((&id, record), entry) in order.iter().zip(&records[1..]).zip(entries) {
            let exact = tree.path_components(id).join(&u16::from(b'\\'));
            assert_eq!(record.len(), 9);
            assert_eq!(unescape(&record[0]), lossy(&exact));
            assert_eq!(record[2], tree.total_allocated(id).to_string());
            assert_eq!(record[7], tree.attributes(id).to_string());
            assert!(
                !record[0].starts_with(['=', '+', '-', '@', '\t', '\r', '\n', '＝']),
                "{:?}",
                record[0]
            );

            assert_eq!(entry.get("path").expect("path").text(), lossy(&exact));
            let units: Option<Vec<u64>> = entry
                .get("path_utf16")
                .map(|units| units.list().iter().map(Json::number).collect());
            let expected: Option<Vec<u64>> = String::from_utf16(&exact)
                .is_err()
                .then(|| exact.iter().copied().map(u64::from).collect());
            assert_eq!(units, expected);
            let flags = entry.get("flags").expect("flags").list();
            let flags: Vec<&str> = flags.iter().map(Json::text).collect();
            assert_eq!(flags.contains(&"invalid-utf16"), units.is_some());
            assert_eq!(flags.join(" "), record[8]);
            assert_eq!(
                entry.get("logical").expect("logical").number(),
                tree.total_logical(id)
            );
        }
    }
}

/// All nodes, parents before their children and siblings in their order.
fn parents_first(tree: &Tree) -> Vec<NodeId> {
    let mut order = Vec::new();
    let mut pending = vec![tree.root()];
    while let Some(id) = pending.pop() {
        order.push(id);
        pending.extend(tree.children(id).into_iter().rev());
    }
    order
}

#[test]
fn large_and_deep_trees_are_written_completely() {
    let tree = synth::generate(11, 20_000);
    let records = read_csv(&csv(
        &tree,
        &ExportOptions {
            bom: false,
            ..ExportOptions::default()
        },
    ))
    .expect("valid CSV");
    let paths: HashSet<&String> = records.iter().map(|record| &record[0]).collect();
    assert_eq!(paths.len(), tree.len() + 1);

    let mut deep = Tree::new(&wide("r"));
    let mut parent = deep.root();
    for _ in 0..1000 {
        parent = add(&mut deep, parent, &wide("d"), NodeKind::Dir, 1);
    }
    let text = json(&deep, &ExportOptions::default());
    assert_eq!(text.lines().count(), 1001 + 2);
}

#[test]
fn write_errors_are_returned() {
    struct Full;
    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::StorageFull))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let (tree, _) = sample();
    let options = ExportOptions::default();
    let csv = write_csv(&tree, &options, &mut Full).map_err(|error| error.kind());
    assert_eq!(csv, Err(io::ErrorKind::StorageFull));
    let json = write_json(&tree, &options, &mut Full).map_err(|error| error.kind());
    assert_eq!(json, Err(io::ErrorKind::StorageFull));
}

#[test]
fn joined_trees_export_the_paths_of_their_parts() {
    let part = |drive: &str| {
        let mut tree = Tree::new(&wide(drive));
        let root = tree.root();
        add(&mut tree, root, &wide("data"), NodeKind::Dir, 0);
        tree
    };
    let tree = Tree::join(&wide("both"), &[part("C:\\"), part("D:\\")]).expect("join");
    let options = ExportOptions {
        separator: '\\',
        ..ExportOptions::default()
    };
    let mut paths = Vec::new();
    for_each_row(&tree, &options, |row| {
        paths.push(lossy_wtf8(row.path).into_owned());
        Ok(())
    })
    .expect("rows");
    assert_eq!(paths, ["C:\\", "C:\\data", "D:\\", "D:\\data"]);
}
