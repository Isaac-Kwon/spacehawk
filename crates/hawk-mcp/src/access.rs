//! Which folders a client may have scanned.
//!
//! The path comes from a language model, which may have been misled by text it read, so
//! this is a security boundary. The text is judged completely before anything on a disk is
//! touched: merely opening `\\server\share` would send the user's credentials to another
//! computer. Then every folder on the way down to the target is looked at, from the top,
//! and nothing below a link is touched, because a link can lead to such a share too.
//!
//! Limits:
//! - A drive letter that stands for a network folder is refused unless the user allowed it
//!   with `--allow`. Finding that out opens the root of the drive, which the user has
//!   connected already.
//! - A short name such as `PROGRA~1` is not expanded. It can only make a folder inside an
//!   allowed one look as if it were outside, so the folder is refused, which is the safe
//!   side.
//! - Case is ignored on Windows, also in the rare folders that are case-sensitive.
//! - A folder replaced by a link between this check and the scan is not noticed. Whoever
//!   can do that already runs programs on this computer.

use std::io;
use std::path::{Path, PathBuf};

#[cfg(test)]
#[path = "access_tests.rs"]
mod tests;

/// Longest path in characters; Windows allows no longer one.
const MAX_PATH_CHARS: usize = 32_767;

/// Names that Windows opens as a device in any folder, with any extension.
const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// The rules for the text of a path. Chosen at run time, so that those of Windows are
/// tested everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rules {
    Windows,
    Unix,
}

impl Rules {
    /// The rules of this computer.
    fn here() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }

    fn separator(self) -> &'static str {
        match self {
            Self::Windows => "\\",
            Self::Unix => "/",
        }
    }

    fn example(self) -> &'static str {
        match self {
            Self::Windows => r"C:\Users",
            Self::Unix => "/home",
        }
    }

    fn same_name(self, a: &str, b: &str) -> bool {
        match self {
            Self::Unix => a == b,
            // Windows has its own table of the other letters. Taking two names for the same
            // that it keeps apart would open a folder that nobody allowed, so letters
            // outside ASCII must be written as in the allowed folder.
            Self::Windows => a.eq_ignore_ascii_case(b),
        }
    }
}

/// An absolute local path taken apart, without `.` and `..`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Plain {
    /// `C:\` or `/`.
    root: String,
    names: Vec<String>,
}

impl Plain {
    /// Judges the text of a path. Never touches a disk.
    fn parse(text: &str, rules: Rules) -> Result<Self, String> {
        let example = rules.example();
        if text.is_empty() {
            return Err(format!(
                "the path is empty; give the absolute path of a folder, such as {example}"
            ));
        }
        if text.contains('\0') || text.chars().count() > MAX_PATH_CHARS {
            return Err(format!(
                "this is not a valid path; give the absolute path of a folder, such as {example}"
            ));
        }
        let mut start = text.chars();
        if matches!(
            (start.next(), start.next()),
            (Some('\\' | '/'), Some('\\' | '/'))
        ) {
            return Err(format!(
                "network and device paths, which start with two slashes, are not scanned; give \
                 the path of a local folder, such as {example}"
            ));
        }

        let (root, rest) = match rules {
            Rules::Unix => ("/".to_string(), text.strip_prefix('/')),
            Rules::Windows => split_drive(text),
        };
        let Some(rest) = rest else {
            return Err(format!(
                "{text} is not an absolute path; give the whole path of a local folder, such as \
                 {example}"
            ));
        };

        let mut names: Vec<String> = Vec::new();
        let is_separator = |c| c == '/' || (rules == Rules::Windows && c == '\\');
        for name in rest.split(is_separator) {
            match name {
                "" | "." => {}
                // At the root there is nothing above, as for the system itself.
                ".." => drop(names.pop()),
                name => {
                    if rules == Rules::Windows {
                        check_windows_name(name)?;
                    }
                    names.push(name.to_string());
                }
            }
        }
        Ok(Self { root, names })
    }

