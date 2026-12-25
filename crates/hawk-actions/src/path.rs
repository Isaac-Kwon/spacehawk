//! The one form of path that may be deleted.
//!
//! Windows accepts many spellings of the same path. Instead of undoing them, everything
//! but `X:\name\name` is refused; a scan never produces the other forms.

use std::fmt;
use std::path::PathBuf;

use hawk_platform::DriveLetter;
use hawk_platform::fs::wide_to_os;
use hawk_platform::recycle_bin::fold;

const BACKSLASH: u16 = b'\\' as u16;
const COLON: u16 = b':' as u16;
const DOT: u16 = b'.' as u16;
const SPACE: u16 = b' ' as u16;
const SLASH: u16 = b'/' as u16;
/// Longer paths (`MAX_PATH` less the terminating zero) are not handled by the shell
/// functions behind WinRT.
pub(crate) const MAX_LEN: usize = 259;

/// Why a path cannot be used for deleting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathProblem {
    /// Not of the form `X:\...`.
    NotAbsolute,
    /// A network path.
    Network,
    /// A `\\?\`, `\\.\` or similar path.
    Device,
    /// `.`, `..`, or a name ending in a dot or a space, which Windows would drop.
    DotOrSpace,
    /// An empty name, or a character that is not allowed in names.
    BadName,
    /// A `:` after the drive, which names an alternate data stream.
    Stream,
    /// A device name such as `NUL` or `COM1`.
    DeviceName,
    /// A name that looks like a short (8.3) alias, such as `PROGRA~1`.
    ShortName,
    /// More than 259 characters.
    TooLong,
}

impl fmt::Display for PathProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotAbsolute => "the path does not start with a drive",
            Self::Network => "it is a network path",
            Self::Device => "it is a device path",
            Self::DotOrSpace => "a name in the path ends in a dot or a space",
            Self::BadName => "the path has a name that is not valid",
            Self::Stream => "the path names an alternate data stream",
            Self::DeviceName => "the path has the name of a device",
            Self::ShortName => "the path may contain a short (8.3) name",
            Self::TooLong => "the path is longer than 259 characters",
        })
    }
}

/// A path as a drive and folded names, for comparing.
pub(crate) type Key = Vec<Vec<u16>>;

/// A checked path of the form `X:\name\name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WinPath {
    pub(crate) drive: DriveLetter,
    pub(crate) names: Vec<Vec<u16>>,
}

impl WinPath {
    pub(crate) fn parse(path: &[u16]) -> Result<Self, PathProblem> {
        if let [BACKSLASH, BACKSLASH, rest @ ..] = path {
            let device = matches!(rest, [mark, BACKSLASH, ..]
                if *mark == u16::from(b'?') || *mark == u16::from(b'.'));
            return Err(if device {
                PathProblem::Device
            } else {
                PathProblem::Network
            });
        }
        let [letter, COLON, BACKSLASH, rest @ ..] = path else {
            return Err(PathProblem::NotAbsolute);
        };
        let drive = u8::try_from(*letter)
            .ok()
            .and_then(|letter| DriveLetter::parse(&format!("{}:", char::from(letter))))
            .ok_or(PathProblem::NotAbsolute)?;
        let rest = rest.strip_suffix(&[BACKSLASH]).unwrap_or(rest);
        if rest.is_empty() {
            // `C:\` or `C:\\`: the root either way.
            return Ok(Self {
                drive,
                names: Vec::new(),
            });
        }
        let names: Vec<Vec<u16>> = rest
            .split(|&unit| unit == BACKSLASH)
            .map(<[u16]>::to_vec)
            .collect();
        for name in &names {
            check_name(name)?;
        }
        let path = Self { drive, names };
        if path.wide().len() > MAX_LEN {
            return Err(PathProblem::TooLong);
        }
        Ok(path)
    }

