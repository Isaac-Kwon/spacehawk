//! The one place that starts external programs.
//!
//! Programs are started by absolute path from `System32`, with each argument passed
//! separately; no shell string is ever assembled.
//!
//! The functions here run `fsutil`, which KICKOFF section 10 allows **for tests only**
//! (including the feasibility checks). Application features must not call them.

use std::path::Path;

use crate::error::PlatformError;

/// What an external program returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    /// Exit code, if the program ended with one.
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Runs `fsutil sparse setflag <path>`. **For tests only** (KICKOFF section 10).
/// A non-zero exit code is returned as [`PlatformError::Command`].
pub fn set_sparse_flag(path: &Path) -> Result<CommandOutput, PlatformError> {
    imp::set_sparse_flag(path)
}

/// Runs `fsutil sparse setrange <path> <offset> <length>`, which deallocates that range of
/// a sparse file. **For tests only** (KICKOFF section 10).
/// A non-zero exit code is returned as [`PlatformError::Command`].
pub fn deallocate_range(
    path: &Path,
    offset: u64,
    length: u64,
) -> Result<CommandOutput, PlatformError> {
    imp::deallocate_range(path, offset, length)
}

#[cfg(windows)]
mod imp {
    use std::ffi::{OsStr, OsString};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use super::CommandOutput;
    use crate::error::PlatformError;
    use crate::path::plain_path;

    pub fn set_sparse_flag(path: &Path) -> Result<CommandOutput, PlatformError> {
        let path = absolute(path)?;
        run(
            "fsutil.exe",
            &[
                OsStr::new("sparse"),
                OsStr::new("setflag"),
                path.as_os_str(),
            ],
        )
    }

    pub fn deallocate_range(
        path: &Path,
        offset: u64,
        length: u64,
    ) -> Result<CommandOutput, PlatformError> {
        let path = absolute(path)?;
        let offset = OsString::from(offset.to_string());
        let length = OsString::from(length.to_string());
        run(
            "fsutil.exe",
            &[
                OsStr::new("sparse"),
                OsStr::new("setrange"),
                path.as_os_str(),
                &offset,
                &length,
            ],
        )
    }

    /// An absolute path cannot be mistaken for an option by the program.
    fn absolute(path: &Path) -> Result<PathBuf, PlatformError> {
        let plain = plain_path(path);
        if plain.is_absolute() {
            Ok(plain)
        } else {
            Err(PlatformError::InvalidInput(format!(
                "path is not absolute: {}",
                plain.display()
            )))
        }
    }

    /// `<SystemRoot>\System32\<name>`, so that nothing is searched for on `PATH`.
    pub(super) fn system32_program(
        system_root: Option<OsString>,
        name: &str,
    ) -> Result<PathBuf, PlatformError> {
        let root = system_root
            .map(PathBuf::from)
            .ok_or_else(|| PlatformError::InvalidInput("SystemRoot is not set".to_string()))?;
        if !root.is_absolute() {
            return Err(PlatformError::InvalidInput(
                "SystemRoot is not an absolute path".to_string(),
            ));
        }
        let program = root.join("System32").join(name);
        if program.is_file() {
            Ok(program)
        } else {
            Err(PlatformError::InvalidInput(format!(
                "program not found: {}",
                program.display()
            )))
        }
    }

    fn run(name: &str, args: &[&OsStr]) -> Result<CommandOutput, PlatformError> {
        let program = system32_program(std::env::var_os("SystemRoot"), name)?;
        let output = Command::new(&program)
            .args(args)
            .stdin(Stdio::null())
            .output()?;
        if !output.status.success() {
            // fsutil writes its error messages to stdout.
            let text = format!(
                "{} {}",
                String::from_utf8_lossy(&output.stdout).trim(),
                String::from_utf8_lossy(&output.stderr).trim()
            );
            return Err(PlatformError::Command {
                program: program.display().to_string(),
                status: output.status.code(),
                output: text.trim().to_string(),
            });
        }
        Ok(CommandOutput {
            status: output.status.code(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    use super::CommandOutput;
    use crate::error::PlatformError;

    pub fn set_sparse_flag(_path: &Path) -> Result<CommandOutput, PlatformError> {
        Err(PlatformError::Unsupported)
    }

    pub fn deallocate_range(
        _path: &Path,
        _offset: u64,
        _length: u64,
    ) -> Result<CommandOutput, PlatformError> {
        Err(PlatformError::Unsupported)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::imp::system32_program;
    use std::ffi::OsString;

    #[test]
    fn resolves_only_existing_programs_under_an_absolute_root() {
        assert!(system32_program(None, "fsutil.exe").is_err());
        assert!(system32_program(Some(OsString::from("Windows")), "fsutil.exe").is_err());
        let root = std::env::var_os("SystemRoot");
        assert!(system32_program(root.clone(), "no-such-program.exe").is_err());
        assert!(system32_program(root, "fsutil.exe").is_ok());
    }
}