    fn of_path(path: &Path, rules: Rules) -> Result<Self, String> {
        let text = path
            .to_str()
            .ok_or_else(|| format!("{} is not valid Unicode", path.display()))?;
        Self::parse(text, rules)
    }

    fn to_path(&self, rules: Rules) -> PathBuf {
        let names = self.names.join(rules.separator());
        PathBuf::from(format!("{}{names}", self.root))
    }

    /// Whether this is `folder` or something in it.
    fn is_within(&self, folder: &Self, rules: Rules) -> bool {
        // Roots are written in one way only, see `split_drive`.
        self.root == folder.root
            && self.names.len() >= folder.names.len()
            && self
                .names
                .iter()
                .zip(&folder.names)
                .all(|(a, b)| rules.same_name(a, b))
    }
}

/// Splits `c:/dir` into `C:\` and `dir`. There is no rest if the path does not start at the
/// root of a drive. `C:` alone means its root, not the current folder on that drive.
fn split_drive(text: &str) -> (String, Option<&str>) {
    let mut chars = text.chars();
    let (Some(letter), Some(':')) = (chars.next(), chars.next()) else {
        return (String::new(), None);
    };
    if !letter.is_ascii_alphabetic() {
        return (String::new(), None);
    }
    let after = chars.as_str();
    let rest = if after.is_empty() {
        Some("")
    } else {
        after.strip_prefix(['\\', '/'])
    };
    (format!("{}:\\", letter.to_ascii_uppercase()), rest)
}

/// Refuses names that Windows would not take literally.
fn check_windows_name(name: &str) -> Result<(), String> {
    if name.contains(':') {
        return Err(
            "a path may have a colon only after the drive letter; alternate data streams cannot \
             be scanned, give the path of a folder"
                .to_string(),
        );
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err(
            "the path has a character that no Windows folder name may have; give the path of one \
             folder without quotes or wildcards"
                .to_string(),
        );
    }
    // Windows drops these, so the path would mean another folder than it says.
    if name.ends_with(['.', ' ']) {
        return Err(format!(
            "the name \"{name}\" ends with a dot or a space, which Windows would drop; give the \
             exact name of the folder"
        ));
    }
    if is_device(name) {
        return Err(format!(
            "{name} is the name of a device in Windows, not of a folder; give the path of a folder"
        ));
    }
    Ok(())
}

/// Whether Windows may take a name for a device: `nul`, `NUL.txt`, `com1 .x`.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_ascii_uppercase();
    if DEVICES.contains(&stem.as_str()) {
        return true;
    }
    let number = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    let mut number = number.unwrap_or_default().chars();
    // Windows also takes the superscript digits.
    matches!(
        (number.next(), number.next()),
        (Some('0'..='9' | '¹' | '²' | '³'), None)
    )
}

/// Looks at every folder from the root down to `target`. Stops at the first link, so that
/// nothing behind it is touched.
fn check_folder(target: &Path) -> Result<(), String> {
    let mut way: Vec<&Path> = target.ancestors().collect();
    way.reverse();
    for folder in way {
        let shown = folder.display();
        let metadata = std::fs::symlink_metadata(folder).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                format!("there is no folder {shown}; check the path")
            } else {
                format!("cannot look at {shown}: {error}")
            }
        })?;
        // True for junctions and mounted folders as well, but not for OneDrive folders.
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "{shown} is a link or junction, and links are not followed; give the path of the \
                 real folder"
            ));
        }
        if !metadata.is_dir() {
            return Err(format!(
                "{shown} is not a folder; give the path of a folder"
            ));
        }
    }
    Ok(())
}

/// Whether two paths from [`Access::judge`] name the same folder.
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    let rules = Rules::here();
    match (Plain::of_path(a, rules), Plain::of_path(b, rules)) {
        (Ok(a), Ok(b)) => a.names.len() == b.names.len() && a.is_within(&b, rules),
        _ => a == b,
    }
}

/// The rules for the path of a scan.
#[derive(Debug, Clone, Default)]
pub struct Access {
    allowed: Vec<PathBuf>,
}

