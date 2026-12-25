//! The folder tree flattened to the rows that are visible, for a virtualized list.
//!
//! Opening a folder inserts the rows below it and closing it removes them. Sorting is done
//! here only for folders with few entries below them; for larger ones the caller gets a
//! [`BlockRequest`] to carry out on another thread and hands the [`Block`] back.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use hawk_model::{NodeId, NodeKind, Tree};

/// Most entries below a folder for which its rows are built at once instead of being
/// requested. It bounds the time one key press or click can take.
pub(crate) const INLINE_LIMIT: u64 = 4096;

/// One visible row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Row {
    /// The entry the row shows.
    pub(crate) id: NodeId,
    /// 0 for the root.
    pub(crate) depth: u32,
    /// Whether the folder is open. Its children may still be on their way.
    pub(crate) expanded: bool,
    /// Whether there is anything to open.
    pub(crate) has_children: bool,
}

/// What the rows below each folder are sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortKey {
    /// Allocated size of the subtree.
    Allocated,
    /// Logical size of the subtree.
    Logical,
    /// Number of files below a folder.
    Files,
    /// Name, ignoring case.
    Name,
    /// The entry's own modification time.
    Modified,
}

impl SortKey {
    /// Whether the first click on the column puts the largest value on top.
    pub(crate) fn descending_by_default(self) -> bool {
        self != Self::Name
    }
}

/// A sort key with its direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sort {
    /// The column.
    pub(crate) key: SortKey,
    /// Largest, newest or last first.
    pub(crate) descending: bool,
}

impl Sort {
    /// The key in its usual direction.
    pub(crate) fn by(key: SortKey) -> Self {
        Self {
            key,
            descending: key.descending_by_default(),
        }
    }

    /// The order after a click on the header of `key`: a second click turns it around.
    #[must_use]
    pub(crate) fn clicked(self, key: SortKey) -> Self {
        if self.key == key {
            Self {
                key,
                descending: !self.descending,
            }
        } else {
            Self::by(key)
        }
    }
}

impl Default for Sort {
    fn default() -> Self {
        Self::by(SortKey::Allocated)
    }
}

/// A key that moves the selection in the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    /// The row above.
    Up,
    /// The row below.
    Down,
    /// One page up.
    PageUp,
    /// One page down.
    PageDown,
    /// The first row.
    Home,
    /// The last row.
    End,
    /// Closes an open folder, otherwise goes to the parent.
    Left,
    /// Opens a closed folder, otherwise goes to its first child.
    Right,
}

/// What a key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Move {
    /// Nothing changes.
    Stay,
    /// Select the row with this index.
    To(usize),
    /// Open this folder.
    Expand(NodeId),
    /// Close this folder.
    Collapse(NodeId),
}

/// The rows below one folder, still to be built with [`BlockRequest::build`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BlockRequest {
    ticket: u64,
    at: NodeId,
    depth: u32,
    sort: Sort,
    expanded: HashSet<NodeId>,
}

impl BlockRequest {
    /// Sorts and lists the rows. This can take long, so run it off the UI thread.
    pub(crate) fn build(&self, tree: &Tree) -> Block {
        Block {
            ticket: self.ticket,
            at: self.at,
            rows: build_rows(tree, self.at, self.depth, self.sort, &self.expanded),
        }
    }
}

/// The finished rows below one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    ticket: u64,
    at: NodeId,
    rows: Vec<Row>,
}

/// The result of [`TreeRows::reveal`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reveal {
    /// The entry is in the row with this index.
    Visible(usize),
    /// The row will exist once this request has been carried out.
    Requested(BlockRequest),
    /// The row is part of a request that was made earlier.
    Waiting,
}

/// The visible rows, the open folders and the position of the selection.
#[derive(Debug, Clone, Default)]
pub(crate) struct TreeRows {
    /// Every open folder, including those inside closed ones, which open again with them.
    pub(crate) expanded: HashSet<NodeId>,
    /// The visible rows from top to bottom. Read only; change them through the methods.
    pub(crate) rows: Vec<Row>,
    sort: Sort,
    /// Grows with every change of `rows`, for the virtual list.
    revision: u64,
    cursor: Option<usize>,
    /// Folders whose rows were requested, with the newest ticket of each.
    loading: HashMap<NodeId, u64>,
    last_ticket: u64,
}

