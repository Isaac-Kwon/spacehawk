//! The basket tab.

use windows_reactor::*;

use super::list::ListEvent;
use super::root::{Root, Ui};
use crate::app::state::AppState;

pub(crate) enum BasketMessage {
    List(ListEvent),
}

/// The rows of the lists of this tab.
pub(crate) struct BasketSource;

impl BasketSource {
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
    pub(super) fn basket_event(
        &mut self,
        message: BasketMessage,
        _context: &ComponentContext<Self>,
    ) {
        match message {
            BasketMessage::List(_) => {}
        }
    }
}
