//! JSON values and writing them.
//!
//! This is for results that fit in memory. The export of a whole tree writes its rows
//! directly and shares only [`write_text`].

use std::fmt;
use std::io::{self, Write};

/// A JSON value.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// Wide enough for every `u64` and `i64`.
    Int(i128),
    /// Written as `null` if it is not finite.
    Float(f64),
    String(String),
    Array(Vec<Json>),
    /// The fields in the order in which they are written. Names must not repeat.
    Object(Vec<(String, Json)>),
}

impl Json {
    /// An object with these fields.
    pub fn object<const N: usize>(fields: [(&str, Json); N]) -> Self {
        Self::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_string(), value))
                .collect(),
        )
    }

    /// An array of what `items` gives.
    pub fn array(items: impl IntoIterator<Item = Json>) -> Self {
        Self::Array(items.into_iter().collect())
    }

    /// The field `name` of an object.
    pub fn get(&self, name: &str) -> Option<&Json> {
        match self {
            Self::Object(fields) => fields
                .iter()
                .find(|(field, _)| field == name)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// The value in one line with only ASCII characters; others are written as `\u` escapes.
    /// Such a text survives a console or a pipe with any code page, which matters on
    /// Windows, where PowerShell 5 does not read the output of programs as UTF-8.
    pub fn to_ascii(&self) -> String {
        let mut text = String::new();
        for c in self.to_string().chars() {
            if c.is_ascii() {
                text.push(c);
            } else {
                // Only texts contain such characters, so an escape is always allowed here.
                for unit in c.encode_utf16(&mut [0; 2]) {
                    text.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
        text
    }
}

impl From<bool> for Json {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<u32> for Json {
    fn from(value: u32) -> Self {
        Self::Int(value.into())
    }
}

impl From<u64> for Json {
    fn from(value: u64) -> Self {
        Self::Int(value.into())
    }
}

impl From<usize> for Json {
    fn from(value: usize) -> Self {
        // A `usize` has at most 64 bits on every platform of the program.
        Self::Int(i128::try_from(value).unwrap_or(i128::MAX))
    }
}

impl From<i64> for Json {
    fn from(value: i64) -> Self {
        Self::Int(value.into())
    }
}

impl From<i128> for Json {
    fn from(value: i128) -> Self {
        Self::Int(value)
    }
}

impl From<f64> for Json {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<Vec<Json>> for Json {
    fn from(value: Vec<Json>) -> Self {
        Self::Array(value)
    }
}

impl From<&str> for Json {
    fn from(value: &str) -> Self {
        Self::String(value.to_string())
    }
}

impl From<String> for Json {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

/// `None` is `null`.
impl<T: Into<Json>> From<Option<T>> for Json {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}

/// Writes the value in one line.
impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => f.write_str("null"),
            Self::Bool(value) => write!(f, "{value}"),
            Self::Int(value) => write!(f, "{value}"),
            Self::Float(value) if value.is_finite() => write!(f, "{value}"),
            Self::Float(_) => f.write_str("null"),
            Self::String(text) => f.write_str(&quoted(text)),
            Self::Array(items) => {
                f.write_str("[")?;
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        f.write_str(",")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str("]")
            }
            Self::Object(fields) => {
                f.write_str("{")?;
                for (index, (name, value)) in fields.iter().enumerate() {
                    if index > 0 {
                        f.write_str(",")?;
                    }
                    write!(f, "{}:{value}", quoted(name))?;
                }
                f.write_str("}")
            }
        }
    }
}

/// Writes a JSON string with its quotes.
pub fn write_text(out: &mut impl Write, text: &str) -> io::Result<()> {
    out.write_all(quoted(text).as_bytes())
}

/// Control characters are escaped, also those above U+007F, which JSON would allow, so that
/// a file name cannot drive a terminal.
fn quoted(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len().saturating_add(2));
    quoted.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            _ if c.is_control() => quoted.push_str(&format!("\\u{:04x}", u32::from(c))),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_every_kind_of_value_in_order() {
        let value = Json::object([
            ("b", Json::Null),
            ("a", true.into()),
            ("n", (-5_i64).into()),
            ("half", 0.5.into()),
            ("whole", 2.0.into()),
            ("nan", f64::NAN.into()),
            ("max", u64::MAX.into()),
            ("none", Json::from(None::<u64>)),
            ("list", Json::array([1_u32.into(), "x".into()])),
            ("empty", Json::Array(Vec::new())),
            ("object", Json::object([])),
        ]);
        assert_eq!(
            value.to_string(),
            "{\"b\":null,\"a\":true,\"n\":-5,\"half\":0.5,\"whole\":2,\"nan\":null,\
             \"max\":18446744073709551615,\"none\":null,\
             \"list\":[1,\"x\"],\"empty\":[],\"object\":{}}"
        );
        assert_eq!(value.get("a"), Some(&Json::Bool(true)));
        assert_eq!(value.get("z"), None);
        assert_eq!(Json::Null.get("a"), None);
    }

    #[test]
    fn escapes_texts() {
        let value = Json::from("a\"\\\n\u{1B}\u{7F}\u{9B}한\u{1F600}");
        assert_eq!(
            value.to_string(),
            "\"a\\\"\\\\\\u000a\\u001b\\u007f\\u009b한\u{1F600}\""
        );
        assert_eq!(
            value.to_ascii(),
            "\"a\\\"\\\\\\u000a\\u001b\\u007f\\u009b\\ud55c\\ud83d\\ude00\""
        );
        let mut written = Vec::new();
        write_text(&mut written, "q\"").expect("write to memory");
        assert_eq!(written, b"\"q\\\"\"");
    }
}
