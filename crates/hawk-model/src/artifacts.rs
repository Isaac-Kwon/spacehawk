//! Finding build output that can be made again, grouped by project.

use crate::{NodeId, Tree};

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

/// Finds the projects with build output, largest output first.
pub fn find_projects(_tree: &Tree) -> Vec<Project> {
    Vec::new()
}