    /// The path as `X:\name\name`.
    pub(crate) fn wide(&self) -> Vec<u16> {
        let mut wide: Vec<u16> = format!(r"{}\", self.drive).encode_utf16().collect();
        for (index, name) in self.names.iter().enumerate() {
            if index > 0 {
                wide.push(BACKSLASH);
            }
            wide.extend_from_slice(name);
        }
        wide
    }

    pub(crate) fn plain(&self) -> PathBuf {
        PathBuf::from(wide_to_os(&self.wide()))
    }

    /// The `\\?\` form, in which Windows takes every name as it is.
    pub(crate) fn verbatim(&self) -> PathBuf {
        let mut wide: Vec<u16> = r"\\?\".encode_utf16().collect();
        wide.extend(self.wide());
        PathBuf::from(wide_to_os(&wide))
    }

    pub(crate) fn key(&self) -> Key {
        std::iter::once(self.drive.to_string().encode_utf16().collect())
            .chain(self.names.iter().map(|name| folded(name)))
            .collect()
    }

    /// `None` for a drive root.
    pub(crate) fn parent(&self) -> Option<Self> {
        let (_, names) = self.names.split_last()?;
        Some(Self {
            drive: self.drive,
            names: names.to_vec(),
        })
    }

    /// The folders above this path, from the top, without the drive root.
    pub(crate) fn ancestors(&self) -> impl Iterator<Item = Self> + '_ {
        (1..self.names.len()).filter_map(|count| {
            Some(Self {
                drive: self.drive,
                names: self.names.get(..count)?.to_vec(),
            })
        })
    }

    /// This path with one more name.
    pub(crate) fn join(&self, name: &str) -> Result<Self, PathProblem> {
        let mut path = self.clone();
        path.names.push(name.encode_utf16().collect());
        Self::parse(&path.wide())
    }
}

pub(crate) fn folded(name: &[u16]) -> Vec<u16> {
    name.iter().map(|&unit| fold(unit)).collect()
}

/// Whether `name` equals the ASCII text `text`, ignoring case.
pub(crate) fn is(name: &[u16], text: &str) -> bool {
    folded(name) == folded(&text.encode_utf16().collect::<Vec<u16>>())
}

fn check_name(name: &[u16]) -> Result<(), PathProblem> {
    if name.contains(&COLON) {
        return Err(PathProblem::Stream);
    }
    let bad_unit =
        |unit: &u16| *unit < 32 || b"/\"<>|?*".iter().any(|&bad| u16::from(bad) == *unit);
    let unpaired = char::decode_utf16(name.iter().copied()).any(|unit| unit.is_err());
    if name.is_empty() || unpaired || name.iter().any(bad_unit) {
        return Err(PathProblem::BadName);
    }
    if matches!(name.last(), Some(&(DOT | SPACE))) {
        return Err(PathProblem::DotOrSpace);
    }
    if is_device(name) {
        return Err(PathProblem::DeviceName);
    }
    if is_short_alias(name) {
        return Err(PathProblem::ShortName);
    }
    Ok(())
}

/// Why a name inside a folder could lead a function that takes ordinary paths out of that
/// folder: `.. ` becomes `..` there, and a `\` in a name separates folders. Windows does
/// not create such names, but other systems and damage can.
pub(crate) fn check_inner_name(name: &[u16]) -> Result<(), PathProblem> {
    if name.iter().all(|unit| matches!(*unit, DOT | SPACE)) {
        Err(PathProblem::DotOrSpace)
    } else if name
        .iter()
        .any(|unit| matches!(*unit, 0 | BACKSLASH | SLASH))
    {
        Err(PathProblem::BadName)
    } else {
        Ok(())
    }
}

/// `NUL`, `com1.txt` and the like, which some functions take for the device.
fn is_device(name: &[u16]) -> bool {
    let base = name.split(|&unit| unit == DOT).next().unwrap_or(name);
    let base = String::from_utf16_lossy(base).trim_end().to_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&base.as_str()) {
        return true;
    }
    base.strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|rest| {
            let mut rest = rest.chars();
            matches!(
                (rest.next(), rest.next()),
                (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
            )
        })
}