impl TreeRows {
    /// Rows for a whole tree with the given folders open; the root is always open. Takes
    /// time in proportion to the rows and their sorting, so use it off the UI thread.
    pub(crate) fn build(tree: &Tree, sort: Sort, mut expanded: HashSet<NodeId>) -> Self {
        let root = tree.root();
        expanded.insert(root);
        let mut rows = vec![row(tree, root, 0, &expanded)];
        rows.extend(build_rows(tree, root, 0, sort, &expanded));
        Self {
            expanded,
            rows,
            sort,
            ..Self::default()
        }
    }

    /// No rows, with the order for those to come.
    pub(crate) fn empty(sort: Sort) -> Self {
        Self {
            sort,
            ..Self::default()
        }
    }

    /// The number of visible rows.
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether there are no rows.
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The current order.
    pub(crate) fn sort(&self) -> Sort {
        self.sort
    }

    /// A number that grows whenever the rows change.
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// The index of the selected row, if it is visible.
    pub(crate) fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// The entry in the selected row.
    pub(crate) fn cursor_id(&self) -> Option<NodeId> {
        self.rows.get(self.cursor?).map(|row| row.id)
    }

    /// Whether the rows below this folder are still being built.
    pub(crate) fn is_loading(&self, id: NodeId) -> bool {
        self.loading.contains_key(&id)
    }

    /// Takes over the rows of `other`, keeping revision and tickets growing, so that
    /// neither the list nor a late [`Block`] mistakes the new rows for the old ones.
    pub(crate) fn replace_with(&mut self, other: Self) {
        *self = Self {
            revision: self.revision + 1,
            last_ticket: self.last_ticket,
            loading: HashMap::new(),
            ..other
        };
    }

    /// The row showing `id`.
    pub(crate) fn position(&self, id: NodeId) -> Option<usize> {
        if self.cursor_id() == Some(id) {
            return self.cursor;
        }
        self.rows.iter().position(|row| row.id == id)
    }

    /// Moves the selection to the row of `id`, or to no row, and returns its index.
    pub(crate) fn set_cursor(&mut self, id: Option<NodeId>) -> Option<usize> {
        self.cursor = id.and_then(|id| self.position(id));
        self.cursor
    }

    /// Moves the selection to a row by its index and returns its entry.
    pub(crate) fn set_cursor_index(&mut self, index: usize) -> Option<NodeId> {
        let id = self.rows.get(index)?.id;
        self.cursor = Some(index);
        Some(id)
    }

    /// Opens a folder. Returns a request when its rows have to be built elsewhere.
    pub(crate) fn expand(&mut self, tree: &Tree, id: NodeId) -> Option<BlockRequest> {
        let index = self.position(id)?;
        let row = self.rows.get_mut(index)?;
        if row.expanded || !row.has_children {
            return None;
        }
        row.expanded = true;
        self.expanded.insert(id);
        self.revision += 1;
        self.fill(tree, id)
    }

    /// Closes a folder. A selection inside it moves to the folder itself. Returns a
    /// request if rows further up were being built and are now out of date.
    pub(crate) fn collapse(&mut self, tree: &Tree, id: NodeId) -> Option<BlockRequest> {
        let index = self.position(id)?;
        let row = self.rows.get_mut(index)?;
        if !row.expanded {
            return None;
        }
        row.expanded = false;
        self.expanded.remove(&id);
        self.loading
            .retain(|&other, _| other != id && !is_ancestor(tree, id, other));
        let start = index + 1;
        let end = self.block_end(index);
        self.rows.drain(start..end);
        self.cursor = self.cursor.map(|cursor| {
            if cursor < start {
                cursor
            } else if cursor < end {
                index
            } else {
                cursor - (end - start)
            }
        });
        self.revision += 1;
        self.loading_ancestor(tree, id)?;
        self.fill(tree, id)
    }

    /// Changes the order of all rows. The old order stays visible until a returned request
    /// has been carried out.
    pub(crate) fn set_sort(&mut self, tree: &Tree, sort: Sort) -> Option<BlockRequest> {
        if sort == self.sort {
            return None;
        }
        self.sort = sort;
        if self.rows.is_empty() {
            return None;
        }
        self.loading.clear();
        self.fill(tree, tree.root())
    }

