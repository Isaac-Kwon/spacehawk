//! A small Rust lexer: just enough to tell code apart from comments and literals.
//!
//! The repository rules are about tokens, so a text search would be wrong in both directions:
//! a keyword inside a string is harmless, and a keyword split from its neighbours by a comment
//! is not. Anything the lexer cannot follow is an error, so that the caller fails closed.

/// What a token is. Literal contents are not kept because no rule needs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An identifier or keyword; `raw` is true for the `r#name` spelling.
    Ident {
        raw: bool,
    },
    Punct,
    Str,
    Char,
    Lifetime,
    Number,
}

/// One token. `text` is the name of an identifier (without `r#`) or the punctuation
/// character, and is empty for literals and lifetimes.
#[derive(Debug, Clone)]
pub struct Token {
    pub kind: Kind,
    pub text: String,
    pub line: usize,
}

impl Token {
    /// True for this punctuation character.
    pub fn is_punct(&self, c: char) -> bool {
        self.kind == Kind::Punct && self.text.chars().eq([c])
    }

    /// True for this identifier, written plainly or as a raw identifier.
    pub fn is_name(&self, name: &str) -> bool {
        matches!(self.kind, Kind::Ident { .. }) && self.text == name
    }

    /// True for this keyword. A raw identifier is never a keyword.
    pub fn is_keyword(&self, name: &str) -> bool {
        self.kind == (Kind::Ident { raw: false }) && self.text == name
    }
}

/// Why lexing stopped.
#[derive(Debug)]
pub struct LexError {
    pub line: usize,
    pub message: &'static str,
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
    line: usize,
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

impl Lexer {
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

    fn error(&self, message: &'static str) -> LexError {
        LexError {
            line: self.line,
            message,
        }
    }

    fn word(&mut self) -> String {
        let mut word = String::new();
        while let Some(c) = self.peek(0).filter(|&c| is_ident_continue(c)) {
            word.push(c);
            self.bump();
        }
        word
    }

    fn block_comment(&mut self) -> Result<(), LexError> {
        let mut depth = 0usize;
        loop {
            match (self.peek(0), self.peek(1)) {
                (Some('/'), Some('*')) => {
                    self.bump();
                    self.bump();
                    depth += 1;
                }
                (Some('*'), Some('/')) => {
                    self.bump();
                    self.bump();
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Ok(());
                    }
                }
                (Some(_), _) => {
                    self.bump();
                }
                (None, _) => return Err(self.error("unterminated block comment")),
            }
        }
    }

    /// A string or character literal with backslash escapes; the cursor is on the quote.
    fn quoted(&mut self, quote: char) -> Result<(), LexError> {
        self.bump();
        loop {
            match self.bump() {
                Some('\\') => {
                    self.bump();
                }
                Some(c) if c == quote => return Ok(()),
                Some(_) => {}
                None => return Err(self.error("unterminated literal")),
            }
        }
    }

    /// A raw string; the cursor is on the first `#` or on the opening quote.
    fn raw_string(&mut self, hashes: usize) -> Result<(), LexError> {
        for _ in 0..=hashes {
            self.bump();
        }
        loop {
            match self.bump() {
                Some('"') if (0..hashes).all(|i| self.peek(i) == Some('#')) => {
                    for _ in 0..hashes {
                        self.bump();
                    }
                    return Ok(());
                }
                Some(_) => {}
                None => return Err(self.error("unterminated raw string")),
            }
        }
    }

    /// Tells `'a'` (a character) apart from `'a` (a lifetime or label).
    fn apostrophe(&mut self) -> Result<Kind, LexError> {
        let first = self.peek(1);
        if first == Some('\\') {
            self.quoted('\'')?;
            return Ok(Kind::Char);
        }
        if first.is_some_and(|c| c != '\'') && self.peek(2) == Some('\'') {
            self.bump();
            self.bump();
            self.bump();
            return Ok(Kind::Char);
        }
        if !first.is_some_and(is_ident_start) {
            return Err(self.error("malformed character literal or lifetime"));
        }
        self.bump();
        // A raw lifetime, `'r#name`, must not leave `name` behind as a token of its own.
        if first == Some('r')
            && self.peek(1) == Some('#')
            && self.peek(2).is_some_and(is_ident_start)
        {
            self.bump();
            self.bump();
        }
        self.word();
        Ok(Kind::Lifetime)
    }

    /// An identifier, or a literal introduced by a prefix such as `r`, `b` or `cr`.
    fn ident_or_literal(&mut self) -> Result<(Kind, String), LexError> {
        let word = self.word();
        if matches!(word.as_str(), "r" | "br" | "cr") {
            let mut hashes = 0;
            while self.peek(hashes) == Some('#') {
                hashes += 1;
            }
            if self.peek(hashes) == Some('"') {
                self.raw_string(hashes)?;
                return Ok((Kind::Str, String::new()));
            }
            if word == "r" && hashes == 1 && self.peek(1).is_some_and(is_ident_start) {
                self.bump();
                let name = self.word();
                return Ok((Kind::Ident { raw: true }, name));
            }
        }
        if matches!(word.as_str(), "b" | "c") && self.peek(0) == Some('"') {
            self.quoted('"')?;
            return Ok((Kind::Str, String::new()));
        }
        if word == "b" && self.peek(0) == Some('\'') {
            self.quoted('\'')?;
            return Ok((Kind::Char, String::new()));
        }
        Ok((Kind::Ident { raw: false }, word))
    }
}

