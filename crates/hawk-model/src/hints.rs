//! Cleanup hints: well-known kinds of data that often take a lot of space.
//!
//! This only finds and explains; nothing here or built on it deletes anything by itself.
//! A place is recognized by its name together with its surroundings, so that an unrelated
//! folder that merely has a common name is left out. Names are compared ignoring ASCII case,
//! which is enough because every name looked for is ASCII.

use std::cmp::Reverse;
use std::fmt;

use crate::{NodeFlags, NodeId, NodeKind, Tree};

/// Smallest allocated size of a virtual disk that is reported for its size alone.
const LARGE_DISK: u64 = 1 << 30;

/// Why the entries of a [`HintGroup`] are worth a look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HintKind {
    VirtualDisk,
    NodeModules,
    RustTarget,
    PackageCache,
    RecycleBin,
    InstallerLeftover,
    OldWindows,
    MemoryDump,
    BrowserCache,
    ShaderCache,
    PhoneBackup,
    Hibernation,
}

impl HintKind {
    pub const ALL: [Self; 12] = [
        Self::VirtualDisk,
        Self::NodeModules,
        Self::RustTarget,
        Self::PackageCache,
        Self::RecycleBin,
        Self::InstallerLeftover,
        Self::OldWindows,
        Self::MemoryDump,
        Self::BrowserCache,
        Self::ShaderCache,
        Self::PhoneBackup,
        Self::Hibernation,
    ];

    /// What the data is and how to free the space safely, in English.
    pub fn explanation(self) -> &'static str {
        match self {
            Self::VirtualDisk => {
                "Virtual disks of WSL, Docker or virtual machines. Do not delete the file: \
                 everything inside it would be lost. Delete what you no longer need inside the \
                 system that uses the disk (for Docker, prune images and volumes), shut that \
                 system down, and then compact the disk. The file does not shrink by itself."
            }
            Self::NodeModules => {
                "Packages installed for JavaScript projects. They can be installed again from \
                 the project's package.json, which needs a network connection. Consider the \
                 folders of projects you no longer work on, but leave those inside installed \
                 programs alone: the programs need them. Files shared with other folders by \
                 hard links free no space until the last link is gone."
            }
            Self::RustTarget => {
                "Build output of Rust projects. \"cargo clean\" in the project removes it, and \
                 the next build creates it again. Copy any program you want to keep first."
            }
            Self::PackageCache => {
                "Downloads kept by package managers. They are downloaded again when needed. \
                 Prefer the package manager's own cleanup command, because other folders may \
                 share these files, and check first for packages that you installed or \
                 published only on this computer."
            }
            Self::RecycleBin => {
                "Files that were already deleted. Emptying the Recycle Bin in Windows frees the \
                 space, and the files can then no longer be restored."
            }
            Self::InstallerLeftover => {
                "Temporary files, downloaded installers and files kept by Windows and by setup \
                 programs. Use Storage settings or Disk Cleanup for the Windows folders. \
                 Removing the installer caches by hand can break repairing, updating or \
                 uninstalling programs. Programs in Downloads may also be ones you start from \
                 there."
            }
            Self::OldWindows => {
                "The previous version of Windows, kept after an upgrade. Do not delete the folder \
                 by hand: remove \"Previous Windows installation(s)\" under temporary files in \
                 Storage settings. You can then no longer go back to the previous version. \
                 Check first that no personal files were left in it. Windows usually removes it \
                 by itself some time after the upgrade."
            }
            Self::MemoryDump => {
                "Memory saved when Windows or a program crashed. It is only useful for finding \
                 the cause and can be removed when nobody is investigating the crash. Use \
                 Storage settings or Disk Cleanup for the files of Windows. Dumps can contain \
                 private data, so be careful about passing them on."
            }
            Self::BrowserCache => {
                "Copies of web pages and images kept by browsers. Clear \"cached images and \
                 files\" in the settings of the browser, and leave cookies and passwords \
                 unselected. The browser fills the cache again, so the space is only free for a \
                 while."
            }
            Self::ShaderCache => {
                "Shaders prepared by graphics drivers, Windows and Steam. They are built or \
                 downloaded again when needed; until then games may start slowly or stutter. \
                 Close games before removing them. \"DirectX Shader Cache\" in Storage settings \
                 and the settings of the graphics driver and of Steam can do it."
            }
            Self::PhoneBackup => {
                "Backups of an iPhone or iPad made on this computer. This may be the only backup \
                 of the device: check that you have a newer one or no longer need it. Delete \
                 single backups in iTunes or the Apple Devices app, not by hand."
            }
            Self::Hibernation => {
                "Holds the contents of memory during hibernation and fast startup. Never delete \
                 the file by hand. If you do not use hibernation, run \"powercfg /h off\" in a \
                 terminal opened as administrator, and Windows removes the file. This also turns \
                 off fast startup. \"powercfg /h on\" turns both back on."
            }
        }
    }

    /// The marker of a claimed folder; 0 is left for "not claimed".
    fn mark(self) -> u8 {
        self as u8 + 1
    }
}

