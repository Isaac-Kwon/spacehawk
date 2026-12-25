//! Finding folders without any files.
//!
//! The user may delete what is found, so in doubt a folder is left out: when something in it
//! could not be read, when it holds a link or an online-only entry, and in places where empty
//! folders are normal. Names are compared ignoring ASCII case.

use std::cmp::Reverse;

use crate::artifacts::{INSTALL_PLACES, is_named, parts};
use crate::{NodeFlags, NodeId, NodeKind, Tree};

/// A folder with nothing but folders in it, however deep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmptyFolder {
    pub id: NodeId,
    /// The folders inside, at all levels.
    pub folders: u64,
}

/// The result of [`empty_folders`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmptyFolders {
    /// Most folders inside first, then the one unchanged for longest. None contains another.
    pub entries: Vec<EmptyFolder>,
    /// How many were found, also those that the limit left out.
    pub total: u64,
    /// The scan, or that of one of the drives, lost entries without knowing from where
    /// ([`NodeFlags::ENTRIES_LOST`]), so nothing in it is known to be empty.
    pub lost: bool,
    /// The scan started inside a place of Windows or of programs, where nothing is reported.
    pub in_program_place: bool,
}

/// Closed at the top of a drive only, because the names are common elsewhere. Names starting
/// with `$` are added in the code.
const TOP_PLACES: [&str; 14] = [
    "Windows",
    "Windows.old",
    "Documents and Settings",
    "Recycler",
    "Recovery",
    "Boot",
    "EFI",
    "Config.Msi",
    "WindowsApps",
    "WpSystem",
    "MSOCache",
    "PerfLogs",
    // Windows makes it empty on purpose: it protects against an attack on updates.
    "inetpub",
    "OneDriveTemp",
];

/// Closed wherever they are, in addition to [`INSTALL_PLACES`].
const PLACES: [&str; 6] = [
    "Program Files (Arm)",
    "$Recycle.Bin",
    "System Volume Information",
    ".git",
    ".hg",
    ".svn",
];

/// Profiles that Windows copies or redirects.
const SYSTEM_PROFILES: [&str; 3] = ["Default", "Default User", "All Users"];

/// Folders that Windows or OneDrive expects in a profile. OneDrive uses translated names.
const KNOWN_FOLDERS: [&str; 24] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Music",
    "Pictures",
    "Videos",
    "Favorites",
    "Links",
    "Contacts",
    "Searches",
    "Saved Games",
    "3D Objects",
    "Libraries",
    "AccountPictures",
    "My Documents",
    "My Music",
    "My Pictures",
    "My Videos",
    "바탕 화면",
    "문서",
    "다운로드",
    "음악",
    "사진",
    "동영상",
];
const MEDIA_FOLDERS: [&str; 6] = [
    "Pictures",
    "Videos",
    "My Pictures",
    "My Videos",
    "사진",
    "동영상",
];
/// What Windows and OneDrive make in [`MEDIA_FOLDERS`].
const IN_MEDIA: [&str; 7] = [
    "Camera Roll",
    "Saved Pictures",
    "Screenshots",
    "Captures",
    "카메라 앨범",
    "저장된 사진",
    "스크린샷",
];

// What a folder directly holds, as bits.
const REGISTRY: u8 = 1;
const GIT_HEAD: u8 = 1 << 1;
const GIT_OBJECTS: u8 = 1 << 2;
const GIT_REFS: u8 = 1 << 3;
const SYSTEM32: u8 = 1 << 4;
/// Git no longer recognizes a repository when one of its empty folders is gone.
const REPOSITORY: u8 = GIT_HEAD | GIT_OBJECTS | GIT_REFS;

// File attributes of Windows.
const HIDDEN_SYSTEM: u32 = 0x2 | 0x4;
/// `REPARSE_POINT`, `OFFLINE`, `RECALL_ON_OPEN` and `RECALL_ON_DATA_ACCESS`. The scanners set
/// no flag for a folder that is only online.
const SPECIAL: u32 = 0x400 | 0x1000 | 0x4_0000 | 0x40_0000;

/// Where a folder is, which decides about the folders in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Place {
    #[default]
    Ordinary,
    /// The root of a drive.
    Top,
    /// The folder of all profiles.
    Users,
    Profile,
    /// A folder of OneDrive in a profile.
    Cloud,
    /// A known folder for pictures or videos.
    Media,
    /// Some other known folder, which is not reported itself.
    Known,
    /// Belongs to Windows or to programs with everything in it.
    Closed,
}

