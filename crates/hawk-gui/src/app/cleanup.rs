//! What may be worth cleaning up: hints, old files, build output and empty folders.

use std::sync::Arc;
use std::time::SystemTime;

use hawk_model::Tree;
use hawk_model::age::{OldEntries, TICKS_PER_DAY, old_entries};
use hawk_model::artifacts::{ArtifactKind, Project, find_projects};
use hawk_model::empty::{EmptyFolders, empty_folders};

use super::i18n::Text;
use super::state::{Action, AppState, Effect, Latest};
use super::worker::filetime;

/// Most entries in the list of old files.
pub(crate) const OLD_LIMIT: usize = 1000;
/// Most entries in the list of empty folders.
pub(crate) const EMPTY_LIMIT: usize = 1000;

/// The list shown in the cleanup tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CleanupView {
    #[default]
    Hints,
    Old,
    Builds,
    Empty,
}

/// How long nothing was modified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum OldAge {
    HalfYear,
    #[default]
    Year,
    TwoYears,
}

impl OldAge {
    /// Every choice, in the order of the menu.
    pub(crate) const ALL: [Self; 3] = [Self::HalfYear, Self::Year, Self::TwoYears];

    pub(crate) fn days(self) -> u64 {
        match self {
            Self::HalfYear => 182,
            Self::Year => 365,
            Self::TwoYears => 730,
        }
    }

    /// What was last modified before this time (FILETIME ticks) is old enough.
    fn cutoff(self, now: u64) -> u64 {
        now.saturating_sub(self.days().saturating_mul(TICKS_PER_DAY))
    }
}

/// The name of an age in the menu.
pub(crate) fn age_title(age: OldAge) -> Text {
    match age {
        OldAge::HalfYear => Text::AgeHalfYear,
        OldAge::Year => Text::AgeYear,
        OldAge::TwoYears => Text::AgeTwoYears,
    }
}

/// The name of a kind of build output and how to make it again.
pub(crate) fn artifact_texts(kind: ArtifactKind) -> (Text, Text) {
    match kind {
        ArtifactKind::RustTarget => (Text::BuildRust, Text::BuildRustAdvice),
        ArtifactKind::NodeModules => (Text::BuildNode, Text::BuildNodeAdvice),
        ArtifactKind::DotnetBuild => (Text::BuildDotnet, Text::BuildDotnetAdvice),
        ArtifactKind::CMakeBuild => (Text::BuildCMake, Text::BuildCMakeAdvice),
        ArtifactKind::GradleBuild => (Text::BuildGradle, Text::BuildGradleAdvice),
        ArtifactKind::PythonVenv => (Text::BuildVenv, Text::BuildVenvAdvice),
        ArtifactKind::PythonCache => (Text::BuildPycache, Text::BuildPycacheAdvice),
    }
}

/// The lists next to the hints, which [`AppState::hints`] holds.
#[derive(Debug, Clone, Default)]
pub(crate) struct Cleanup {
    pub(crate) view: CleanupView,
    pub(crate) age: OldAge,
    pub(crate) old: Arc<OldEntries>,
    /// Projects with build output, largest first.
    pub(crate) projects: Arc<Vec<Project>>,
    /// Folders without files. Nothing for a partial tree, in which folders that were not
    /// reached yet look empty.
    pub(crate) empty: Arc<EmptyFolders>,
    pub(crate) requests: Latest,
    /// The old files are being looked for; `old` may still be the list for another age.
    pub(crate) finding_old: bool,
    /// The build output is being looked for.
    pub(crate) finding_projects: bool,
    /// The empty folders are being looked for.
    pub(crate) finding_empty: bool,
    /// Looking for empty folders went wrong, so the list says nothing.
    pub(crate) empty_failed: bool,
    /// The tree the lists are about. A partial tree is not searched.
    searched: Option<u64>,
}

pub(crate) enum CleanupAction {
    Show(CleanupView),
    SetAge(OldAge),
    /// The old files for the chosen age.
    OldFound {
        latest: Latest,
        tree_revision: u64,
        old: Arc<OldEntries>,
    },
    ProjectsFound {
        tree_revision: u64,
        projects: Arc<Vec<Project>>,
    },
    EmptyFound {
        tree_revision: u64,
        empty: Arc<EmptyFolders>,
    },
}