    /// Opens every folder above `id` and, if its row is there already, selects it.
    pub(crate) fn reveal(&mut self, tree: &Tree, id: NodeId) -> Reveal {
        let mut first_closed = None;
        let mut current = tree.parent(id);
        while let Some(folder) = current {
            if self.expanded.insert(folder) {
                first_closed = Some(folder);
            }
            current = tree.parent(folder);
        }
        if let Some(folder) = first_closed {
            // Everything above it was open, so its row exists or is being built.
            if let Some(index) = self.position(folder)
                && let Some(row) = self.rows.get_mut(index)
            {
                row.expanded = true;
            }
            self.revision += 1;
            if let Some(request) = self.fill(tree, folder) {
                self.cursor = None;
                return Reveal::Requested(request);
            }
        }
        match self.set_cursor(Some(id)) {
            Some(index) => Reveal::Visible(index),
            None => Reveal::Waiting,
        }
    }

    /// Inserts the rows of a finished request in place of those now below the folder.
    /// Returns false, changing nothing, if the request is out of date.
    pub(crate) fn install(&mut self, tree: &Tree, block: Block) -> bool {
        if self.loading.get(&block.at) != Some(&block.ticket) {
            return false;
        }
        self.loading
            .retain(|&other, _| other != block.at && !is_ancestor(tree, block.at, other));
        let Some(index) = self.position(block.at) else {
            return false;
        };
        let start = index + 1;
        let end = self.block_end(index);
        let added = block.rows.len();
        let selected = self.cursor_id();
        drop(self.rows.splice(start..end, block.rows));
        self.cursor = match self.cursor {
            Some(cursor) if cursor >= end => Some(cursor - (end - start) + added),
            Some(cursor) if cursor >= start => self
                .rows
                .iter()
                .skip(start)
                .take(added)
                .position(|row| Some(row.id) == selected)
                .map(|offset| start + offset),
            other => other,
        };
        self.revision += 1;
        true
    }

    /// Closes the folders whose rows never arrived, so that they can be opened again.
    pub(crate) fn abandon_loading(&mut self) {
        let waiting = std::mem::take(&mut self.loading);
        for id in waiting.into_keys() {
            // Rows that are there already (a new order was on its way) stay as they are.
            if let Some(index) = self.position(id)
                && self.block_end(index) == index + 1
                && let Some(row) = self.rows.get_mut(index)
            {
                row.expanded = false;
                self.expanded.remove(&id);
            }
        }
        self.revision += 1;
    }

    /// What `key` does. `page` is the number of rows that fit in the list.
    pub(crate) fn move_selection(&self, key: Key, page: usize) -> Move {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return Move::Stay;
        };
        let Some(index) = self.cursor.filter(|&cursor| cursor <= last) else {
            return Move::To(if key == Key::End { last } else { 0 });
        };
        let Some(row) = self.rows.get(index) else {
            return Move::Stay;
        };
        let page = page.max(1);
        let to = match key {
            Key::Up => index.saturating_sub(1),
            Key::Down => index.saturating_add(1).min(last),
            Key::PageUp => index.saturating_sub(page),
            Key::PageDown => index.saturating_add(page).min(last),
            Key::Home => 0,
            Key::End => last,
            Key::Left if row.expanded => return Move::Collapse(row.id),
            Key::Left => self
                .rows
                .iter()
                .take(index)
                .rposition(|above| above.depth < row.depth)
                .unwrap_or(index),
            Key::Right if !row.has_children => index,
            Key::Right if !row.expanded => return Move::Expand(row.id),
            Key::Right => match self.rows.get(index + 1) {
                Some(below) if below.depth > row.depth => index + 1,
                _ => index,
            },
        };
        if to == index {
            Move::Stay
        } else {
            Move::To(to)
        }
    }

    /// The end of the rows below the row at `index`.
    fn block_end(&self, index: usize) -> usize {
        let Some(row) = self.rows.get(index) else {
            return self.rows.len();
        };
        self.rows
            .iter()
            .skip(index + 1)
            .position(|below| below.depth <= row.depth)
            .map_or(self.rows.len(), |offset| index + 1 + offset)
    }

    /// The topmost folder above `id` whose rows are being built.
    fn loading_ancestor(&self, tree: &Tree, id: NodeId) -> Option<NodeId> {
        let mut found = None;
        let mut current = tree.parent(id);
        while let Some(folder) = current {
            if self.loading.contains_key(&folder) {
                found = Some(folder);
            }
            current = tree.parent(folder);
        }
        found
    }

    /// Builds the rows below `id` or asks for them. If a folder further up is being built,
    /// that request knows nothing of the change that led here, so it is made again.
    fn fill(&mut self, tree: &Tree, id: NodeId) -> Option<BlockRequest> {
        let at = self.loading_ancestor(tree, id).unwrap_or(id);
        let depth = self.rows.get(self.position(at)?)?.depth;
        self.last_ticket += 1;
        self.loading.insert(at, self.last_ticket);
        let request = BlockRequest {
            ticket: self.last_ticket,
            at,
            depth,
            sort: self.sort,
            expanded: self.expanded.clone(),
        };
        if tree.file_count(at).saturating_add(tree.dir_count(at)) > INLINE_LIMIT {
            return Some(request);
        }
        self.install(tree, request.build(tree));
        None
    }
}