#[derive(Debug, Clone, Copy, Default)]
struct Facts {
    place: Place,
    holds: u8,
    /// The folder is not empty, or not known to be, or must stay.
    kept: bool,
}

/// Finds the folders whose whole subtree holds no file. A file of 0 bytes is a file.
///
/// Of folders inside each other only the topmost is reported. The scan root and the drives of
/// a joined tree never are, and neither are the places named in this module and the folders
/// around them. The tree must be that of a finished scan: a folder that was not reached yet
/// looks empty.
///
/// `limit` is the number of entries to return. Takes a few passes over the tree.
pub fn empty_folders(tree: &Tree, limit: usize) -> EmptyFolders {
    // Indices are `u32`, so the length always fits.
    let ids = || (0..u32::try_from(tree.len()).unwrap_or(u32::MAX)).map(NodeId);
    let mut facts = vec![Facts::default(); tree.len()];
    let is_label = |id: NodeId| tree.is_joined() && id == tree.root();
    let is_top = |id: NodeId| tree.parent(id).is_none_or(is_label);

    for id in ids() {
        let holds = evidence(tree, id);
        if holds != 0
            && let Some(entry) = tree
                .parent(id)
                .and_then(|parent| get_mut(&mut facts, parent))
        {
            entry.holds |= holds;
        }
    }

    // Parents have smaller indices than their children, so going down is one pass in index
    // order, and going up is one in reverse order.
    let mut found = EmptyFolders::default();
    for id in ids() {
        if is_label(id) {
            continue;
        }
        let holds = get(&facts, id).holds;
        let name = tree.name_bytes(id);
        let place = if is_top(id) {
            let place = place_of_root(name, holds);
            found.in_program_place |= place == Place::Closed;
            if tree.flags(id).contains(NodeFlags::ENTRIES_LOST) {
                found.lost = true;
                Place::Closed
            } else {
                place
            }
        } else {
            let outer = tree.parent(id).map(|parent| get(&facts, parent).place);
            place_in(outer.unwrap_or_default(), name, holds)
        };
        if let Some(entry) = get_mut(&mut facts, id) {
            entry.place = place;
            entry.kept = is_top(id) || place != Place::Ordinary || !is_plain_folder(tree, id);
        }
    }
    for id in ids().rev() {
        if get(&facts, id).kept
            && let Some(entry) = tree
                .parent(id)
                .and_then(|parent| get_mut(&mut facts, parent))
        {
            entry.kept = true;
        }
    }

    // The unknown time 0 comes last.
    let age = |id| tree.modified(id).wrapping_sub(1);
    let mut empty: Vec<EmptyFolder> = ids()
        .filter(|&id| !get(&facts, id).kept)
        .filter(|&id| {
            tree.parent(id)
                .is_some_and(|parent| get(&facts, parent).kept)
        })
        .map(|id| EmptyFolder {
            id,
            folders: tree.dir_count(id),
        })
        .collect();
    empty.sort_unstable_by_key(|entry| (Reverse(entry.folders), age(entry.id), entry.id));
    found.total = empty.len() as u64;
    empty.truncate(limit);
    found.entries = empty;
    found
}

fn get(facts: &[Facts], id: NodeId) -> Facts {
    facts.get(id.0 as usize).copied().unwrap_or_default()
}

fn get_mut(facts: &mut [Facts], id: NodeId) -> Option<&mut Facts> {
    facts.get_mut(id.0 as usize)
}

/// Whether the entry is a folder that was listed completely and is nothing special.
fn is_plain_folder(tree: &Tree, id: NodeId) -> bool {
    let doubts = [
        NodeFlags::LINK,
        NodeFlags::REPARSE_OTHER,
        NodeFlags::ONLINE_ONLY,
        NodeFlags::UNREADABLE,
        NodeFlags::ENTRIES_MISSING,
        NodeFlags::ENTRIES_LOST,
    ];
    let (flags, attributes) = (tree.flags(id), tree.attributes(id));
    tree.kind(id) == NodeKind::Dir
        && !doubts.into_iter().any(|doubt| flags.contains(doubt))
        && attributes & SPECIAL == 0
        // Both together mark what belongs to Windows.
        && attributes & HIDDEN_SYSTEM != HIDDEN_SYSTEM
}