pub(crate) enum CleanupEffect {
    FindOld {
        latest: Latest,
        tree_revision: u64,
        tree: Arc<Tree>,
        age: OldAge,
    },
    FindProjects {
        tree_revision: u64,
        tree: Arc<Tree>,
    },
    ListEmpty {
        tree_revision: u64,
        tree: Arc<Tree>,
    },
}

impl AppState {
    pub(crate) fn cleanup_action(&mut self, action: CleanupAction) -> Vec<Effect> {
        match action {
            CleanupAction::Show(view) => self.cleanup.view = view,
            CleanupAction::SetAge(age) => {
                if self.cleanup.age != age {
                    self.cleanup.age = age;
                    return self.find_old().into_iter().collect();
                }
            }
            CleanupAction::OldFound {
                latest,
                tree_revision,
                old,
            } => {
                if latest.is_current() && tree_revision == self.tree_revision {
                    self.cleanup.old = old;
                    self.cleanup.finding_old = false;
                }
            }
            CleanupAction::ProjectsFound {
                tree_revision,
                projects,
            } => {
                if tree_revision == self.tree_revision {
                    self.cleanup.projects = projects;
                    self.cleanup.finding_projects = false;
                }
            }
            CleanupAction::EmptyFound {
                tree_revision,
                empty,
            } => {
                if tree_revision == self.tree_revision {
                    self.cleanup.empty = empty;
                    self.cleanup.finding_empty = false;
                    self.cleanup.empty_failed = false;
                }
            }
        }
        Vec::new()
    }

    /// Called when `tree` was cleared or replaced by the last one of a scan (not by one that
    /// arrives while it runs). After a cancelled scan the tree is still partial.
    pub(crate) fn cleanup_tree_changed(&mut self) -> Vec<Effect> {
        let tree_revision = self.tree_revision;
        let tree = self.tree.clone();
        let whole = tree.clone().filter(|_| !self.is_partial());
        let cleanup = &mut self.cleanup;
        cleanup.old = Arc::default();
        cleanup.projects = Arc::default();
        cleanup.empty = Arc::default();
        cleanup.finding_old = false;
        cleanup.finding_projects = tree.is_some();
        cleanup.finding_empty = whole.is_some();
        cleanup.empty_failed = false;
        cleanup.searched = tree.is_some().then_some(tree_revision);
        // Searches of the old tree need not start any more.
        cleanup.requests.next();

        let projects = tree.map(|tree| {
            Effect::Cleanup(CleanupEffect::FindProjects {
                tree_revision,
                tree,
            })
        });
        let empty = whole.map(|tree| {
            Effect::Cleanup(CleanupEffect::ListEmpty {
                tree_revision,
                tree,
            })
        });
        self.find_old()
            .into_iter()
            .chain(projects)
            .chain(empty)
            .collect()
    }

    /// Looks for old files, if the tree is a finished one.
    fn find_old(&mut self) -> Option<Effect> {
        let tree = self.tree.clone()?;
        if self.cleanup.searched != Some(self.tree_revision) {
            return None;
        }
        self.cleanup.finding_old = true;
        Some(Effect::Cleanup(CleanupEffect::FindOld {
            latest: self.cleanup.requests.next(),
            tree_revision: self.tree_revision,
            tree,
            age: self.cleanup.age,
        }))
    }
}

/// Carries out an effect on a worker thread.
pub(crate) fn perform(effect: CleanupEffect, send: &dyn Fn(Action)) {
    let found = match effect {
        CleanupEffect::FindOld {
            latest,
            tree_revision,
            tree,
            age,
        } => {
            if !latest.is_current() {
                return;
            }
            let cutoff = age.cutoff(filetime(SystemTime::now()));
            CleanupAction::OldFound {
                latest,
                tree_revision,
                old: Arc::new(old_entries(&tree, cutoff, OLD_LIMIT)),
            }
        }
        CleanupEffect::FindProjects {
            tree_revision,
            tree,
        } => CleanupAction::ProjectsFound {
            tree_revision,
            projects: Arc::new(find_projects(&tree)),
        },
        CleanupEffect::ListEmpty {
            tree_revision,
            tree,
        } => CleanupAction::EmptyFound {
            tree_revision,
            empty: Arc::new(empty_folders(&tree, EMPTY_LIMIT)),
        },
    };
    send(Action::Cleanup(found));
}

#[cfg(test)]
#[path = "cleanup_tests.rs"]
mod tests;