fn row(tree: &Tree, id: NodeId, depth: u32, expanded: &HashSet<NodeId>) -> Row {
    let has_children = tree.file_count(id) > 0 || tree.dir_count(id) > 0;
    Row {
        id,
        depth,
        expanded: has_children && expanded.contains(&id),
        has_children,
    }
}

/// All rows below `at`, without its own.
fn build_rows(
    tree: &Tree,
    at: NodeId,
    depth: u32,
    sort: Sort,
    expanded: &HashSet<NodeId>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut open = vec![(sorted_children(tree, at, sort).into_iter(), depth + 1)];
    while let Some((children, depth)) = open.last_mut() {
        let depth = *depth;
        let Some(id) = children.next() else {
            open.pop();
            continue;
        };
        let row = row(tree, id, depth, expanded);
        rows.push(row);
        if row.expanded {
            open.push((sorted_children(tree, id, sort).into_iter(), depth + 1));
        }
    }
    rows
}

/// The children of a folder in the given order; equal values are ordered by name.
pub(crate) fn sorted_children(tree: &Tree, id: NodeId, sort: Sort) -> Vec<NodeId> {
    let by_number = |value: &dyn Fn(NodeId) -> u64| {
        let mut children = tree.children(id);
        children.sort_by_cached_key(|&child| (Reverse(value(child)), name_key(tree, child)));
        children
    };
    let mut children = match sort.key {
        SortKey::Allocated => tree.children_by_allocated(id),
        SortKey::Logical => by_number(&|child| tree.total_logical(child)),
        SortKey::Files => by_number(&|child| tree.file_count(child)),
        SortKey::Modified => by_number(&|child| tree.modified(child)),
        SortKey::Name => {
            let mut children = tree.children(id);
            children.sort_by_cached_key(|&child| name_key(tree, child));
            children
        }
    };
    if sort.descending != sort.key.descending_by_default() {
        children.reverse();
    }
    children
}

fn name_key(tree: &Tree, id: NodeId) -> String {
    tree.name_lossy(id).to_lowercase()
}

/// Whether `ancestor` is strictly above `id`.
pub(crate) fn is_ancestor(tree: &Tree, ancestor: NodeId, id: NodeId) -> bool {
    let mut current = tree.parent(id);
    while let Some(folder) = current {
        if folder == ancestor {
            return true;
        }
        current = tree.parent(folder);
    }
    false
}

/// The share of its parent's allocated size that an entry takes, from 0 to 1. The root has
/// all of it.
pub(crate) fn share_of_parent(tree: &Tree, id: NodeId) -> f64 {
    let Some(parent) = tree.parent(id) else {
        return 1.0;
    };
    let whole = tree.total_allocated(parent);
    if whole == 0 {
        0.0
    } else {
        (tree.total_allocated(id) as f64 / whole as f64).min(1.0)
    }
}