impl fmt::Display for HintKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::VirtualDisk => "Virtual disks (WSL, Docker, virtual machines)",
            Self::NodeModules => "node_modules folders",
            Self::RustTarget => "Rust build output",
            Self::PackageCache => "Package manager caches",
            Self::RecycleBin => "Recycle Bin",
            Self::InstallerLeftover => "Installer leftovers and temporary files",
            Self::OldWindows => "Previous Windows installation",
            Self::MemoryDump => "Crash dumps",
            Self::BrowserCache => "Browser caches",
            Self::ShaderCache => "Shader caches",
            Self::PhoneBackup => "iPhone and iPad backups",
            Self::Hibernation => "Hibernation file",
        })
    }
}

/// All entries of one kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintGroup {
    pub kind: HintKind,
    /// Files and folders, largest first. None of them contains another one, except that a
    /// folder may contain an entry of the group [`HintKind::VirtualDisk`].
    pub nodes: Vec<NodeId>,
    /// The allocated size of the entries. Virtual disks inside folders of this group are
    /// not included, because they are counted in their own group.
    pub allocated: u64,
}

/// Folders recognized by the end of their path. `*` stands for any one name and `?:` for a
/// drive.
const PLACES: [(HintKind, &[&str]); 59] = {
    use HintKind::{
        BrowserCache, InstallerLeftover, MemoryDump, NodeModules, OldWindows, PackageCache,
        PhoneBackup, RecycleBin, ShaderCache,
    };
    [
        (NodeModules, &["node_modules"]),
        (RecycleBin, &["$recycle.bin"]),
        // npm, Yarn, pnpm, Bun
        (PackageCache, &["appdata", "local", "npm-cache"]),
        (PackageCache, &["appdata", "roaming", "npm-cache"]),
        (PackageCache, &["appdata", "local", "yarn", "cache"]),
        (PackageCache, &["yarn", "berry", "cache"]),
        (PackageCache, &["appdata", "local", "pnpm", "store"]),
        (PackageCache, &["appdata", "local", "pnpm-cache"]),
        (PackageCache, &[".pnpm-store"]),
        (PackageCache, &[".bun", "install", "cache"]),
        // pip, uv
        (PackageCache, &["appdata", "local", "pip", "cache"]),
        (PackageCache, &["appdata", "local", "uv", "cache"]),
        // Cargo
        (PackageCache, &[".cargo", "registry"]),
        (PackageCache, &[".cargo", "git"]),
        // NuGet, vcpkg
        (PackageCache, &[".nuget", "packages"]),
        (PackageCache, &["appdata", "local", "nuget", "v3-cache"]),
        (PackageCache, &["appdata", "local", "vcpkg", "archives"]),
        // Gradle, Maven
        (PackageCache, &[".gradle", "caches"]),
        (PackageCache, &[".gradle", "wrapper", "dists"]),
        (PackageCache, &[".m2", "repository"]),
        // Go
        (PackageCache, &["go", "pkg", "mod"]),
        (PackageCache, &["appdata", "local", "go-build"]),
        // conda
        (PackageCache, &[".conda", "pkgs"]),
        (PackageCache, &["anaconda3", "pkgs"]),
        (PackageCache, &["miniconda3", "pkgs"]),
        (PackageCache, &["miniforge3", "pkgs"]),
        (PackageCache, &["mambaforge", "pkgs"]),
        (PackageCache, &["micromamba", "pkgs"]),
        // Windows and setup programs
        (InstallerLeftover, &["windows", "installer", "$patchcache$"]),
        (
            InstallerLeftover,
            &["windows", "softwaredistribution", "download"],
        ),
        (InstallerLeftover, &["programdata", "package cache"]),
        (InstallerLeftover, &["appdata", "local", "package cache"]),
        (InstallerLeftover, &["windows", "temp"]),
        (InstallerLeftover, &["appdata", "local", "temp"]),
        // Windows itself
        (OldWindows, &["?:", "windows.old"]),
        (MemoryDump, &["?:", "windows", "minidump"]),
        (MemoryDump, &["?:", "windows", "livekernelreports"]),
        (MemoryDump, &["appdata", "local", "crashdumps"]),
        // Browsers: only folders that hold nothing but cached data, in every profile
        (
            BrowserCache,
            &[
                "appdata",
                "local",
                "google",
                "chrome",
                "user data",
                "*",
                "cache",
            ],
        ),
        (
            BrowserCache,
            &[
                "appdata",
                "local",
                "google",
                "chrome",
                "user data",
                "*",
                "code cache",
            ],
        ),
        (
            BrowserCache,
            &[
                "appdata",
                "local",
                "google",
                "chrome",
                "user data",
                "*",
                "gpucache",
            ],
        ),
        (
            BrowserCache,
            &[
                "appdata",
                "local",
                "microsoft",
                "edge",
                "user data",
                "*",
                "cache",
            ],
        ),
        (
            BrowserCache,
            &[
                "appdata",
                "local",
                "microsoft",
                "edge",
                "user data",
                "*",
                "code cache",
            ],
        ),
        (
            BrowserCache,
            &[
                "appdata",
                "local",
                "microsoft",
                "edge",
                "user data",
                "*",
                "gpucache",
            ],
        ),
        (
            BrowserCache,
            &[
                "appdata",
                "local",
                "bravesoftware",
                "brave-browser",
                "user data",
                "*",
                "cache",
            ],
        ),
        (
            BrowserCache,
            &[
                "appdata",
                "local",
                "bravesoftware",
                "brave-browser",
                "user data",
                "*",
                "code cache",
            ],
        ),
        (
            BrowserCache,
            &[
                "appdata",
                "local",
                "bravesoftware",
                "brave-browser",
                "user data",
                "*",
                "gpucache",
            ],
        ),
        (
            BrowserCache,
            &[
                "appdata", "local", "mozilla", "firefox", "profiles", "*", "cache2",
            ],
        ),
        // Graphics drivers, Direct3D, Steam
        (ShaderCache, &["appdata", "local", "nvidia", "dxcache"]),
        (ShaderCache, &["appdata", "local", "nvidia", "glcache"]),
        (
            ShaderCache,
            &[
                "appdata",
                "locallow",
                "nvidia",
                "perdriverversion",
                "dxcache",
            ],
        ),
        (ShaderCache, &["appdata", "local", "amd", "dxcache"]),
        (ShaderCache, &["appdata", "local", "amd", "dxccache"]),
        (ShaderCache, &["appdata", "local", "amd", "glcache"]),
        (ShaderCache, &["appdata", "local", "amd", "vkcache"]),
        (ShaderCache, &["appdata", "local", "d3dscache"]),
        (ShaderCache, &["steamapps", "shadercache"]),
        // iTunes from Apple's site, and the programs from the Microsoft Store
        (
            PhoneBackup,
            &[
                "appdata",
                "roaming",
                "apple computer",
                "mobilesync",
                "backup",
            ],
        ),
        (
            PhoneBackup,
            &["users", "*", "apple", "mobilesync", "backup"],
        ),
    ]
};

