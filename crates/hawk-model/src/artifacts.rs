//! Finding build output that can be made again, grouped by project.
//!
//! This only finds and explains; nothing here deletes anything. A folder is recognized by
//! its name together with evidence in it or next to it, and never if it looks like a project
//! itself. Names are compared ignoring ASCII case, which is enough because every name looked
//! for is ASCII.

use std::cmp::Reverse;
use std::fmt;

use crate::{NodeFlags, NodeId, NodeKind, Tree};

/// What made a build artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ArtifactKind {
    RustTarget,
    NodeModules,
    /// `bin` and `obj` of a .NET project.
    DotnetBuild,
    CMakeBuild,
    GradleBuild,
    PythonVenv,
    /// `__pycache__`
    PythonCache,
}

impl ArtifactKind {
    /// How to remove the data and how to make it again, in English.
    pub fn advice(self) -> &'static str {
        match self {
            Self::RustTarget => {
                "\"cargo clean\" in the project removes it, and the next build makes it again. \
                 Copy any program you want to keep first."
            }
            Self::NodeModules => {
                "Delete the folder. \"npm install\" (or the project's own package manager) \
                 installs the packages again, which needs a network connection."
            }
            Self::DotnetBuild => {
                "\"dotnet clean\" removes most of it; the bin and obj folders can also be \
                 deleted. \"dotnet build\" makes them again. Copy any program you want to keep \
                 first."
            }
            Self::CMakeBuild => {
                "Delete the build folder, then configure and build again with CMake. Options \
                 set only in this folder are lost, so note them first."
            }
            Self::GradleBuild => {
                "\"gradlew clean\" in the project removes the build folder, and the next build \
                 makes it again. The .gradle folder of the project can be deleted while Gradle \
                 is not running."
            }
            Self::PythonVenv => {
                "Delete the folder, make it again with \"python -m venv\" and install the \
                 packages from the project's requirements. Without a list of them, save one \
                 with \"pip freeze\" first."
            }
            Self::PythonCache => "Delete the folder. Python makes it again when the program runs.",
        }
    }
}

impl fmt::Display for ArtifactKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::RustTarget => "Rust target",
            Self::NodeModules => "node_modules",
            Self::DotnetBuild => ".NET build",
            Self::CMakeBuild => "CMake build",
            Self::GradleBuild => "Gradle build",
            Self::PythonVenv => "Python environment",
            Self::PythonCache => "Python cache",
        })
    }
}

/// A folder of build output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Artifact {
    pub id: NodeId,
    pub kind: ArtifactKind,
}

/// A project with build output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// The folder of the project.
    pub root: NodeId,
    /// Largest first. None contains another one.
    pub artifacts: Vec<Artifact>,
    /// Allocated size of the artifacts together.
    pub allocated: u64,
    /// The latest modification time of a file of the project outside of its artifacts
    /// (FILETIME ticks); 0 if unknown.
    pub source_modified: u64,
}

// What a folder directly holds, as bits.
const GIT: u32 = 1;
const CARGO: u32 = 1 << 1;
const PACKAGE_JSON: u32 = 1 << 2;
const DOTNET_PROJECT: u32 = 1 << 3;
const DOTNET_SOLUTION: u32 = 1 << 4;
const CMAKE_LISTS: u32 = 1 << 5;
const GRADLE_SCRIPT: u32 = 1 << 6;
const GRADLE_SETTINGS: u32 = 1 << 7;
const PYTHON_PROJECT: u32 = 1 << 8;
/// Everything that marks the folder of a project.
const MARKERS: u32 = (1 << 9) - 1;
const RUST_TAG: u32 = 1 << 9;
const RUST_PROFILE: u32 = 1 << 10;
const NUGET_ASSETS: u32 = 1 << 11;
const CMAKE_CACHE: u32 = 1 << 12;
const CMAKE_FILES: u32 = 1 << 13;
const VENV_CONFIG: u32 = 1 << 14;
const PYTHON_BYTECODE: u32 = 1 << 15;
// What a folder directly inside the folder holds.
const INNER_SOURCE: u32 = 1 << 16;
const INNER_PROJECT: u32 = 1 << 17;
// Where an entry is.
/// Among installed programs. What looks like build output there belongs to them.
const INSTALLED: u32 = 1 << 18;
/// In an artifact, the Recycle Bin or `.git`, or a link: not looked at.
const CLOSED: u32 = 1 << 19;
/// The folder directly holds something that `python -m venv` and its like do not make.
const NOT_VENV: u32 = 1 << 20;

