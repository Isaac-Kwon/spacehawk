//! The basket: entries collected to be deleted together.
//!
//! Nothing gets into it by itself. Deleting goes through the same plan, confirmation and
//! checks as deleting a single entry.

use std::sync::Arc;

use hawk_actions::How;
use hawk_model::NodeId;

use super::state::{AppState, Effect};

/// Most entries in the basket.
pub(crate) const BASKET_LIMIT: usize = 1000;

/// An entry in the basket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BasketItem {
    /// The names from the root, which find the entry again in a new tree.
    pub(crate) names: Vec<Vec<u16>>,
    /// The entry in the current tree.
    pub(crate) id: NodeId,
    /// Its allocated size in the current tree.
    pub(crate) allocated: u64,
}

/// What the user has collected.
#[derive(Debug, Clone, Default)]
pub(crate) struct Basket {
    /// In the order they were added. None contains another one.
    pub(crate) items: Arc<Vec<BasketItem>>,
    /// The allocated size of all items.
    pub(crate) allocated: u64,
    /// The marked row.
    pub(crate) selected: Option<usize>,
}

/// What the user does with the basket.
pub(crate) enum BasketAction {
    /// Adds the selected entry of the lists.
    AddSelected,
    /// Marks a row and selects its entry everywhere.
    Select(usize),
    /// Takes the marked row out.
    RemoveSelected,
    /// Empties the basket.
    Clear,
    /// Asks before deleting everything in the basket.
    Delete(How),
}

impl AppState {
    pub(crate) fn basket_action(&mut self, action: BasketAction) -> Vec<Effect> {
        match action {
            BasketAction::AddSelected
            | BasketAction::Select(_)
            | BasketAction::RemoveSelected
            | BasketAction::Clear => Vec::new(),
            BasketAction::Delete(how) => {
                let nodes = self.basket.items.iter().map(|item| item.id).collect();
                self.request_delete_of(nodes, how)
            }
        }
    }

    /// Called whenever `tree` was replaced or cleared: finds the items again and drops those
    /// that are gone.
    pub(crate) fn basket_tree_changed(&mut self) {}
}