/// Folders in which every virtual disk belongs to WSL, Docker or Hyper-V.
const DISK_PLACES: [&[&str]; 4] = [
    &["appdata", "local", "packages", "*", "localstate"],
    &["appdata", "local", "wsl", "*"],
    &["hyper-v", "virtual hard disks"],
    &["docker", "wsl", "*"],
];

/// Names that WSL and Docker give to their disks.
const DISK_NAMES: [&str; 3] = ["ext4.vhdx", "docker_data.vhdx", "swap.vhdx"];

/// Finds the groups that occur in the tree, largest first.
///
/// Every byte is counted at most once: inside a recognized folder nothing else is looked
/// for. The one exception are virtual disks, which are reported wherever they are (except in
/// the Recycle Bin), so that the advice for the surrounding folder is not applied to them.
pub fn find_hints(tree: &Tree) -> Vec<HintGroup> {
    let mut groups = HintKind::ALL.map(|kind| HintGroup {
        kind,
        nodes: Vec::new(),
        allocated: 0,
    });
    // Which group a node or one of its ancestors belongs to. Parents have smaller indices
    // than their children, so one pass in index order is enough.
    let mut claimed: Vec<u8> = Vec::with_capacity(tree.len());

    for id in (0..).take(tree.len()).map(NodeId) {
        let outer = tree
            .parent(id)
            .and_then(|parent| claimed.get(parent.0 as usize))
            .copied()
            .unwrap_or(0);
        let kind = if tree.flags(id).contains(NodeFlags::LINK) {
            None
        } else if tree.kind(id) == NodeKind::File {
            file_kind(tree, id)
        } else if outer == 0 {
            folder_kind(tree, id)
        } else {
            None
        };
        let kind = kind.filter(|&kind| {
            outer == 0 || (kind == HintKind::VirtualDisk && outer != HintKind::RecycleBin.mark())
        });
        claimed.push(kind.map_or(outer, HintKind::mark));

        let Some(kind) = kind else { continue };
        let size = tree.total_allocated(id);
        for group in &mut groups {
            if group.kind == kind {
                group.nodes.push(id);
                group.allocated = group.allocated.saturating_add(size);
            } else if group.kind.mark() == outer {
                group.allocated = group.allocated.saturating_sub(size);
            }
        }
    }

    let mut found: Vec<HintGroup> = groups
        .into_iter()
        .filter(|group| !group.nodes.is_empty())
        .collect();
    for group in &mut found {
        group
            .nodes
            .sort_by_key(|&id| (Reverse(tree.total_allocated(id)), id));
    }
    found.sort_by_key(|group| (Reverse(group.allocated), group.kind));
    found
}

