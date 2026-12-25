//! The one place that starts external programs.
//!
//! Programs are started by absolute path from the Windows folder, with each argument
//! passed separately; no shell string is ever assembled.
//!
//! [`list_shadow_storage`], [`reveal_in_explorer`] and [`open_terminal`] are for application
//! features (KICKOFF sections 3 and 4). The other
//! functions run `fsutil` or `cmd /C mklink`, which KICKOFF section 10 allows **for tests
//! only** (including the feasibility checks). Application features must not call them.

use std::path::Path;
use std::time::Duration;

use crate::drive::DriveLetter;
use crate::error::PlatformError;

/// What an external program returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    /// Exit code, if the program ended with one.
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Runs `vssadmin list shadowstorage /for=<drive>`, which only reads. It needs administrator
/// rights; a non-zero exit code is returned as [`PlatformError::Command`].
///
/// The program is stopped after `limit`, which is reported as an I/O error of the kind
/// [`TimedOut`](std::io::ErrorKind::TimedOut).
pub fn list_shadow_storage(
    drive: DriveLetter,
    limit: Duration,
) -> Result<CommandOutput, PlatformError> {
    imp::list_shadow_storage(drive, limit)
}

/// Opens File Explorer with `path` selected in its folder; a drive root is opened itself.
/// Returns once Explorer was started, which does not prove that it showed the item.
///
/// Refuses paths that Explorer could misread: relative and device paths, more than 259
/// characters, quotes or control characters, names ending in a dot or a space.
pub fn reveal_in_explorer(path: &Path) -> Result<(), PlatformError> {
    imp::reveal_in_explorer(path)
}