/// Splits `source` into tokens, dropping whitespace and comments (doc comments included).
pub fn lex(source: &str) -> Result<Vec<Token>, LexError> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut lexer = Lexer {
        chars: source.chars().collect(),
        pos: 0,
        line: 1,
    };
    // A first line starting with `#!` is a shebang unless it opens an inner attribute. rustc
    // looks past comments for the `[`, so a comment there must not get the line skipped:
    // lexing it instead can only report more, never hide code.
    if source.strip_prefix("#!").is_some_and(|rest| {
        let rest = rest.trim_start();
        !["[", "//", "/*"].iter().any(|p| rest.starts_with(p))
    }) {
        while lexer.peek(0).is_some_and(|c| c != '\n') {
            lexer.bump();
        }
    }
    let mut tokens = Vec::new();
    while let Some(c) = lexer.peek(0) {
        let line = lexer.line;
        let (kind, text) = match c {
            // U+200E and U+200F are whitespace to rustc but not to `char::is_whitespace`.
            c if c.is_whitespace() || c == '\u{200e}' || c == '\u{200f}' => {
                lexer.bump();
                continue;
            }
            '/' if lexer.peek(1) == Some('/') => {
                while lexer.peek(0).is_some_and(|c| c != '\n') {
                    lexer.bump();
                }
                continue;
            }
            '/' if lexer.peek(1) == Some('*') => {
                lexer.block_comment()?;
                continue;
            }
            '"' => {
                lexer.quoted('"')?;
                (Kind::Str, String::new())
            }
            '\'' => (lexer.apostrophe()?, String::new()),
            c if is_ident_start(c) => lexer.ident_or_literal()?,
            c if c.is_ascii_digit() => {
                lexer.word();
                (Kind::Number, String::new())
            }
            c => {
                lexer.bump();
                (Kind::Punct, c.to_string())
            }
        };
        tokens.push(Token { kind, text, line });
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The banned keyword, built at run time so that the repository scan stays clean.
    fn word() -> String {
        ["un", "safe"].concat()
    }

    fn names(source: &str) -> Vec<String> {
        lex(source)
            .expect("source lexes")
            .into_iter()
            .filter(|t| matches!(t.kind, Kind::Ident { .. }))
            .map(|t| t.text)
            .collect()
    }

    fn count(source: &str, kind: Kind) -> usize {
        lex(source)
            .expect("source lexes")
            .iter()
            .filter(|t| t.kind == kind)
            .count()
    }

    #[test]
    fn keyword_in_strings_and_comments_is_not_a_token() {
        let w = word();
        let source = format!(
            "// {w}\n/// {w}\n/* {w} /* nested {w} */ still {w} */\n\
             let a = \"{w} \\\" {w}\"; let b = b\"{w}\"; let c = c\"{w}\";\n\
             let d = r\"{w}\"; let e = r##\"{w} \"# {w}\"##; let f = br#\"{w}\"#; let g = cr\"{w}\";"
        );
        assert!(!names(&source).contains(&w));
        assert_eq!(count(&source, Kind::Str), 7);
    }

    #[test]
    fn keyword_in_code_is_found_with_its_line() {
        let w = word();
        let tokens = lex(&format!("/* a\nb */ \"x\ny\"\n{w} {{}}")).expect("source lexes");
        let found = tokens.iter().find(|t| t.is_name(&w)).expect("found");
        assert_eq!(found.line, 4);
    }

    #[test]
    fn raw_identifiers() {
        let w = word();
        let tokens = lex(&format!("r#{w} r#type r")).expect("source lexes");
        assert!(tokens[0].is_name(&w) && !tokens[0].is_keyword(&w));
        assert_eq!(tokens[0].kind, Kind::Ident { raw: true });
        assert_eq!(tokens[1].text, "type");
        assert!(tokens[2].is_keyword("r"));
    }

    #[test]
    fn lifetimes_and_char_literals() {
        let source = r"fn f<'a>(x: &'a str, y: &'static u8) { ['a', '\'', '\\', '\u{41}', '(', '/']; b'x'; b'\''; 'outer: loop { break 'outer; } }";
        assert_eq!(count(source, Kind::Lifetime), 5);
        assert_eq!(count(source, Kind::Char), 8);
        assert_eq!(count("<'r#a, 'r>", Kind::Lifetime), 2);
        // A quote inside a char literal must not open a string.
        assert_eq!(names("'\"'; after"), vec!["after"]);
    }

    #[test]
    fn forbid_attribute_uses_a_different_identifier() {
        let source = "#![forbid(unsafe_code)]";
        assert_eq!(names(source), vec!["forbid", "unsafe_code"]);
    }

    #[test]
    fn unterminated_input_is_an_error() {
        for source in ["\"abc", "/* /* */", "r#\"abc\"", "'\\", "'"] {
            assert!(lex(source).is_err(), "{source}");
        }
    }

    #[test]
    fn shebang_is_skipped() {
        assert_eq!(names("#!/usr/bin/env run\nx"), vec!["x"]);
        // An inner attribute hidden behind a comment is not a shebang.
        assert_eq!(names("#!/* c */[x] y"), vec!["x", "y"]);
    }
}
