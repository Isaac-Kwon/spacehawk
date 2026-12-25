//! The basket: entries collected to be deleted together.
//!
//! Nothing gets into it by itself. Deleting goes through the same plan, confirmation and
//! checks as deleting a single entry.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use hawk_actions::How;
use hawk_model::{NodeId, NodeKind, Tree};

use super::i18n::{self, Text};
use super::rows::is_ancestor;
use super::state::{Action, AppState, Effect, Failure, Notice, Origin};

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
    /// Kind and creation time (0 if unknown): another entry that took the name is not the
    /// one the user chose.
    kind: NodeKind,
    created: u64,
}

impl BasketItem {
    fn new(tree: &Tree, id: NodeId, names: Vec<Vec<u16>>) -> Self {
        Self {
            names,
            id,
            allocated: tree.total_allocated(id),
            kind: tree.kind(id),
            created: tree.created(id),
        }
    }

    /// Whether `id` can still be the entry that was put into the basket.
    fn is_same(&self, tree: &Tree, id: NodeId) -> bool {
        let created = tree.created(id);
        self.kind == tree.kind(id) && (self.created == created || self.created == 0 || created == 0)
    }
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

impl Basket {
    /// Puts in other items and adds up their sizes.
    fn replace_with(&mut self, items: Vec<BasketItem>, selected: Option<usize>) {
        self.allocated = items
            .iter()
            .fold(0, |sum: u64, item| sum.saturating_add(item.allocated));
        self.items = Arc::new(items);
        self.selected = selected;
    }

    fn marked(&self) -> Option<&BasketItem> {
        self.items.get(self.selected?)
    }
}

impl AppState {
    pub(crate) fn basket_action(&mut self, action: BasketAction) -> Vec<Effect> {
        match action {
            BasketAction::AddSelected => self.add_to_basket(),
            BasketAction::Select(index) => {
                let Some(id) = self.basket.items.get(index).map(|item| item.id) else {
                    return Vec::new();
                };
                self.basket.selected = Some(index);
                self.handle(Action::Select(id, Origin::Elsewhere))
            }
            BasketAction::RemoveSelected => {
                self.remove_from_basket();
                Vec::new()
            }
            BasketAction::Clear => {
                self.basket = Basket::default();
                Vec::new()
            }
            BasketAction::Delete(how) => {
                let nodes = self.basket.items.iter().map(|item| item.id).collect();
                self.request_delete_of(nodes, how)
            }
        }
    }

    fn add_to_basket(&mut self) -> Vec<Effect> {
        let (Some(tree), Some(id)) = (self.tree.clone(), self.selected) else {
            return Vec::new();
        };
        // The same entries that can never be deleted.
        let parent = tree.parent(id);
        if parent.is_none() || (tree.is_joined() && parent == Some(tree.root())) {
            return self.fail(Failure::new(Text::CannotDeleteRoot, ""));
        }
        let covers = |item: &BasketItem| item.id == id || is_ancestor(&tree, item.id, id);
        if self.basket.items.iter().any(covers) {
            self.notice = Some(Notice::info(Text::BasketHasIt, Vec::new()));
            return Vec::new();
        }

        // The new item stands for everything below it.
        let marked = self.basket.marked().map(|item| item.id);
        let mut items: Vec<BasketItem> = self
            .basket
            .items
            .iter()
            .filter(|item| !is_ancestor(&tree, id, item.id))
            .cloned()
            .collect();
        if items.len() >= BASKET_LIMIT {
            let limit = i18n::count(BASKET_LIMIT as u64);
            self.notice = Some(Notice::info(Text::BasketFull, vec![limit]));
            return Vec::new();
        }
        items.push(BasketItem::new(&tree, id, tree.path_components(id)));
        let last = items.len() - 1;
        let selected =
            marked.map(|old| items.iter().position(|item| item.id == old).unwrap_or(last));
        self.basket.replace_with(items, selected);
        self.notice = Some(Notice::info(
            Text::BasketAdded,
            vec![
                i18n::count(self.basket.items.len() as u64),
                i18n::size(self.basket.allocated),
            ],
        ));
        Vec::new()
    }

    fn remove_from_basket(&mut self) {
        let Some(index) = self.basket.selected else {
            return;
        };
        let mut items = Arc::unwrap_or_clone(std::mem::take(&mut self.basket.items));
        if index < items.len() {
            items.remove(index);
        }
        let next = items.len().checked_sub(1).map(|last| index.min(last));
        self.basket.replace_with(items, next);
    }

    /// Called whenever `tree` was replaced or cleared: finds the items again and drops those
    /// that are gone.
    ///
    /// Runs on the UI thread. While a scan adds to its tree the ids stay as they are, which
    /// costs a few steps per item. Otherwise each folder above an item is listed once,
    /// however many items it holds.
    pub(crate) fn basket_tree_changed(&mut self) {
        if self.basket.items.is_empty() {
            return;
        }
        let Some(tree) = &self.tree else {
            self.basket = Basket::default();
            return;
        };
        let old = &self.basket.items;
        let mut selected = None;
        let mut seen = HashSet::new();
        let mut items = Vec::with_capacity(old.len());
        for (index, (item, found)) in old.iter().zip(find_items(tree, old)).enumerate() {
            // Two entries of a damaged volume can have the same path.
            let Some(id) = found.filter(|&id| item.is_same(tree, id) && seen.insert(id)) else {
                continue;
            };
            if self.basket.selected == Some(index) {
                selected = Some(items.len());
            }
            items.push(BasketItem::new(tree, id, item.names.clone()));
        }
        self.basket.replace_with(items, selected);
    }
}

/// Where the items are in `tree`, in the same order.
fn find_items(tree: &Tree, items: &[BasketItem]) -> Vec<Option<NodeId>> {
    let mut found: Vec<Option<NodeId>> = items
        .iter()
        .map(|item| is_at(tree, item.id, &item.names).then_some(item.id))
        .collect();

    let root = tree.name_wide(tree.root());
    let moved: Vec<usize> = (0..items.len())
        .filter(|&index| {
            found.get(index) == Some(&None)
                && items.get(index).and_then(|item| item.names.first()) == Some(&root)
        })
        .collect();
    let mut open = vec![(tree.root(), 1, moved)];
    while let Some((node, depth, wanted)) = open.pop() {
        let mut by_name: HashMap<&[u16], Vec<usize>> = HashMap::new();
        for index in wanted {
            match items.get(index).and_then(|item| item.names.get(depth)) {
                Some(name) => by_name.entry(name).or_default().push(index),
                None => {
                    if let Some(place) = found.get_mut(index) {
                        *place = Some(node);
                    }
                }
            }
        }
        if by_name.is_empty() {
            continue;
        }
        for child in tree.children(node) {
            if let Some(below) = by_name.remove(tree.name_wide(child).as_slice()) {
                open.push((child, depth + 1, below));
                if by_name.is_empty() {
                    break;
                }
            }
        }
    }
    found
}

/// Whether the entry `id` has exactly these names, from the root down.
fn is_at(tree: &Tree, id: NodeId, names: &[Vec<u16>]) -> bool {
    let mut current = Some(id);
    for name in names.iter().rev() {
        match current {
            Some(node) if tree.name_wide(node) == *name => current = tree.parent(node),
            _ => return false,
        }
    }
    current.is_none()
}

#[cfg(test)]
#[path = "basket_tests.rs"]
mod tests;