/// What the entry says about the folder that holds it.
fn evidence(tree: &Tree, id: NodeId) -> u8 {
    let name = tree.name_bytes(id);
    let known: &[(&str, u8)] = match tree.kind(id) {
        NodeKind::File => &[("NTUSER.DAT", REGISTRY), ("HEAD", GIT_HEAD)],
        NodeKind::Dir => &[
            ("objects", GIT_OBJECTS),
            ("refs", GIT_REFS),
            ("System32", SYSTEM32),
        ],
    };
    known
        .iter()
        .find(|(known, _)| is_named(name, known))
        .map_or(0, |&(_, bit)| bit)
}

fn is_one_of(name: &[u8], known: &[&str]) -> bool {
    known.iter().any(|known| is_named(name, known))
}

/// The place of a folder in a folder at `outer`.
fn place_in(outer: Place, name: &[u8], holds: u8) -> Place {
    let begins = |start: &[u8]| {
        name.get(..start.len())
            .is_some_and(|begin| begin.eq_ignore_ascii_case(start))
    };
    let is_bare = name.len().checked_sub(4).and_then(|at| name.get(at..));
    if outer == Place::Closed
        || is_one_of(name, &INSTALL_PLACES)
        || is_one_of(name, &PLACES)
        || is_bare.is_some_and(|end| is_named(end, ".git"))
        || holds & REPOSITORY == REPOSITORY
        || holds & SYSTEM32 != 0
    {
        return Place::Closed;
    }
    let closed_here = match outer {
        Place::Top => begins(b"$") || is_one_of(name, &TOP_PLACES),
        Place::Users => is_one_of(name, &SYSTEM_PROFILES),
        // `.nuget`, `.docker` and the like belong to programs.
        Place::Profile => begins(b"."),
        _ => false,
    };
    if closed_here {
        return Place::Closed;
    }
    if holds & REGISTRY != 0 {
        return Place::Profile;
    }
    match outer {
        Place::Users => Place::Profile,
        Place::Top if is_named(name, "Users") => Place::Users,
        Place::Profile if begins(b"OneDrive") => Place::Cloud,
        // People move their known folders to the top of another drive.
        Place::Top | Place::Profile | Place::Cloud if is_one_of(name, &MEDIA_FOLDERS) => {
            Place::Media
        }
        Place::Top | Place::Profile | Place::Cloud if is_one_of(name, &KNOWN_FOLDERS) => {
            Place::Known
        }
        Place::Media if is_one_of(name, &IN_MEDIA) => Place::Known,
        _ => Place::Ordinary,
    }
}

/// Whether a name may be the short form of another, such as `PROGRA~1` for `Program Files`,
/// which then cannot be recognized.
fn is_short_name(name: &[u8]) -> bool {
    let stem = name.split(|&byte| byte == b'.').next().unwrap_or_default();
    let digits = stem.iter().rev().take_while(|b| b.is_ascii_digit()).count();
    let before = stem
        .len()
        .checked_sub(digits + 1)
        .and_then(|at| stem.get(at));
    stem.len() <= 8 && digits > 0 && before == Some(&b'~')
}

/// The place of a scan root, whose name is a whole path.
fn place_of_root(path: &[u8], holds: u8) -> Place {
    let mut names = parts(path).peekable();
    // The part that names the volume: `C:`, `\\server\share`, `\\?\C:`, `\\?\UNC\server\share`.
    let mut is_absolute = path.starts_with(b"\\") || path.starts_with(b"/");
    if path.starts_with(br"\\") {
        let is_verbatim = matches!(names.next(), Some(b"?" | b"."));
        let volume = names.next().unwrap_or_default();
        if is_verbatim && is_named(volume, "UNC") {
            names.nth(1);
        }
    } else if names.next_if(|name| name.ends_with(b":")).is_some() {
        is_absolute = true;
    }
    let mut place = Place::Top;
    while let Some(name) = names.next() {
        // Only the last folder is in the tree.
        let holds = if names.peek().is_none() { holds } else { 0 };
        place = if is_short_name(name) {
            Place::Closed
        } else {
            place_in(place, name, holds)
        };
    }
    // The root of an image of a volume can have any name.
    if !is_absolute && place != Place::Closed {
        place = Place::Top;
    }
    place
}

#[cfg(test)]
#[path = "empty_tests.rs"]
mod tests;
