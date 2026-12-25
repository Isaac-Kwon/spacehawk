//! The error type of this crate.

use std::fmt;
use std::io;

/// HRESULT for `ERROR_ACCESS_DENIED`.
const E_ACCESSDENIED: i32 = 0x8007_0005_u32 as i32;

/// Everything that can go wrong in `hawk-platform`.
#[derive(Debug)]
pub enum PlatformError {
    /// A file or volume operation failed.
    Io(io::Error),
    /// A WinRT call failed; `code` is the HRESULT.
    WinRt { code: i32, message: String },
    /// The operation exists only on Windows.
    Unsupported,
    /// Data from the system did not have the expected form.
    Malformed(String),
    /// The caller passed an argument that cannot be used.
    InvalidInput(String),
    /// An external program ran but reported failure.
    Command {
        program: String,
        status: Option<i32>,
        output: String,
    },
}

impl PlatformError {
    /// True when the operation was refused for lack of rights.
    pub fn is_access_denied(&self) -> bool {
        match self {
            Self::Io(error) => error.kind() == io::ErrorKind::PermissionDenied,
            Self::WinRt { code, .. } => *code == E_ACCESSDENIED,
            _ => false,
        }
    }
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::WinRt { code, message } => {
                write!(f, "WinRT error 0x{code:08X}: {message}")
            }
            Self::Unsupported => f.write_str("unsupported on this platform"),
            Self::Malformed(what) => write!(f, "malformed data: {what}"),
            Self::InvalidInput(what) => write!(f, "invalid input: {what}"),
            Self::Command {
                program,
                status,
                output,
            } => {
                let status = status.map_or_else(|| "none".to_string(), |code| code.to_string());
                write!(f, "{program} failed (exit code {status}): {output}")
            }
        }
    }
}

impl std::error::Error for PlatformError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for PlatformError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_access_denied() {
        let io_error = PlatformError::from(io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(io_error.is_access_denied());
        let winrt = PlatformError::WinRt {
            code: E_ACCESSDENIED,
            message: String::new(),
        };
        assert!(winrt.is_access_denied());
        assert!(!PlatformError::Unsupported.is_access_denied());
    }
}
