//! Why something was refused, and what happened to each item.

use std::fmt;
use std::path::PathBuf;

use crate::path::PathProblem;
use crate::protect::Protected;

/// What differs between the scan and the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Kind,
    Size,
    Created,
    Modified,
    Attributes,
    /// Something in the folder was added, removed or changed.
    Contents,
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Kind => "its kind",
            Self::Size => "its size",
            Self::Created => "its creation time",
            Self::Modified => "its modified time",
            Self::Attributes => "its attributes",
            Self::Contents => "its contents",
        })
    }
}

/// Why an item is not deleted. Nothing was done to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Path(PathProblem),
    Protected(Protected),
    /// The item is a symbolic link or junction.
    Link,
    /// The folder has a link or another reparse point in it.
    ContainsLink,
    /// The item is some other kind of reparse point.
    Reparse,
    /// The contents, or some of them, are only online. Deleting would delete them there.
    OnlineOnly,
    /// Marked as hidden and system, as Windows does with its own files.
    SystemFile,
    /// Windows deletes permanently here even when asked for the Recycle Bin.
    AppData,
    /// Listed twice, or inside another item of the plan.
    InsideAnother,
    /// The scan has no creation or modified time to compare with.
    UnknownTimes,
    /// The scan could not read the whole folder, or it holds too many entries.
    UnknownContents,

    /// Nothing is there any more.
    Missing,
    Changed(Change),
    Unreadable(String),
    /// A folder above the item is a link or another reparse point.
    LinkAbove,
    /// The path leads to another place, for example through a substituted drive.
    Alias,

    /// A test item in the same folder was not moved to the Recycle Bin.
    NotRecyclable,
    /// The Recycle Bin could not be tested in this folder.
    ProbeFailed(String),
    /// A test item as large as everything to be recycled did not go to the Recycle Bin.
    BinTooSmall {
        needed: u64,
    },
    /// Too little free space to test whether so much fits in the Recycle Bin.
    NoRoomToTest {
        needed: u64,
    },
    /// The path inside the Recycle Bin would be too long.
    TooLongForBin,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Path(problem) => return write!(f, "{problem}"),
            Self::Protected(reason) => return write!(f, "protected: {reason}"),
            Self::Link => "it is a link",
            Self::ContainsLink => "it contains a link or another reparse point",
            Self::Reparse => "it is a reparse point",
            Self::OnlineOnly => "its contents are only online",
            Self::SystemFile => "it is marked as a file of the operating system",
            Self::AppData => {
                "Windows deletes permanently in the application data folders instead of recycling"
            }
            Self::InsideAnother => "it is listed twice or inside another item",
            Self::UnknownTimes => "its times are not known from the scan",
            Self::UnknownContents => "its contents are not completely known from the scan",
            Self::Missing => "it no longer exists",
            Self::Changed(change) => return write!(f, "{change} changed since the scan"),
            Self::Unreadable(error) => return write!(f, "it cannot be checked: {error}"),
            Self::LinkAbove => "a folder above it is a link",
            Self::Alias => "its path leads to another place",
            Self::NotRecyclable => "its folder has no working Recycle Bin",
            Self::ProbeFailed(error) => {
                return write!(f, "the Recycle Bin could not be tested: {error}");
            }
            Self::BinTooSmall { needed } => {
                return write!(f, "the Recycle Bin does not take {needed} bytes");
            }
            Self::NoRoomToTest { needed } => {
                return write!(
                    f,
                    "not enough free space to test whether the Recycle Bin takes {needed} bytes"
                );
            }
            Self::TooLongForBin => "a path would be too long inside the Recycle Bin",
        })
    }
}

/// Why an accepted item was not tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotAttempted {
    Cancelled,
    /// An earlier item was deleted or partly removed without reaching the Recycle Bin.
    StoppedAfterFailure,
}

/// What happened to one item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// In the Recycle Bin; its record and data were found there.
    Recycled {
        path: Vec<u16>,
        /// The `$R` file or folder.
        data_path: PathBuf,
    },
    /// Gone from its folder, but not found in the Recycle Bin (any more). It was probably
    /// deleted permanently. The user must be told.
    RecycledUnverified { path: Vec<u16> },
    /// Deleted permanently, as asked.
    Deleted { path: Vec<u16> },
    /// Not deleted: a check failed.
    Refused { path: Vec<u16>, reason: Refusal },
    /// Not deleted: Windows reported an error.
    Failed { path: Vec<u16>, error: String },
    /// A folder that is still there but has changed: part of it may be gone.
    Partial { path: Vec<u16>, error: String },
    NotAttempted {
        path: Vec<u16>,
        reason: NotAttempted,
    },
}

impl Outcome {
    pub fn path(&self) -> &[u16] {
        match self {
            Self::Recycled { path, .. }
            | Self::RecycledUnverified { path }
            | Self::Deleted { path }
            | Self::Refused { path, .. }
            | Self::Failed { path, .. }
            | Self::Partial { path, .. }
            | Self::NotAttempted { path, .. } => path,
        }
    }

    /// Whether the item is no longer in its folder.
    pub fn is_gone(&self) -> bool {
        matches!(
            self,
            Self::Recycled { .. } | Self::RecycledUnverified { .. } | Self::Deleted { .. }
        )
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", String::from_utf16_lossy(self.path()))?;
        match self {
            Self::Recycled { .. } => f.write_str("moved to the Recycle Bin"),
            Self::RecycledUnverified { .. } => {
                f.write_str("gone, but not in the Recycle Bin; probably deleted permanently")
            }
            Self::Deleted { .. } => f.write_str("deleted permanently"),
            Self::Refused { reason, .. } => write!(f, "not deleted: {reason}"),
            Self::Failed { error, .. } => write!(f, "not deleted: {error}"),
            Self::Partial { error, .. } => write!(f, "possibly partly deleted: {error}"),
            Self::NotAttempted { reason, .. } => f.write_str(match reason {
                NotAttempted::Cancelled => "not tried: cancelled",
                NotAttempted::StoppedAfterFailure => "not tried: stopped after a failure",
            }),
        }
    }
}
