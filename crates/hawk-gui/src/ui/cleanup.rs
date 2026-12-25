//! The cleanup tab.

use windows_reactor::*;

use super::list::ListEvent;
use super::pages::hints;
use super::root::{Root, Ui};
use crate::app::state::AppState;

pub(crate) enum CleanupMessage {
    List(ListEvent),
}

/// The rows of the lists of this tab.
pub(crate) struct CleanupSource;

impl CleanupSource {
    pub(crate) fn new() -> Self {
        Self
    }

    /// Brings the rows up to date after every action; must be cheap when nothing changed.
    pub(crate) fn refresh(&mut self, _state: &AppState) {}
}

pub(crate) fn page(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    hints(state, ui, context)
}

impl Root {
    pub(super) fn cleanup_event(
        &mut self,
        message: CleanupMessage,
        _context: &ComponentContext<Self>,
    ) {
        match message {
            CleanupMessage::List(_) => {}
        }
    }
}
