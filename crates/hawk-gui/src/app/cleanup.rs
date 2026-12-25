//! What may be worth cleaning up: hints, old files and build output.

use std::sync::Arc;

use hawk_model::Tree;
use hawk_model::age::OldEntries;
use hawk_model::artifacts::Project;

use super::state::{Action, AppState, Effect, Latest};

/// Most entries in the list of old files.
pub(crate) const OLD_LIMIT: usize = 1000;

/// The list shown in the cleanup tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CleanupView {
    #[default]
    Hints,
    Old,
    Builds,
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
}

/// The lists next to the hints, which [`AppState::hints`] holds.
#[derive(Debug, Clone, Default)]
pub(crate) struct Cleanup {
    pub(crate) view: CleanupView,
    pub(crate) age: OldAge,
    pub(crate) old: Arc<OldEntries>,
    /// Projects with build output, largest first.
    pub(crate) projects: Arc<Vec<Project>>,
    pub(crate) requests: Latest,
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
}

impl AppState {
    pub(crate) fn cleanup_action(&mut self, action: CleanupAction) -> Vec<Effect> {
        match action {
            CleanupAction::Show(view) => self.cleanup.view = view,
            CleanupAction::SetAge(age) => self.cleanup.age = age,
            CleanupAction::OldFound { .. } | CleanupAction::ProjectsFound { .. } => {}
        }
        Vec::new()
    }

    /// Called when `tree` was cleared or replaced by a finished one (not by a partial one).
    pub(crate) fn cleanup_tree_changed(&mut self) -> Vec<Effect> {
        Vec::new()
    }
}

/// Carries out an effect on a worker thread.
pub(crate) fn perform(effect: CleanupEffect, send: &dyn Fn(Action)) {
    let _ = (effect, send);
}
