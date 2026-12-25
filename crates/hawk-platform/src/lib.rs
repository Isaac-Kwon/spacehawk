#![forbid(unsafe_code)]

//! Everything in spacehawk that talks to the operating system beyond the portable
//! standard library: raw volume reads, safe WinRT calls, reading the Recycle Bin index
//! and launching external programs.
//!
//! This is the only crate that may use the `windows` crate, `std::process::Command` or
//! open raw volumes. Every public function exists on every platform; Windows-only ones
//! return [`PlatformError::Unsupported`] elsewhere.

pub mod app_files;
pub mod clipboard;
pub mod drive;
pub mod drives;
pub mod error;
pub mod fs;
pub mod launch;
pub mod local_time;
pub mod path;
pub mod recycle_bin;
pub mod volume;
pub mod vss;
pub mod winrt;

pub use drive::DriveLetter;
pub use error::PlatformError;