/// Opens Windows PowerShell in a new window with `dir` as its current folder. The path is
/// never part of a command line. The terminal has the rights of this process.
///
/// Refuses the same paths as [`reveal_in_explorer`], and folders whose path is too long
/// to be the current folder of a process (more than 247 characters).
pub fn open_terminal(dir: &Path) -> Result<(), PlatformError> {
    imp::open_terminal(dir)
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

/// Creates the junction `link` pointing at the folder `target` with `mklink /J`.
/// **For tests only** (KICKOFF section 10).
///
/// `mklink` is built into `cmd.exe`, which interprets its command line itself, so paths
/// containing characters that `cmd.exe` treats specially are refused.
pub fn make_junction(link: &Path, target: &Path) -> Result<CommandOutput, PlatformError> {
    imp::make_junction(link, target)
}

#[cfg(windows)]
mod imp {
    use std::ffi::{OsStr, OsString};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    use super::{CommandOutput, limited};
    use crate::drive::DriveLetter;
    use crate::error::PlatformError;
    use crate::path::plain_path;

    pub fn list_shadow_storage(
        drive: DriveLetter,
        limit: Duration,
    ) -> Result<CommandOutput, PlatformError> {
        // Otherwise a console window would flash up when the GUI runs this.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let program = system32_program(std::env::var_os("SystemRoot"), "vssadmin.exe")?;
        let output = limited::run(
            Command::new(&program)
                .args(["list", "shadowstorage"])
                .arg(format!("/for={drive}"))
                .creation_flags(CREATE_NO_WINDOW),
            limit,
        )?;
        succeeded(&program, output)
    }

    const CREATE_NEW_CONSOLE: u32 = 0x10;
    /// Explorer ignores longer paths and opens some other folder.
    const MAX_EXPLORER_PATH: usize = 259;
    const MAX_CURRENT_DIR: usize = 247;

    pub fn reveal_in_explorer(path: &Path) -> Result<(), PlatformError> {
        let path = shell_path(path, MAX_EXPLORER_PATH)?;
        // Missing items would make Explorer open an unrelated folder.
        std::fs::symlink_metadata(&path)?;
        let mut command = Command::new(windows_program(
            std::env::var_os("SystemRoot"),
            Path::new("explorer.exe"),
        )?);
        if path.parent().is_none() {
            command.arg(&path);
        } else {
            command.raw_arg(select_argument(&path));
        }
        start(&mut command)
    }

    pub fn open_terminal(dir: &Path) -> Result<(), PlatformError> {
        let dir = shell_path(dir, MAX_CURRENT_DIR)?;
        if !std::fs::metadata(&dir)?.is_dir() {
            return Err(PlatformError::InvalidInput(format!(
                "not a folder: {}",
                dir.display()
            )));
        }
        let program = windows_program(
            std::env::var_os("SystemRoot"),
            Path::new(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        )?;
        start(
            Command::new(program)
                .arg("-NoLogo")
                .current_dir(dir)
                .creation_flags(CREATE_NEW_CONSOLE),
        )
    }

    /// `/select,"<path>"`. Explorer splits its command line at commas outside quotes and
    /// does not know the backslash escapes that `Command::arg` produces, so the quotes go
    /// around the path only. [`shell_path`] has made sure that it contains none itself.
    pub(super) fn select_argument(path: &Path) -> OsString {
        let mut argument = OsString::from("/select,\"");
        argument.push(path);
        argument.push("\"");
        argument
    }

    /// A plain absolute path without anything that would make a program see another path.
    pub(super) fn shell_path(path: &Path, max_len: usize) -> Result<PathBuf, PlatformError> {
        const BACKSLASH: u16 = b'\\' as u16;
        let refused = |why: &str| {
            Err(PlatformError::InvalidInput(format!(
                "{why}: {}",
                path.display()
            )))
        };
        let plain = absolute(path)?;
        let wide: Vec<u16> = plain.as_os_str().encode_wide().collect();
        if wide.len() > max_len {
            return refused("path is too long");
        }
        // The rest of a plain path has no `?`; `\\.\` starts a device path.
        if wide.starts_with(&[BACKSLASH, BACKSLASH, u16::from(b'.')])
            || wide
                .iter()
                .any(|&unit| unit < 32 || b"\"/<>|?*".iter().any(|&b| u16::from(b) == unit))
        {
            return refused("path has characters that cannot be passed on");
        }
        let body = wide.strip_suffix(&[BACKSLASH]).unwrap_or(&wide);
        if body
            .split(|&unit| unit == BACKSLASH)
            .any(|name| matches!(name.last(), Some(&last) if last == u16::from(b'.') || last == u16::from(b' ')))
        {
            return refused("path has a name ending in a dot or a space");
        }
        Ok(plain)
    }

    /// Starts a program and does not wait for it.
    fn start(command: &mut Command) -> Result<(), PlatformError> {
        let mut child = command.spawn()?;
        std::thread::spawn(move || {
            // The exit code says nothing: Explorer returns 1 on success.
            let _ = child.wait();
        });
        Ok(())
    }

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

    pub fn make_junction(link: &Path, target: &Path) -> Result<CommandOutput, PlatformError> {
        let link = mklink_path(link)?;
        let target = mklink_path(target)?;
        run(
            "cmd.exe",
            &[
                // No AutoRun commands from the registry.
                OsStr::new("/D"),
                OsStr::new("/C"),
                OsStr::new("mklink"),
                OsStr::new("/J"),
                link.as_os_str(),
                target.as_os_str(),
            ],
        )
    }

    /// An absolute path without any character that `cmd.exe` would interpret, either as
    /// an operator, an expansion or (in an unquoted argument) a separator.
    pub(super) fn mklink_path(path: &Path) -> Result<PathBuf, PlatformError> {
        // Rebuilding from the components turns `/` into `\`; `mklink` would read a `/`
        // in an unquoted argument as the start of an option.
        let path: PathBuf = absolute(path)?.components().collect();
        let special = path
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .any(|byte| b"&|<>^%!\",;=".contains(byte));
        if special {
            Err(PlatformError::InvalidInput(format!(
                "path has characters that cmd.exe would interpret: {}",
                path.display()
            )))
        } else {
            Ok(path)
        }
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
        windows_program(system_root, &Path::new("System32").join(name))
    }

    /// `<SystemRoot>\<relative>`, which must exist.
    fn windows_program(
        system_root: Option<OsString>,
        relative: &Path,
    ) -> Result<PathBuf, PlatformError> {
        let root = system_root
            .map(PathBuf::from)
            .ok_or_else(|| PlatformError::InvalidInput("SystemRoot is not set".to_string()))?;
        if !root.is_absolute() {
            return Err(PlatformError::InvalidInput(
                "SystemRoot is not an absolute path".to_string(),
            ));
        }
        let program = root.join(relative);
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
        succeeded(
            &program,
            CommandOutput {
                status: output.status.code(),
                stdout: output.stdout,
                stderr: output.stderr,
            },
        )
    }

    /// Turns a non-zero exit code into an error.
    fn succeeded(program: &Path, output: CommandOutput) -> Result<CommandOutput, PlatformError> {
        if output.status == Some(0) {
            return Ok(output);
        }
        // fsutil and vssadmin write their error messages to stdout, mklink to stderr.
        let text = format!(
            "{} {}",
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Err(PlatformError::Command {
            program: program.display().to_string(),
            status: output.status,
            output: text.trim().to_string(),
        })
    }
}

/// Running a program that may hang or print without end.
#[cfg(any(windows, test))]
mod limited {
    use std::io::{self, Read};
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{self, Receiver};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::CommandOutput;

    /// Most bytes accepted from each output stream.
    const MAX_OUTPUT: u64 = 1024 * 1024;
    const POLL: Duration = Duration::from_millis(20);

    /// Runs `command` to its end, but kills it after `limit`.
    pub fn run(command: &mut Command, limit: Duration) -> io::Result<CommandOutput> {
        let timed_out = || io::Error::new(io::ErrorKind::TimedOut, "the program did not finish");
        let started = Instant::now();
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // Both streams are drained while waiting; a full pipe would block the program.
        let stdout = drain(child.stdout.take());
        let stderr = drain(child.stderr.take());
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if started.elapsed() >= limit {
                // Not waited for: a process stuck in the kernel would block us as well.
                let _ = child.kill();
                return Err(timed_out());
            }
            thread::sleep(POLL);
        };
        // A process started by the program could still hold the pipes open.
        let rest = limit
            .saturating_sub(started.elapsed())
            .max(Duration::from_secs(1));
        let collect = |stream: Receiver<io::Result<Vec<u8>>>| -> io::Result<Vec<u8>> {
            stream.recv_timeout(rest).map_err(|_| timed_out())?
        };
        Ok(CommandOutput {
            status: status.code(),
            stdout: collect(stdout)?,
            stderr: collect(stderr)?,
        })
    }

    fn drain(stream: Option<impl Read + Send + 'static>) -> Receiver<io::Result<Vec<u8>>> {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            // The receiver is gone if the time ran out.
            let _ = sender.send(read_limited(stream));
        });
        receiver
    }

    fn read_limited(stream: Option<impl Read>) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        if let Some(stream) = stream {
            let read = stream.take(MAX_OUTPUT + 1).read_to_end(&mut bytes)?;
            let complete = u64::try_from(read).is_ok_and(|read| read <= MAX_OUTPUT);
            if !complete {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the program printed too much",
                ));
            }
        }
        Ok(bytes)
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;
    use std::time::Duration;

    use super::CommandOutput;
    use crate::drive::DriveLetter;
    use crate::error::PlatformError;

    pub fn list_shadow_storage(
        _drive: DriveLetter,
        _limit: Duration,
    ) -> Result<CommandOutput, PlatformError> {
        Err(PlatformError::Unsupported)
    }

    pub fn reveal_in_explorer(_path: &Path) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported)
    }

    pub fn open_terminal(_dir: &Path) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported)
    }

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

    pub fn make_junction(_link: &Path, _target: &Path) -> Result<CommandOutput, PlatformError> {
        Err(PlatformError::Unsupported)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::imp::{mklink_path, select_argument, shell_path, system32_program};
    use super::limited;
    use std::ffi::OsString;
    use std::io::ErrorKind;
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn stops_a_program_that_runs_too_long() {
        let ping = system32_program(std::env::var_os("SystemRoot"), "ping.exe").unwrap();
        let started = Instant::now();
        let error = limited::run(
            Command::new(ping).args(["-n", "60", "127.0.0.1"]),
            Duration::from_millis(300),
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn refuses_paths_that_cmd_would_interpret() {
        assert!(mklink_path(Path::new(r"C:\Temp\a b (1)")).is_ok());
        let slashes = mklink_path(Path::new("C:/Temp/a")).unwrap();
        assert_eq!(slashes.as_os_str(), r"C:\Temp\a");
        assert!(mklink_path(Path::new(r"C:\Temp\a&b")).is_err());
        assert!(mklink_path(Path::new(r"C:\Temp\%TEMP%")).is_err());
        assert!(mklink_path(Path::new("relative")).is_err());
    }

    #[test]
    fn quotes_only_the_path_for_explorer() {
        let path = shell_path(Path::new(r"C:\a b\c,d=e.txt"), 259).unwrap();
        assert_eq!(select_argument(&path), r#"/select,"C:\a b\c,d=e.txt""#);
    }

    #[test]
    fn refuses_paths_that_explorer_could_misread() {
        for path in [
            r"C:\",
            r"C:\a\",
            r"\\?\C:\a",
            r"\\server\share\a.txt",
            r"C:\\a",
        ] {
            assert!(shell_path(Path::new(path), 259).is_ok(), "{path}");
        }
        let long = format!(r"C:\{}", "a".repeat(300));
        for path in [
            "a",
            r"C:a",
            r"\a",
            "C:/a",
            r"C:\a\..",
            r"C:\a.",
            r"C:\a \b",
            "C:\\a\"b",
            "C:\\a\nb",
            r"\\.\C:\a",
            r"\\?\Volume{0}\a",
            &long,
        ] {
            assert!(shell_path(Path::new(path), 259).is_err(), "{path}");
        }
    }

    #[test]
    fn resolves_only_existing_programs_under_an_absolute_root() {
        assert!(system32_program(None, "fsutil.exe").is_err());
        assert!(system32_program(Some(OsString::from("Windows")), "fsutil.exe").is_err());
        let root = std::env::var_os("SystemRoot");
        assert!(system32_program(root.clone(), "no-such-program.exe").is_err());
        assert!(system32_program(root, "fsutil.exe").is_ok());
    }
}

#[cfg(all(test, unix))]
mod limited_tests {
    use super::limited;
    use std::io::ErrorKind;
    use std::process::Command;
    use std::time::{Duration, Instant};

    fn shell(script: &str, limit: Duration) -> std::io::Result<super::CommandOutput> {
        limited::run(Command::new("/bin/sh").args(["-c", script]), limit)
    }

    #[test]
    fn collects_both_streams_and_the_exit_code() {
        let output = shell("echo out; echo err >&2; exit 3", Duration::from_secs(30)).unwrap();
        assert_eq!(output.status, Some(3));
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"err\n");
    }

    #[test]
    fn stops_a_program_that_runs_too_long() {
        let started = Instant::now();
        let error = shell("exec sleep 60", Duration::from_millis(200)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn refuses_endless_output() {
        let error = shell("exec cat /dev/zero", Duration::from_secs(30)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
    }
}
