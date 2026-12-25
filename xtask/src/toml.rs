//! A minimal TOML reader for `Cargo.toml` and `Cargo.lock`.
//!
//! It supports only the constructs those files use here. Everything else is an error on
//! purpose: a rule checker that silently skips what it cannot read can be walked around.

use std::collections::BTreeMap;

/// Nesting limit for arrays and inline tables, so that recursion stays bounded.
const MAX_DEPTH: usize = 32;

/// A value and the line it was defined on.
#[derive(Debug)]
pub struct Item {
    pub line: usize,
    pub value: Value,
}

/// The supported value types.
#[derive(Debug)]
pub enum Value {
    String(String),
    Boolean(bool),
    /// No rule reads a number, so the digits are validated and dropped.
    Integer,
    Array(Vec<Item>),
    Table(Table),
    /// An array of tables, written with `[[name]]` headers.
    TableArray(Vec<Table>),
}

/// A table of keys.
#[derive(Debug, Default)]
pub struct Table {
    pub entries: BTreeMap<String, Item>,
    /// Already named by a header, so a second header would redefine it.
    header: bool,
    /// Inline tables are closed: nothing may be added to them later.
    inline: bool,
}

impl Table {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.get(key).map(|item| &item.value)
    }

    pub fn table(&self, key: &str) -> Option<&Table> {
        match self.get(key) {
            Some(Value::Table(table)) => Some(table),
            _ => None,
        }
    }

    pub fn string(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        }
    }
}

/// Why parsing stopped.
#[derive(Debug)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    line: usize,
}

/// Walks down `path`, creating missing tables. An array of tables means its last element.
fn descend<'a>(
    table: &'a mut Table,
    path: &[String],
    line: usize,
) -> Result<&'a mut Table, String> {
    let mut current = table;
    for key in path {
        let item = current.entries.entry(key.clone()).or_insert_with(|| Item {
            line,
            value: Value::Table(Table::default()),
        });
        current = match &mut item.value {
            Value::Table(next) if !next.inline => next,
            Value::TableArray(list) => list
                .last_mut()
                .ok_or_else(|| format!("'{key}' is an empty array of tables"))?,
            _ => return Err(format!("'{key}' cannot be extended")),
        };
    }
    Ok(current)
}

fn insert(table: &mut Table, keys: &[String], item: Item) -> Result<(), String> {
    let Some((last, parents)) = keys.split_last() else {
        return Err("empty key".to_string());
    };
    let parent = descend(table, parents, item.line)?;
    if parent.entries.contains_key(last) {
        return Err(format!("duplicate key '{last}'"));
    }
    parent.entries.insert(last.clone(), item);
    Ok(())
}

fn open_header(root: &mut Table, path: &[String], array: bool, line: usize) -> Result<(), String> {
    let Some((last, parents)) = path.split_last() else {
        return Err("empty table name".to_string());
    };
    let parent = descend(root, parents, line)?;
    let fresh = || Table {
        header: true,
        ..Table::default()
    };
    let Some(item) = parent.entries.get_mut(last) else {
        let value = if array {
            Value::TableArray(vec![fresh()])
        } else {
            Value::Table(fresh())
        };
        parent.entries.insert(last.clone(), Item { line, value });
        return Ok(());
    };
    match &mut item.value {
        Value::TableArray(list) if array => list.push(fresh()),
        Value::Table(table) if !array && !table.header && !table.inline => table.header = true,
        _ => return Err(format!("table '{last}' is defined twice")),
    }
    Ok(())
}

