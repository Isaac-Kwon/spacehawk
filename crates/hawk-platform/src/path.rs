//! Converting verbatim (`\\?\`) paths to the plain form.
//!
//! `std::fs::canonicalize` returns verbatim paths on Windows, but WinRT, `fsutil` and the
//! Recycle Bin index all use plain ones.

use std::path::{Path, PathBuf};

const BACKSLASH: u16 = b'\\' as u16;

/// Strips the verbatim prefix from a UTF-16 path: `\\?\C:\x` becomes `C:\x` and
/// `\\?\UNC\server\share` becomes `\\server\share`. Other paths, including other
/// verbatim forms such as `\\?\Volume{...}`, are returned unchanged.
pub fn strip_verbatim_wide(path: &[u16]) -> Vec<u16> {
    let prefix = [BACKSLASH, BACKSLASH, u16::from(b'?'), BACKSLASH];
    let Some(rest) = path.strip_prefix(&prefix) else {
        return path.to_vec();
    };
    let unc = [u16::from(b'U'), u16::from(b'N'), u16::from(b'C'), BACKSLASH];
    if let Some(share) = rest.strip_prefix(&unc) {
        let mut plain = vec![BACKSLASH, BACKSLASH];
        plain.extend_from_slice(share);
        return plain;
    }
    let is_drive = matches!(
        rest,
        [letter, colon, ..]
            if u8::try_from(*letter).is_ok_and(|l| l.is_ascii_alphabetic())
                && *colon == u16::from(b':')
    );
    if is_drive {
        rest.to_vec()
    } else {
        path.to_vec()
    }
}

/// [`strip_verbatim_wide`] for a `Path`. Returns the path unchanged on other platforms.
#[cfg(windows)]
pub fn plain_path(path: &Path) -> PathBuf {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    PathBuf::from(OsString::from_wide(&strip_verbatim_wide(&wide)))
}

/// [`strip_verbatim_wide`] for a `Path`. Returns the path unchanged on other platforms.
#[cfg(not(windows))]
pub fn plain_path(path: &Path) -> PathBuf {
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(text: &str) -> String {
        let wide: Vec<u16> = text.encode_utf16().collect();
        String::from_utf16_lossy(&strip_verbatim_wide(&wide))
    }

    #[test]
    fn strips_verbatim_prefixes() {
        assert_eq!(strip(r"\\?\C:\Temp\a.txt"), r"C:\Temp\a.txt");
        assert_eq!(strip(r"\\?\UNC\server\share\a"), r"\\server\share\a");
    }

    #[test]
    fn leaves_other_paths_alone() {
        for path in [
            r"C:\Temp",
            r"\\server\share",
            r"\\?\Volume{0000}\a",
            r"\\?\",
            r"\\.\C:",
            "",
        ] {
            assert_eq!(strip(path), path);
        }
    }
}