fn folder_kind(tree: &Tree, id: NodeId) -> Option<HintKind> {
    // The root's name is a whole path, so only its last part counts.
    let name = parts_from_end(tree.name_bytes(id)).next()?;
    if name.eq_ignore_ascii_case(b"target") {
        return is_rust_target(tree, id).then_some(HintKind::RustTarget);
    }
    PLACES
        .iter()
        .find(|(_, place)| {
            // Comparing the last part first keeps this cheap for all other folders.
            place
                .last()
                .is_some_and(|last| name.eq_ignore_ascii_case(last.as_bytes()))
                && is_at(tree, id, place)
        })
        .map(|&(kind, _)| kind)
}

fn file_kind(tree: &Tree, id: NodeId) -> Option<HintKind> {
    let name = tree.name_bytes(id);
    let has_extension = |extension: &str| {
        name.len()
            .checked_sub(extension.len())
            .and_then(|start| name.get(start..))
            .is_some_and(|end| end.eq_ignore_ascii_case(extension.as_bytes()))
    };
    let is_in = |place: &[&str]| {
        tree.parent(id)
            .is_some_and(|parent| is_at(tree, parent, place))
    };
    if [".vhdx", ".vhd", ".avhdx"].into_iter().any(has_extension) {
        let known_name = DISK_NAMES
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known.as_bytes()));
        let relevant = known_name
            || tree.own_allocated(id) >= LARGE_DISK
            || DISK_PLACES.into_iter().any(is_in);
        return relevant.then_some(HintKind::VirtualDisk);
    }
    if name.eq_ignore_ascii_case(b"hiberfil.sys") {
        return is_in(&["?:"]).then_some(HintKind::Hibernation);
    }
    if name.eq_ignore_ascii_case(b"memory.dmp") {
        return is_in(&["?:", "windows"]).then_some(HintKind::MemoryDump);
    }
    let is_installer = [".msi", ".exe"].into_iter().any(has_extension);
    (is_installer && is_in(&["users", "*", "downloads"])).then_some(HintKind::InstallerLeftover)
}

/// Whether a folder named `target` was made by Cargo. Other build tools use the name too.
fn is_rust_target(tree: &Tree, id: NodeId) -> bool {
    let has = |folder: NodeId, kind: NodeKind, names: &[&str]| {
        children(tree, folder).any(|child| {
            let name = tree.name_bytes(child);
            tree.kind(child) == kind
                && names
                    .iter()
                    .any(|wanted| name.eq_ignore_ascii_case(wanted.as_bytes()))
        })
    };
    has(id, NodeKind::File, &["cachedir.tag", ".rustc_info.json"])
        || (has(id, NodeKind::Dir, &["debug", "release"])
            && tree
                .parent(id)
                .is_some_and(|project| has(project, NodeKind::File, &["cargo.toml"])))
}

fn children(tree: &Tree, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(tree.first_child(id), move |&child| tree.next_sibling(child))
}

/// Whether the path of a node ends with `place`. The parts of the root's own path count,
/// so scanning only a part of a drive gives the same answers.
fn is_at(tree: &Tree, id: NodeId, place: &[&str]) -> bool {
    let mut wanted = place.iter().rev();
    let mut current = Some(id);
    while let Some(node) = current {
        for part in parts_from_end(tree.name_bytes(node)) {
            match wanted.next() {
                None => return true,
                Some(&"*") => {}
                Some(&"?:") if matches!(part, [letter, b':'] if letter.is_ascii_alphabetic()) => {}
                Some(name) if part.eq_ignore_ascii_case(name.as_bytes()) => {}
                Some(_) => return false,
            }
        }
        current = tree.parent(node);
    }
    wanted.next().is_none()
}

/// The parts of a path, last one first. An ordinary name is its own only part.
fn parts_from_end(name: &[u8]) -> impl Iterator<Item = &[u8]> {
    name.rsplit(|&byte| byte == b'\\' || byte == b'/')
        .filter(|part| !part.is_empty())
}

#[cfg(test)]
#[path = "hints_tests.rs"]
mod tests;
