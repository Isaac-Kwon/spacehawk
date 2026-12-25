//! The changes tab.

use windows_reactor::*;

use super::list::ListEvent;
use super::root::{Root, Ui};
use crate::app::state::AppState;

pub(crate) enum ChangesMessage {
    List(ListEvent),
}

/// The rows of the lists of this tab.
pub(crate) struct ChangesSource;

impl ChangesSource {
    pub(crate) fn new() -> Self {
        Self
    }

    /// Brings the rows up to date after every action; must be cheap when nothing changed.
    pub(crate) fn refresh(&mut self, _state: &AppState) {}
}

pub(crate) fn page(_state: &AppState, _ui: &Ui, _context: &ViewContext<Root>) -> View {
    Border::new().into()
}

impl Root {
    pub(super) fn changes_event(
        &mut self,
        message: ChangesMessage,
        _context: &ComponentContext<Self>,
    ) {
        match message {
            ChangesMessage::List(_) => {}
        }
    }
}