impl Parser {
    fn peek(&self, ahead: usize) -> Option<char> {
        let index = self.pos.checked_add(ahead)?;
        self.chars.get(index).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek(0)?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
        }
        Some(c)
    }

    fn eat(&mut self, expected: char) -> bool {
        let found = self.peek(0) == Some(expected);
        if found {
            self.bump();
        }
        found
    }

    fn expect(&mut self, expected: char) -> Result<(), String> {
        if self.eat(expected) {
            Ok(())
        } else {
            Err(format!("expected '{expected}'"))
        }
    }

    /// Spaces and tabs only.
    fn space(&mut self) {
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.bump();
        }
    }

    fn comment(&mut self) {
        if self.peek(0) == Some('#') {
            while self.peek(0).is_some_and(|c| c != '\n') {
                self.bump();
            }
        }
    }

    /// Whitespace, newlines and comments.
    fn blank(&mut self) {
        loop {
            self.space();
            self.comment();
            if !self.eat('\n') {
                return;
            }
        }
    }

    fn end_of_line(&mut self) -> Result<(), String> {
        self.space();
        self.comment();
        match self.peek(0) {
            None | Some('\n') => Ok(()),
            Some(c) => Err(format!("unexpected '{c}' before the end of the line")),
        }
    }

    fn bare_word(&mut self, extra: &str) -> String {
        let mut word = String::new();
        while let Some(c) = self
            .peek(0)
            .filter(|&c| c.is_ascii_alphanumeric() || extra.contains(c))
        {
            word.push(c);
            self.bump();
        }
        word
    }

    fn string(&mut self) -> Result<String, String> {
        let Some(quote) = self.bump() else {
            return Err("expected a string".to_string());
        };
        if self.peek(0) == Some(quote) && self.peek(1) == Some(quote) {
            return Err("multi-line strings are not supported".to_string());
        }
        let mut text = String::new();
        loop {
            match self.bump() {
                None | Some('\n') => return Err("unterminated string".to_string()),
                Some(c) if c == quote => return Ok(text),
                Some('\\') if quote == '"' => text.push(self.escape()?),
                Some(c) => text.push(c),
            }
        }
    }

    fn escape(&mut self) -> Result<char, String> {
        let digits = match self.bump() {
            Some('b') => return Ok('\u{8}'),
            Some('t') => return Ok('\t'),
            Some('n') => return Ok('\n'),
            Some('f') => return Ok('\u{c}'),
            Some('r') => return Ok('\r'),
            Some('"') => return Ok('"'),
            Some('\\') => return Ok('\\'),
            Some('u') => 4,
            Some('U') => 8,
            _ => return Err("unsupported escape".to_string()),
        };
        let mut code = 0u32;
        for _ in 0..digits {
            let digit = self
                .bump()
                .and_then(|c| c.to_digit(16))
                .ok_or("bad unicode escape")?;
            // At most eight hex digits, which fit in 32 bits exactly.
            code = (code << 4) | digit;
        }
        char::from_u32(code).ok_or_else(|| "bad unicode escape".to_string())
    }

    fn key(&mut self) -> Result<Vec<String>, String> {
        let mut parts = Vec::new();
        loop {
            self.space();
            if matches!(self.peek(0), Some('"' | '\'')) {
                parts.push(self.string()?);
            } else {
                let word = self.bare_word("_-");
                if word.is_empty() {
                    return Err("expected a key".to_string());
                }
                parts.push(word);
            }
            self.space();
            if !self.eat('.') {
                return Ok(parts);
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Item, String> {
        if depth > MAX_DEPTH {
            return Err("values are nested too deeply".to_string());
        }
        let line = self.line;
        let value = match self.peek(0) {
            Some('"' | '\'') => Value::String(self.string()?),
            Some('[') => self.array(depth)?,
            Some('{') => self.inline_table(depth)?,
            _ => {
                let word = self.bare_word("_-+.:");
                let digits = word.strip_prefix(['+', '-']).unwrap_or(&word);
                if word == "true" || word == "false" {
                    Value::Boolean(word == "true")
                } else if digits.starts_with(|c: char| c.is_ascii_digit())
                    && digits.chars().all(|c| c.is_ascii_digit() || c == '_')
                {
                    Value::Integer
                } else {
                    return Err(format!("unsupported value '{word}'"));
                }
            }
        };
        Ok(Item { line, value })
    }

    fn array(&mut self, depth: usize) -> Result<Value, String> {
        self.expect('[')?;
        let mut items = Vec::new();
        loop {
            self.blank();
            if self.eat(']') {
                break;
            }
            items.push(self.value(depth + 1)?);
            self.blank();
            if !self.eat(',') {
                self.expect(']')?;
                break;
            }
        }
        Ok(Value::Array(items))
    }

    fn inline_table(&mut self, depth: usize) -> Result<Value, String> {
        self.expect('{')?;
        let mut table = Table::default();
        self.space();
        if !self.eat('}') {
            loop {
                let keys = self.key()?;
                self.expect('=')?;
                self.space();
                let item = self.value(depth + 1)?;
                insert(&mut table, &keys, item)?;
                self.space();
                if !self.eat(',') {
                    self.expect('}')?;
                    break;
                }
            }
        }
        table.inline = true;
        Ok(Value::Table(table))
    }

    fn document(&mut self) -> Result<Table, String> {
        let mut root = Table::default();
        let mut current: Vec<String> = Vec::new();
        loop {
            self.blank();
            if self.peek(0).is_none() {
                return Ok(root);
            }
            if self.eat('[') {
                let array = self.eat('[');
                current = self.key()?;
                self.expect(']')?;
                if array {
                    self.expect(']')?;
                }
                open_header(&mut root, &current, array, self.line)?;
            } else {
                let keys = self.key()?;
                self.expect('=')?;
                self.space();
                let item = self.value(0)?;
                let table = descend(&mut root, &current, item.line)?;
                insert(table, &keys, item)?;
            }
            self.end_of_line()?;
        }
    }
}

/// Parses a whole document.
pub fn parse(text: &str) -> Result<Table, ParseError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut parser = Parser {
        chars: text.replace("\r\n", "\n").chars().collect(),
        pos: 0,
        line: 1,
    };
    parser.document().map_err(|message| ParseError {
        line: parser.line,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(value: Option<&Value>) -> Vec<&str> {
        let Some(Value::Array(items)) = value else {
            panic!("not an array");
        };
        items
            .iter()
            .map(|item| match &item.value {
                Value::String(text) => text.as_str(),
                other => panic!("not a string: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn workspace_manifest_shapes() {
        let doc = parse(
            "[workspace]\r\nresolver = \"3\"\r\nmembers = [\r\n    \"crates/a\", # why\r\n    \"xtask\",\r\n]\r\n\
             # comment\n[workspace.lints.rust]\nunsafe_code = \"forbid\"\n\
             [workspace.dependencies]\nhawk-model = { path = \"crates/hawk-model\" }\n\
             windows = { version = \"=0.101.0\", default-features = false, features = [\"std\"] }\n",
        )
        .expect("parses");
        let workspace = doc.table("workspace").expect("workspace");
        assert_eq!(strings(workspace.get("members")), ["crates/a", "xtask"]);
        let lints = workspace.table("lints").and_then(|t| t.table("rust"));
        assert_eq!(lints.and_then(|t| t.string("unsafe_code")), Some("forbid"));
        let windows = workspace
            .table("dependencies")
            .and_then(|t| t.table("windows"))
            .expect("windows");
        assert_eq!(windows.string("version"), Some("=0.101.0"));
        assert!(matches!(
            windows.get("default-features"),
            Some(Value::Boolean(false))
        ));
        assert_eq!(strings(windows.get("features")), ["std"]);
    }

    #[test]
    fn member_manifest_shapes() {
        let doc = parse(
            "[package]\nname = \"p\"\nversion.workspace = true\n\n[lints]\nworkspace = true\n\
             [[bin]]\nname = \"hawk\"\npath = \"src/main.rs\"\n\
             [dependencies]\n\n[target.'cfg(windows)'.dependencies]\n\
             windows = { workspace = true, features = [\n    \"Foundation\",\n    \"Storage\",\n] }\n",
        )
        .expect("parses");
        let version = doc.table("package").and_then(|p| p.table("version"));
        assert!(matches!(
            version.and_then(|v| v.get("workspace")),
            Some(Value::Boolean(true))
        ));
        assert!(matches!(doc.get("bin"), Some(Value::TableArray(list)) if list.len() == 1));
        let windows = doc
            .table("target")
            .and_then(|t| t.table("cfg(windows)"))
            .and_then(|t| t.table("dependencies"))
            .and_then(|t| t.table("windows"))
            .expect("windows");
        assert_eq!(strings(windows.get("features")), ["Foundation", "Storage"]);
    }

    #[test]
    fn lock_file_shapes() {
        let doc = parse(
            "# generated\nversion = 4\n\n[[package]]\nname = \"a\"\ndependencies = [\n \"b\",\n]\n\n\
             [[package]]\nname = \"b\"\nsource = \"registry+x\"\n",
        )
        .expect("parses");
        assert!(matches!(doc.get("version"), Some(Value::Integer)));
        let Some(Value::TableArray(packages)) = doc.get("package") else {
            panic!("no packages");
        };
        assert_eq!(packages.len(), 2);
        assert_eq!(packages[1].string("source"), Some("registry+x"));
        assert_eq!(packages[1].entries["name"].line, 11);
    }

    #[test]
    fn escapes_and_literal_strings() {
        let doc = parse("a = \"x\\t\\u0041\\\"\"\nb = 'c:\\d'\n\"q.k\" = -1_000").expect("parses");
        assert_eq!(doc.string("a"), Some("x\tA\""));
        assert_eq!(doc.string("b"), Some("c:\\d"));
        assert!(matches!(doc.get("q.k"), Some(Value::Integer)));
    }

    #[test]
    fn unsupported_or_broken_input_is_an_error() {
        let deep = format!("a = {}", "[".repeat(100_000));
        for text in [
            "a = \"\"\"x\"\"\"",
            "a = 1.5",
            "a = 1979-05-27",
            "a = 1 b = 2",
            "a = 1\na = 2",
            "[t]\n[t]",
            "a = {}\n[a]",
            "a = {}\na.b = 1",
            "a = []\n[[a]]",
            "a = [1",
            "a = \"x",
            "[t",
            "= 1",
            deep.as_str(),
        ] {
            assert!(parse(text).is_err(), "{text:.20}");
        }
    }
}