/// What tools put directly into a virtual environment.
const VENV_NAMES: [&str; 11] = [
    "pyvenv.cfg",
    "Lib",
    "lib64",
    "Scripts",
    "bin",
    "Include",
    "share",
    "etc",
    ".gitignore",
    "CACHEDIR.TAG",
    ".lock",
];

const FILES: [(&str, u32); 16] = [
    ("Cargo.toml", CARGO),
    ("package.json", PACKAGE_JSON),
    ("CMakeLists.txt", CMAKE_LISTS),
    ("build.gradle", GRADLE_SCRIPT),
    ("build.gradle.kts", GRADLE_SCRIPT),
    ("settings.gradle", GRADLE_SETTINGS),
    ("settings.gradle.kts", GRADLE_SETTINGS),
    ("pyproject.toml", PYTHON_PROJECT),
    ("setup.py", PYTHON_PROJECT),
    ("requirements.txt", PYTHON_PROJECT),
    // A linked worktree or a submodule has a file instead of a folder.
    (".git", GIT),
    // The rule for Cargo is the one of the cleanup hints.
    ("CACHEDIR.TAG", RUST_TAG),
    (".rustc_info.json", RUST_TAG),
    ("project.assets.json", NUGET_ASSETS),
    ("CMakeCache.txt", CMAKE_CACHE),
    ("pyvenv.cfg", VENV_CONFIG),
];

const EXTENSIONS: [(&str, u32); 5] = [
    (".csproj", DOTNET_PROJECT),
    (".fsproj", DOTNET_PROJECT),
    (".vbproj", DOTNET_PROJECT),
    (".sln", DOTNET_SOLUTION),
    (".pyc", PYTHON_BYTECODE),
];

const FOLDERS: [(&str, u32); 4] = [
    (".git", GIT),
    ("debug", RUST_PROFILE),
    ("release", RUST_PROFILE),
    ("CMakeFiles", CMAKE_FILES),
];

pub(crate) const INSTALL_PLACES: [&str; 6] = [
    "Program Files",
    "Program Files (x86)",
    "ProgramData",
    "AppData",
    // Extensions of the editor.
    ".vscode",
    ".vscode-server",
];

/// What is known about a node.
#[derive(Clone, Copy, Default)]
struct Facts {
    bits: u32,
    /// The project a folder belongs to.
    project: Option<NodeId>,
    /// The latest modification time of the files below that are not [`CLOSED`].
    modified: u64,
}

