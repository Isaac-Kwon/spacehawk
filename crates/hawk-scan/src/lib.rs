#![forbid(unsafe_code)]
//! Scanning for spacehawk: the NTFS MFT scanner and the directory walker.
//!
//! This crate only interprets data and never talks to the operating system itself. The
//! NTFS parsers work on bytes the caller read (from a volume or an image file), and the
//! directory walker reads through [`source::DirSource`], whose real implementation goes
//! through `hawk-platform`. Both can therefore be tested on any system. Scanning is
//! read-only.
//!
//! All on-disk data is untrusted: parsers read through [`bytes`], use checked
//! arithmetic and return errors instead of panicking.
//!
//! Both scanners implement [`Scanner`] and produce the same model, a
//! [`hawk_model::Tree`] inside a [`ScanResult`].

pub mod bytes;
pub mod estimate;
pub mod mft;
pub mod ntfs;
pub mod reconcile;
pub mod source;
pub mod walker;

mod scan;

pub use mft::{NtfsSummary, scan_best};
pub use scan::{
    CancelToken, Progress, ScanError, ScanOptions, ScanResult, ScanStats, Scanner, Skipped,
    join_results,
};