impl Access {
    /// Limits scans to these folders and what is in them; empty allows every local folder.
    ///
    /// The folders have to follow the same rules as those of a client: absolute, local,
    /// existing, and not reached through a link.
    pub fn new(allowed: &[PathBuf]) -> Result<Self, String> {
        let rules = Rules::here();
        let allowed = allowed
            .iter()
            .map(|folder| {
                Plain::of_path(folder, rules)
                    .and_then(|plain| literal(&plain, rules))
                    .and_then(|path| check_folder(&path).map(|()| path))
                    .map_err(|reason| format!("cannot allow {}: {reason}", folder.display()))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { allowed })
    }

    /// The folder that the client means, or why it is refused. Never touches a disk, so it
    /// cannot block; [`confirm`](Self::confirm) has to follow before the folder is scanned.
    pub fn judge(&self, requested: &str) -> Result<PathBuf, String> {
        let rules = Rules::here();
        let plain = Plain::parse(requested, rules)?;
        // Before looking at the disk, so that the answer does not tell what exists outside
        // the allowed folders.
        if !self.covers(&plain, rules) {
            let folders: Vec<String> = self
                .allowed
                .iter()
                .map(|folder| folder.display().to_string())
                .collect();
            return Err(format!(
                "{requested} is outside the folders that the user allowed; choose one of these or \
                 a folder in them: {}",
                folders.join(", ")
            ));
        }
        literal(&plain, rules)
    }

    /// Looks at a folder from [`judge`](Self::judge) on the disk. This can block for long if
    /// a drive does not answer.
    pub fn confirm(&self, folder: &Path) -> Result<(), String> {
        if self.allowed.is_empty() {
            check_not_network(folder)?;
        }
        check_folder(folder)
    }

    /// The folders given with `--allow`; empty if there is no limit.
    pub fn allowed(&self) -> &[PathBuf] {
        &self.allowed
    }

    /// Whether `path`, for example the root of a drive, may be scanned as a whole.
    ///
    /// This judges only the text of the path: whether it exists and is reached without
    /// links is up to [`confirm`](Self::confirm).
    pub fn permits(&self, path: &Path) -> bool {
        let rules = Rules::here();
        Plain::of_path(path, rules).is_ok_and(|plain| self.covers(&plain, rules))
    }

    fn covers(&self, plain: &Plain, rules: Rules) -> bool {
        self.allowed.is_empty()
            || self.allowed.iter().any(|folder| {
                Plain::of_path(folder, rules).is_ok_and(|folder| plain.is_within(&folder, rules))
            })
    }
}

/// The path of a folder whose text was accepted, if the system takes it literally.
fn literal(plain: &Plain, rules: Rules) -> Result<PathBuf, String> {
    let path = plain.to_path(rules);
    // The system resolves the text once more, still without looking at the disk. If it
    // understands something else, such as a device this file does not know, we were wrong.
    if !std::path::absolute(&path).is_ok_and(|absolute| absolute == path) {
        return Err(format!(
            "{} has a special meaning for the system; give the path of an ordinary folder",
            path.display()
        ));
    }
    Ok(path)
}

/// Refuses a folder on a drive letter that stands for a network folder.
fn check_not_network(folder: &Path) -> Result<(), String> {
    let Some(root) = folder.ancestors().last() else {
        return Ok(());
    };
    // Some file systems cannot answer this. What is wrong with the drive, if anything, is
    // then found when it is looked at.
    let is_network = std::fs::canonicalize(root).is_ok_and(|real| is_network(&real));
    if is_network {
        return Err(format!(
            "{} is a network drive, which is only scanned if the user allows it by starting \
             hawk mcp with --allow; choose a local drive or tell the user",
            root.display()
        ));
    }
    Ok(())
}

/// Whether a path from `canonicalize` leads to another computer.
fn is_network(real: &Path) -> bool {
    let text = real.to_string_lossy();
    let start = text.get(..8).unwrap_or_default();
    start.eq_ignore_ascii_case(r"\\?\UNC\")
        || (text.starts_with(r"\\") && !text.starts_with(r"\\?\"))
}
