//! Drive letters.

use std::fmt;
use std::path::{Path, PathBuf};

/// A drive letter, stored in upper case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriveLetter(u8);

impl DriveLetter {
    /// Parses `C:` or `C:\` (either case). Anything else is rejected.
    pub fn parse(text: &str) -> Option<Self> {
        match text.as_bytes() {
            [letter, b':'] | [letter, b':', b'\\'] if letter.is_ascii_alphabetic() => {
                Some(Self(letter.to_ascii_uppercase()))
            }
            _ => None,
        }
    }

    /// The drive of an absolute path such as `C:\dir` or `\\?\C:\dir`. `None` for UNC,
    /// relative and drive-relative (`C:dir`) paths.
    pub fn of_path(path: &Path) -> Option<Self> {
        let text = path.to_string_lossy();
        let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
        text.get(..3).and_then(Self::parse)
    }

    /// The upper-case letter.
    pub fn letter(self) -> char {
        char::from(self.0)
    }

    /// The raw volume device path, `\\.\C:`.
    pub fn volume_path(self) -> PathBuf {
        PathBuf::from(format!(r"\\.\{self}"))
    }

    /// The root directory, `C:\`.
    pub fn root(self) -> PathBuf {
        PathBuf::from(format!(r"{self}\"))
    }
}

impl fmt::Display for DriveLetter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:", self.letter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_drive_arguments() {
        assert_eq!(DriveLetter::parse("C:").map(DriveLetter::letter), Some('C'));
        assert_eq!(
            DriveLetter::parse(r"d:\").map(DriveLetter::letter),
            Some('D')
        );
        for bad in ["", "C", "1:", "CC:", r"C:\x", "C:/", r"\\.\C:", "\u{e9}:"] {
            assert_eq!(DriveLetter::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn finds_the_drive_of_a_path() {
        let c = DriveLetter::parse("C:");
        assert_eq!(DriveLetter::of_path(Path::new(r"c:\temp\a")), c);
        assert_eq!(DriveLetter::of_path(Path::new(r"\\?\C:\temp")), c);
        assert_eq!(DriveLetter::of_path(Path::new(r"\\server\share\a")), None);
        assert_eq!(DriveLetter::of_path(Path::new("C:relative")), None);
        assert_eq!(DriveLetter::of_path(Path::new("relative")), None);
    }

    #[test]
    fn builds_device_and_root_paths() {
        let drive = DriveLetter::parse("e:").expect("valid drive");
        assert_eq!(drive.to_string(), "E:");
        assert_eq!(drive.volume_path(), PathBuf::from(r"\\.\E:"));
        assert_eq!(drive.root(), PathBuf::from(r"E:\"));
    }
}