/// Whether a name has the form of a generated 8.3 alias: at most eight characters ending
/// in `~` and digits, and an extension of at most three.
fn is_short_alias(name: &[u16]) -> bool {
    let mut parts = name.split(|&unit| unit == DOT);
    let base = parts.next().unwrap_or_default();
    let extension = parts.next().unwrap_or_default();
    if parts.next().is_some() || base.len() > 8 || extension.len() > 3 {
        return false;
    }
    let digits = base
        .iter()
        .rev()
        .take_while(|&&unit| (u16::from(b'0')..=u16::from(b'9')).contains(&unit))
        .count();
    digits > 0
        && base
            .len()
            .checked_sub(digits + 1)
            .and_then(|tilde| base.get(tilde))
            == Some(&u16::from(b'~'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(path: &str) -> Result<WinPath, PathProblem> {
        WinPath::parse(&path.encode_utf16().collect::<Vec<u16>>())
    }

    #[test]
    fn accepts_ordinary_paths_unchanged() {
        for path in [
            r"C:\a",
            r"D:\some folder\.git\file.tar.gz",
            r"C:\~$letter.docx",
            r"C:\a~1b\long name~1.html",
            "C:\\\u{d55c}\u{ae00}\\\u{1f600}",
            r"C:\COMMON\console.log",
        ] {
            let parsed = parse(path).expect(path);
            assert_eq!(String::from_utf16_lossy(&parsed.wide()), path);
        }
        assert_eq!(parse(r"c:\a\"), parse(r"C:\a"));
        assert!(parse(r"C:\").expect("root").names.is_empty());
    }

    #[test]
    fn refuses_every_other_spelling() {
        use PathProblem as P;
        for (path, problem) in [
            ("", P::NotAbsolute),
            ("a", P::NotAbsolute),
            (r"\a", P::NotAbsolute),
            ("C:", P::NotAbsolute),
            ("C:a", P::NotAbsolute),
            ("C:/a", P::NotAbsolute),
            (r"\??\C:\a", P::NotAbsolute),
            (r"\\server\c$\a", P::Network),
            (r"\\localhost\C$\Windows", P::Network),
            (r"\\?\C:\a", P::Device),
            (r"\\.\C:\a", P::Device),
            (r"\\?\UNC\server\share\a", P::Device),
            (r"C:\a/b", P::BadName),
            (r"C:\a\\b", P::BadName),
            ("C:\\a\0", P::BadName),
            (r"C:\a*", P::BadName),
            (r"C:\a\..\b", P::DotOrSpace),
            (r"C:\a\.", P::DotOrSpace),
            (r"C:\Windows.", P::DotOrSpace),
            (r"C:\Windows \x", P::DotOrSpace),
            (r"C:\a::$INDEX_ALLOCATION", P::Stream),
            (r"C:\a:b", P::Stream),
            (r"C:\nul.txt", P::DeviceName),
            (r"C:\a\Com1", P::DeviceName),
            (r"C:\PROGRA~1\x", P::ShortName),
        ] {
            assert_eq!(parse(path), Err(problem), "{path:?}");
        }
        // Nine characters before the dot cannot be an alias.
        assert!(parse(r"C:\a\LONGFI~12.TXT").is_ok());
        assert_eq!(parse(r"C:\a\LONGF~12.TXT"), Err(P::ShortName));
        assert_eq!(parse(&format!(r"C:\{}", "a".repeat(256))).err(), None);
        assert_eq!(parse(&format!(r"C:\{}", "a".repeat(257))), Err(P::TooLong));
        assert_eq!(
            WinPath::parse(&[u16::from(b'C'), COLON, BACKSLASH, 0xD800]),
            Err(P::BadName)
        );
    }
}