/// What has to survive when one tree takes the place of another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ViewSnapshot {
    /// The open folders.
    pub(crate) expanded: HashSet<NodeId>,
    /// The selected entry.
    pub(crate) selected: Option<NodeId>,
    /// The folder the treemap shows.
    pub(crate) zoom: NodeId,
    /// The folders that the block view of the treemap has split.
    pub(crate) open_blocks: Arc<BTreeSet<NodeId>>,
    /// The order of the rows.
    pub(crate) sort: Sort,
}

/// A [`ViewSnapshot`] translated to a new tree.
#[derive(Debug, Clone)]
pub(crate) struct CarriedView {
    /// The rows of the new tree, with the selection at its place.
    pub(crate) rows: TreeRows,
    /// The selected entry, or the closest folder above it that still exists.
    pub(crate) selected: Option<NodeId>,
    /// The folder the treemap shows, or the closest one above it that still exists.
    pub(crate) zoom: NodeId,
    /// The split folders that still exist.
    pub(crate) open_blocks: Arc<BTreeSet<NodeId>>,
}

/// Finds the entries of a view in a new tree by their paths and builds the new rows. Run
/// it off the UI thread. Without an old tree, the view starts afresh.
pub(crate) fn carry_over(old: Option<&Tree>, new: &Tree, view: &ViewSnapshot) -> CarriedView {
    let Some(old) = old else {
        return CarriedView {
            rows: TreeRows::build(new, view.sort, HashSet::new()),
            selected: None,
            zoom: new.root(),
            open_blocks: Arc::default(),
        };
    };
    let wanted = view
        .expanded
        .iter()
        .chain(view.open_blocks.iter())
        .copied()
        .chain(view.selected)
        .chain([view.zoom]);
    let map = map_nodes(old, new, wanted);
    let closest = |id: NodeId| {
        let mut current = Some(id);
        while let Some(node) = current {
            if let Some(&found) = map.get(&node) {
                return found;
            }
            current = old.parent(node);
        }
        new.root()
    };
    let selected = view.selected.map(closest);
    let mut zoom = closest(view.zoom);
    if new.kind(zoom) != NodeKind::Dir {
        zoom = new.parent(zoom).unwrap_or(new.root());
    }
    let mut expanded: HashSet<NodeId> = view
        .expanded
        .iter()
        .filter_map(|id| map.get(id).copied())
        .collect();
    let mut above = selected.and_then(|id| new.parent(id));
    while let Some(folder) = above {
        expanded.insert(folder);
        above = new.parent(folder);
    }
    let open_blocks = view.open_blocks.iter();
    let open_blocks = open_blocks
        .filter_map(|id| map.get(id).copied())
        .filter(|&id| new.kind(id) == NodeKind::Dir)
        .collect();
    let mut rows = TreeRows::build(new, view.sort, expanded);
    rows.set_cursor(selected);
    CarriedView {
        rows,
        selected,
        zoom,
        open_blocks: Arc::new(open_blocks),
    }
}

/// Where the `wanted` entries of `old`, and everything above them, are in `new`. Missing
/// ones are left out. Each folder on the way is listed once.
fn map_nodes(
    old: &Tree,
    new: &Tree,
    wanted: impl Iterator<Item = NodeId>,
) -> HashMap<NodeId, NodeId> {
    let mut seen = HashSet::new();
    let mut wanted_children: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    for id in wanted {
        let mut current = id;
        while seen.insert(current)
            && let Some(parent) = old.parent(current)
        {
            wanted_children.entry(parent).or_default().push(current);
            current = parent;
        }
    }

    let mut map = HashMap::from([(old.root(), new.root())]);
    let mut open = vec![(old.root(), new.root())];
    while let Some((old_folder, new_folder)) = open.pop() {
        let Some(children) = wanted_children.get(&old_folder) else {
            continue;
        };
        let mut by_name: HashMap<Vec<u16>, NodeId> = children
            .iter()
            .map(|&child| (old.name_wide(child), child))
            .collect();
        for candidate in new.children(new_folder) {
            if by_name.is_empty() {
                break;
            }
            if let Some(child) = by_name.remove(&new.name_wide(candidate)) {
                map.insert(child, candidate);
                open.push((child, candidate));
            }
        }
    }
    map
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