/// Finds the projects with build output, largest output first.
///
/// The folder of a project is the topmost one with `.git` above the artifact, else the
/// nearest one with a project file, else the folder that holds the artifact. Links are not
/// followed, and nothing is looked for in an artifact, the Recycle Bin or `.git`. The folder
/// that was scanned is never an artifact itself. Takes a few passes over the tree.
pub fn find_projects(tree: &Tree) -> Vec<Project> {
    // Indices are `u32`, so the length always fits.
    let ids = || (0..u32::try_from(tree.len()).unwrap_or(u32::MAX)).map(NodeId);
    let mut facts = vec![Facts::default(); tree.len()];

    for id in ids() {
        let held = evidence(tree, id);
        let Some(parent) = tree.parent(id).filter(|_| held != 0) else {
            continue;
        };
        add_bits(&mut facts, parent, held);
        if let Some(outer) = tree.parent(parent).filter(|_| held & MARKERS != 0) {
            let source = held & (CMAKE_LISTS | GIT) != 0;
            let inner = INNER_PROJECT | if source { INNER_SOURCE } else { 0 };
            add_bits(&mut facts, outer, inner);
        }
    }

    // Parents have smaller indices than their children, so going down is one pass in index
    // order, and going up is one in reverse order.
    let mut found: Vec<(NodeId, Artifact)> = Vec::new();
    for id in ids() {
        if tree.is_joined() && id == tree.root() {
            continue;
        }
        // The folder that holds the entry, unless the scan started here.
        let holder = tree
            .parent(id)
            .filter(|&parent| !(tree.is_joined() && parent == tree.root()));
        let outer = holder.map_or_else(Facts::default, |holder| get(&facts, holder));
        let mut own = get(&facts, id);
        own.bits |= outer.bits & (INSTALLED | CLOSED) | place(tree, id, holder.is_none());
        if tree.kind(id) == NodeKind::Dir && own.bits & CLOSED == 0 {
            let project = outer.project.map_or(0, |id| get(&facts, id).bits);
            let name = last_part(tree.name_bytes(id));
            if let Some(kind) = artifact_kind(name, own.bits, outer.bits, project) {
                own.bits |= CLOSED;
                if let Some(holder) = holder {
                    let root = outer.project.unwrap_or(holder);
                    found.push((root, Artifact { id, kind }));
                }
            }
            let in_repository = outer
                .project
                .is_some_and(|project| get(&facts, project).bits & GIT != 0);
            own.project = if own.bits & MARKERS != 0 && !in_repository {
                Some(id)
            } else {
                outer.project
            };
        }
        if let Some(entry) = facts.get_mut(id.0 as usize) {
            *entry = own;
        }
    }

    for id in ids().rev() {
        let Facts { bits, modified, .. } = get(&facts, id);
        let modified = match tree.kind(id) {
            NodeKind::File if bits & CLOSED == 0 => tree.modified(id),
            NodeKind::File => 0,
            NodeKind::Dir => modified,
        };
        if let Some(parent) = tree.parent(id)
            && let Some(entry) = facts.get_mut(parent.0 as usize)
        {
            entry.modified = entry.modified.max(modified);
        }
    }

    found.sort_by_key(|&(root, artifact)| {
        let size = tree.total_allocated(artifact.id);
        (root, Reverse(size), artifact.id)
    });
    let mut projects: Vec<Project> = found
        .chunk_by(|a, b| a.0 == b.0)
        .filter_map(|group| {
            let root = group.first()?.0;
            let artifacts: Vec<Artifact> = group.iter().map(|&(_, artifact)| artifact).collect();
            let allocated = artifacts.iter().fold(0_u64, |sum, artifact| {
                sum.saturating_add(tree.total_allocated(artifact.id))
            });
            Some(Project {
                root,
                artifacts,
                allocated,
                source_modified: get(&facts, root).modified,
            })
        })
        .collect();
    projects.sort_by_key(|project| (Reverse(project.allocated), project.root));
    projects
}

fn get(facts: &[Facts], id: NodeId) -> Facts {
    facts.get(id.0 as usize).copied().unwrap_or_default()
}

fn add_bits(facts: &mut [Facts], id: NodeId, bits: u32) {
    if let Some(entry) = facts.get_mut(id.0 as usize) {
        entry.bits |= bits;
    }
}

/// What the entry says about the folder that holds it.
fn evidence(tree: &Tree, id: NodeId) -> u32 {
    let name = tree.name_bytes(id);
    let foreign = if VENV_NAMES.iter().any(|known| is_named(name, known)) {
        0
    } else {
        NOT_VENV
    };
    foreign | marks(tree, id, name)
}

/// The meaning of a known name.
fn marks(tree: &Tree, id: NodeId, name: &[u8]) -> u32 {
    let named = |names: &[(&str, u32)]| {
        names
            .iter()
            .find(|(known, _)| is_named(name, known))
            .map(|&(_, bit)| bit)
    };
    if tree.kind(id) == NodeKind::Dir {
        if tree.flags(id).contains(NodeFlags::LINK) {
            return 0;
        }
        return named(&FOLDERS).unwrap_or(0);
    }
    named(&FILES)
        .or_else(|| {
            let has_extension = |extension: &str| {
                name.len()
                    .checked_sub(extension.len())
                    .and_then(|start| name.get(start..))
                    .is_some_and(|end| is_named(end, extension))
            };
            EXTENSIONS
                .iter()
                .find(|(extension, _)| has_extension(extension))
                .map(|&(_, bit)| bit)
        })
        .unwrap_or(0)
}

