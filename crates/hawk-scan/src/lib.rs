#![forbid(unsafe_code)]
//! Scanning for spacehawk: the NTFS MFT scanner and the directory walker.
//!
//! Everything here is platform independent. Callers read the bytes (from a volume or
//! from an image file) and this crate only interprets them, so the parsers can be
//! tested on any system.
//!
//! All on-disk data is untrusted: parsers read through [`bytes`], use checked
//! arithmetic and return errors instead of panicking.
//!
//! For milestone M0 only the NTFS boot sector parser ([`ntfs::boot`]) exists.

pub mod bytes;
pub mod ntfs;
