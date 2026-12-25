#![forbid(unsafe_code)]

//! The file tree of a scan, its totals, filters and extension statistics.
//!
//! Everything here is platform independent. Both scanners build a [`Tree`] by
//! appending children; the totals of every folder are always up to date, so partial
//! results can be shown while a scan is still running.

mod ext;
mod filter;
pub mod format;
pub mod names;
pub mod synth;
mod tree;

pub use ext::ExtensionStat;
pub use filter::Filter;
pub use tree::{ModelError, NewNode, NodeFlags, NodeId, NodeKind, Tree};