/// Whether an entry begins a place with rules of its own: [`INSTALLED`], [`CLOSED`] or 0.
fn place(tree: &Tree, id: NodeId, is_scan_root: bool) -> u32 {
    let of_name = |name: &[u8]| {
        if is_named(name, "$Recycle.Bin") || is_named(name, ".git") {
            CLOSED
        } else if INSTALL_PLACES.iter().any(|known| is_named(name, known)) {
            INSTALLED
        } else {
            0
        }
    };
    let name = tree.name_bytes(id);
    if is_scan_root {
        // Its name is a whole path, and the places above it count too.
        parts(name).fold(0, |bits, part| bits | of_name(part))
    } else if tree.flags(id).contains(NodeFlags::LINK) {
        CLOSED
    } else {
        of_name(name)
    }
}

/// The kind of a folder, from what it holds (`own`), what is next to it (`beside`) and what
/// the folder of its project holds (`project`).
///
/// In doubt a folder is no artifact: a missed one costs space, a wrong one somebody's work.
fn artifact_kind(name: &[u8], own: u32, beside: u32, project: u32) -> Option<ArtifactKind> {
    if own & INSTALLED != 0 {
        return None;
    }
    let named = |wanted| is_named(name, wanted);
    let kind = if named("target")
        && (own & RUST_TAG != 0 || (own & RUST_PROFILE != 0 && beside & CARGO != 0))
    {
        ArtifactKind::RustTarget
    } else if named("node_modules") {
        ArtifactKind::NodeModules
    } else if (named("bin") || named("obj"))
        && beside & DOTNET_PROJECT != 0
        // People keep their own files in `bin` too.
        && own & RUST_PROFILE != 0
        || named("obj") && own & NUGET_ASSETS != 0
    {
        ArtifactKind::DotnetBuild
    } else if own & CMAKE_CACHE != 0
        && own & CMAKE_FILES != 0
        && own & INNER_SOURCE == 0
        // CMake builds wherever it is started, also among documents.
        && (beside | project) & CMAKE_LISTS != 0
    {
        ArtifactKind::CMakeBuild
    } else if named("build") && beside & GRADLE_SCRIPT != 0
        || named(".gradle") && beside & (GRADLE_SCRIPT | GRADLE_SETTINGS) != 0
    {
        ArtifactKind::GradleBuild
    } else if own & VENV_CONFIG != 0 && own & (INNER_PROJECT | NOT_VENV) == 0 {
        ArtifactKind::PythonVenv
    } else if named("__pycache__") && own & PYTHON_BYTECODE != 0 {
        ArtifactKind::PythonCache
    } else {
        return None;
    };
    // A folder with the files of a project is the project, even if it was also built in.
    let generated = match kind {
        // CMake writes solutions and projects for Visual Studio.
        ArtifactKind::CMakeBuild => DOTNET_PROJECT | DOTNET_SOLUTION,
        ArtifactKind::NodeModules => PACKAGE_JSON,
        _ => 0,
    };
    (own & MARKERS & !generated == 0).then_some(kind)
}

pub(crate) fn is_named(name: &[u8], wanted: &str) -> bool {
    name.eq_ignore_ascii_case(wanted.as_bytes())
}

/// The parts of a path. An ordinary name is its own only part.
pub(crate) fn parts(name: &[u8]) -> impl DoubleEndedIterator<Item = &[u8]> {
    name.split(|&byte| byte == b'\\' || byte == b'/')
        .filter(|part| !part.is_empty())
}

fn last_part(name: &[u8]) -> &[u8] {
    parts(name).next_back().unwrap_or_default()
}

#[cfg(test)]
#[path = "artifacts_tests.rs"]
mod tests;
