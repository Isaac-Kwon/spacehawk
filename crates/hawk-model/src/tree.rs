//! The tree arena.
//!
//! Every entry is a fixed-size node in one vector, linked by `u32` indices. All names
//! live in one byte buffer. Data that only folders need (first child, subtree totals)
//! is kept in a second vector so that files stay small. A parent always has a smaller
//! index than its children, and no operation recurses.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;

use crate::Filter;
use crate::names::{decode_wtf8, encode_wtf8, lossy_wtf8};

/// "No node" or "no folder record". Never used as a real index.
const NONE: u32 = u32::MAX;

/// The index of a node in its [`Tree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

/// What a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    File,
    Dir,
}

/// Facts about a node, as a set of bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NodeFlags(pub u16);

impl NodeFlags {
    /// A symbolic link or junction; it is never followed.
    pub const LINK: Self = Self(1);
    /// Some other kind of reparse point.
    pub const REPARSE_OTHER: Self = Self(1 << 1);
    /// The content is not stored locally.
    pub const ONLINE_ONLY: Self = Self(1 << 2);
    pub const SPARSE: Self = Self(1 << 3);
    pub const COMPRESSED: Self = Self(1 << 4);
    /// A folder that could not be listed.
    pub const UNREADABLE: Self = Self(1 << 5);
    /// The allocated size is an estimate.
    pub const ESTIMATED: Self = Self(1 << 6);
    /// The file is assumed to be stored inside its file record.
    pub const RESIDENT_GUESS: Self = Self(1 << 7);
    /// A further name of a file whose size is counted at another of its names; this
    /// node's own sizes are 0.
    pub const HARD_LINK: Self = Self(1 << 8);
    /// A listed folder in which single entries could not be read. They are missing.
    pub const ENTRIES_MISSING: Self = Self(1 << 9);
    /// On the root of a scan: entries are missing, and it is not known from which folders.
    pub const ENTRIES_LOST: Self = Self(1 << 10);

    /// Whether every bit of `other` is set.
    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// The bits of both sets.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// The description of a node to add.
#[derive(Debug, Clone, Copy)]
pub struct NewNode<'a> {
    /// The name in UTF-16; it does not have to be valid.
    pub name: &'a [u16],
    pub kind: NodeKind,
    pub flags: NodeFlags,
    /// The node's own logical size in bytes.
    pub logical: u64,
    /// The node's own allocated size in bytes.
    pub allocated: u64,
    /// Windows FILETIME ticks (100 ns since 1601-01-01 UTC); 0 if unknown.
    pub modified: u64,
    /// Creation time in the same form. Deleting checks it against the file on disk.
    pub created: u64,
    pub attributes: u32,
}

/// Why a node could not be added or why the tree is not as expected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelError {
    /// The tree already holds as many nodes as `u32` indices allow.
    TooManyNodes,
    /// The name is longer than 65535 bytes in its stored form.
    NameTooLong,
    /// The shared name buffer is full.
    NamesFull,
    /// The parent is a file.
    NotADirectory,
    /// The node does not exist.
    BadNode,
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooManyNodes => "the tree cannot hold more entries",
            Self::NameTooLong => "a name is too long",
            Self::NamesFull => "the name buffer is full",
            Self::NotADirectory => "the parent is not a folder",
            Self::BadNode => "no such node",
        })
    }
}

impl std::error::Error for ModelError {}

#[derive(Debug, Clone)]
pub(crate) struct Node {
    parent: u32,
    next_sibling: u32,
    name_offset: u32,
    /// Index into `Tree::dirs`; `NONE` for a file.
    dir: u32,
    logical: u64,
    allocated: u64,
    modified: u64,
    created: u64,
    attributes: u32,
    flags: NodeFlags,
    name_len: u16,
}

impl Node {
    /// The node, with times and attributes that are 0 (unknown) taken from `old`.
    fn with_unknown_from(mut self, old: &Node) -> Self {
        if self.modified == 0 {
            self.modified = old.modified;
        }
        if self.created == 0 {
            self.created = old.created;
        }
        if self.attributes == 0 {
            self.attributes = old.attributes;
        }
        self
    }
}

#[derive(Debug, Clone)]
struct Dir {
    first_child: u32,
    last_child: u32,
    /// Totals of the subtree, including the folder's own sizes.
    total_logical: u64,
    total_allocated: u64,
    /// Descendants, not counting the folder itself.
    files: u32,
    dirs: u32,
}

impl Dir {
    fn new(logical: u64, allocated: u64) -> Self {
        Self {
            first_child: NONE,
            last_child: NONE,
            total_logical: logical,
            total_allocated: allocated,
            files: 0,
            dirs: 0,
        }
    }

    fn add(&mut self, logical: u64, allocated: u64, files: u32, dirs: u32) {
        self.total_logical = self.total_logical.saturating_add(logical);
        self.total_allocated = self.total_allocated.saturating_add(allocated);
        self.files = self.files.saturating_add(files);
        self.dirs = self.dirs.saturating_add(dirs);
    }
}

/// Where the next node goes.
struct Slot {
    id: u32,
    /// The folder record of its parent.
    parent_dir: u32,
    /// The folder record it gets if it is a folder.
    dir: u32,
}

/// A file tree with up-to-date totals for every folder.
///
/// Asking about a [`NodeId`] that does not belong to the tree does not panic: it gives
/// an empty name, zero sizes, no parent and no children.
#[derive(Debug, Clone)]
pub struct Tree {
    nodes: Vec<Node>,
    dirs: Vec<Dir>,
    names: Vec<u8>,
    /// The root's name is a path and may be longer than other names.
    root_name: Vec<u8>,
    /// The root is synthetic and its children are the roots of several scans.
    joined: bool,
}

impl Tree {
    /// A tree holding only the root folder.
    pub fn new(root_name: &[u16]) -> Tree {
        let mut encoded = Vec::new();
        encode_wtf8(root_name, &mut encoded);
        Tree {
            nodes: vec![Node {
                parent: NONE,
                next_sibling: NONE,
                name_offset: 0,
                dir: 0,
                logical: 0,
                allocated: 0,
                modified: 0,
                created: 0,
                attributes: 0,
                flags: NodeFlags::default(),
                name_len: 0,
            }],
            dirs: vec![Dir::new(0, 0)],
            names: Vec::new(),
            root_name: encoded,
            joined: false,
        }
    }

    /// One tree out of several, such as the scans of several drives. The new root is
    /// synthetic: it has the label `name`, no size of its own and no path. Its children
    /// are the roots of `parts`, in order, as folders. A part that is itself joined
    /// contributes its children instead. Takes time linear in the size of the result.
    pub fn join(name: &[u16], parts: &[Tree]) -> Result<Tree, ModelError> {
        let mut tree = Tree::new(name);
        tree.joined = true;
        for part in parts {
            let target = if part.joined {
                tree.root()
            } else {
                let root = part.nodes.first().ok_or(ModelError::BadNode)?;
                tree.link_copy(NodeId(0), &part.root_name, root)?
            };
            tree.graft(part, target)?;
        }
        tree.sum_totals();
        Ok(tree)
    }

    /// Whether the tree was made by [`join`](Self::join): the root is not a folder on
    /// disk, and its children are named with whole paths.
    pub fn is_joined(&self) -> bool {
        self.joined
    }

    /// A copy in which `at` and everything below it is replaced by the contents of `new`,
    /// or removed if `new` is `None`. Returns the id of the replacement in the copy; the
    /// ids of other nodes may change too. Takes time linear in the size of both trees.
    ///
    /// The replacement keeps the name of `at` and its place among its siblings. The rest
    /// comes from the root of `new`, except that times and attributes which are 0
    /// (unknown) there are kept from `at`.
    ///
    /// Fails with [`ModelError::BadNode`] if `at` does not exist, if the root would be
    /// removed, or if a joined tree would replace anything but the root.
    pub fn with_subtree(
        &self,
        at: NodeId,
        new: Option<&Tree>,
    ) -> Result<(Tree, Option<NodeId>), ModelError> {
        let old = self.node(at).ok_or(ModelError::BadNode)?;
        let new_root = match new {
            Some(new) => {
                let root = new.nodes.first().ok_or(ModelError::BadNode)?;
                Some(root.clone().with_unknown_from(old))
            }
            None => None,
        };
        if at == self.root() {
            let (Some(new), Some(new_root)) = (new, new_root) else {
                return Err(ModelError::BadNode);
            };
            let mut tree = new.clone();
            tree.root_name.clone_from(&self.root_name);
            if let Some(root) = tree.nodes.first_mut() {
                *root = new_root;
            }
            return Ok((tree, Some(at)));
        }
        if new.is_some_and(Tree::is_joined) {
            return Err(ModelError::BadNode);
        }

        let root = self.nodes.first().ok_or(ModelError::BadNode)?;
        let mut tree = Tree {
            nodes: vec![root.clone()],
            dirs: vec![Dir::new(root.logical, root.allocated)],
            names: Vec::new(),
            root_name: self.root_name.clone(),
            joined: self.joined,
        };
        tree.reserve_for(self);
        // The new id of every copied node; `NONE` for `at` and everything below it.
        let mut moved = vec![NONE; self.nodes.len()];
        if let Some(root) = moved.first_mut() {
            *root = 0;
        }
        let mut replacement = None;
        for (index, node) in self.nodes.iter().enumerate().skip(1) {
            let parent = moved.get(node.parent as usize).copied().unwrap_or(NONE);
            if parent == NONE {
                continue;
            }
            let name = self.stored_name(index, node);
            if index == at.0 as usize {
                if let Some(new_root) = &new_root {
                    replacement = Some(tree.link_copy(NodeId(parent), name, new_root)?);
                }
                continue;
            }
            let id = tree.link_copy(NodeId(parent), name, node)?;
            if let Some(entry) = moved.get_mut(index) {
                *entry = id.0;
            }
        }
        if let (Some(new), Some(target)) = (new, replacement) {
            tree.graft(new, target)?;
        }
        tree.sum_totals();
        Ok((tree, replacement))
    }

    /// Makes room for more nodes and name bytes, to avoid moving them while adding.
    pub fn reserve(&mut self, nodes: usize, name_bytes: usize) {
        self.nodes.reserve(nodes);
        self.names.reserve(name_bytes);
    }

    pub fn root(&self) -> NodeId {
        NodeId(0)
    }

    /// The number of nodes, including the root.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Always false: a tree has at least its root.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Appends a child to a folder and adds it to the totals of every ancestor.
    pub fn add_child(&mut self, parent: NodeId, node: &NewNode<'_>) -> Result<NodeId, ModelError> {
        let id = self.link_child(parent, node)?;
        let (files, dirs) = match node.kind {
            NodeKind::File => (1, 0),
            NodeKind::Dir => (0, 1),
        };
        self.propagate(parent.0, node.logical, node.allocated, files, dirs);
        Ok(id)
    }

    /// Stores and links a node without touching any totals.
    pub(crate) fn link_child(
        &mut self,
        parent: NodeId,
        node: &NewNode<'_>,
    ) -> Result<NodeId, ModelError> {
        let slot = self.next_slot(parent)?;
        let (name_offset, name_len) = self.push_name(node.name)?;
        let dir = match node.kind {
            NodeKind::File => NONE,
            NodeKind::Dir => slot.dir,
        };
        let record = Node {
            parent: parent.0,
            next_sibling: NONE,
            name_offset,
            dir,
            logical: node.logical,
            allocated: node.allocated,
            modified: node.modified,
            created: node.created,
            attributes: node.attributes,
            flags: node.flags,
            name_len,
        };
        Ok(self.attach(&slot, record))
    }

    /// Like [`link_child`](Self::link_child), for a node of another tree. Everything but
    /// the name is taken from `node`.
    fn link_copy(
        &mut self,
        parent: NodeId,
        name: &[u8],
        node: &Node,
    ) -> Result<NodeId, ModelError> {
        let slot = self.next_slot(parent)?;
        let (name_offset, name_len) = self.push_name_bytes(name)?;
        let record = Node {
            parent: parent.0,
            next_sibling: NONE,
            name_offset,
            dir: if node.dir == NONE { NONE } else { slot.dir },
            name_len,
            ..node.clone()
        };
        Ok(self.attach(&slot, record))
    }

    /// Links copies of everything below the root of `source` under the folder `target`,
    /// without touching any totals.
    fn graft(&mut self, source: &Tree, target: NodeId) -> Result<(), ModelError> {
        // Nodes are copied in order, so every id moves by the same distance: 1 to `first`.
        let first = u32::try_from(self.nodes.len()).map_err(|_| ModelError::TooManyNodes)?;
        self.reserve_for(source);
        for (index, node) in source.nodes.iter().enumerate().skip(1) {
            let parent = match node.parent.checked_sub(1) {
                None => target,
                Some(below) => NodeId(first.checked_add(below).ok_or(ModelError::TooManyNodes)?),
            };
            self.link_copy(parent, source.stored_name(index, node), node)?;
        }
        Ok(())
    }

    /// Makes room for the contents of `source`, so that large copies do not reallocate.
    fn reserve_for(&mut self, source: &Tree) {
        self.nodes.reserve(source.nodes.len());
        self.dirs.reserve(source.dirs.len());
        self.names.reserve(source.names.len());
    }

    /// Where a new child of `parent` goes; fails if there can be none.
    fn next_slot(&self, parent: NodeId) -> Result<Slot, ModelError> {
        let parent_dir = self.node(parent).ok_or(ModelError::BadNode)?.dir;
        if self.dirs.get(parent_dir as usize).is_none() {
            return Err(ModelError::NotADirectory);
        }
        let id = u32::try_from(self.nodes.len())
            .ok()
            .filter(|&id| id != NONE)
            .ok_or(ModelError::TooManyNodes)?;
        // There are never more folders than nodes, so this fits.
        let dir = u32::try_from(self.dirs.len()).map_err(|_| ModelError::TooManyNodes)?;
        Ok(Slot {
            id,
            parent_dir,
            dir,
        })
    }

    /// Appends a finished node and links it as the last child of its parent.
    fn attach(&mut self, slot: &Slot, node: Node) -> NodeId {
        if node.dir != NONE {
            self.dirs.push(Dir::new(node.logical, node.allocated));
        }
        self.nodes.push(node);
        if let Some(record) = self.dirs.get_mut(slot.parent_dir as usize) {
            if record.first_child == NONE {
                record.first_child = slot.id;
            }
            let last_child = std::mem::replace(&mut record.last_child, slot.id);
            if let Some(previous) = self.nodes.get_mut(last_child as usize) {
                previous.next_sibling = slot.id;
            }
        }
        NodeId(slot.id)
    }

    /// Adds up the totals of all folders. Every folder must still have only its own share
    /// in them, as after linking without [`propagate`](Self::propagate).
    pub(crate) fn sum_totals(&mut self) {
        // Children come after their parents, so each folder is complete when it is added.
        for node in self.nodes.iter().skip(1).rev() {
            let (logical, allocated, files, dirs) = match self.dirs.get(node.dir as usize) {
                Some(d) => (
                    d.total_logical,
                    d.total_allocated,
                    d.files,
                    d.dirs.saturating_add(1),
                ),
                None => (node.logical, node.allocated, 1, 0),
            };
            let parent_dir = self.nodes.get(node.parent as usize).map_or(NONE, |p| p.dir);
            if let Some(sum) = self.dirs.get_mut(parent_dir as usize) {
                sum.add(logical, allocated, files, dirs);
            }
        }
    }

    /// Adds to the own share of a folder whose totals are not summed up yet.
    pub(crate) fn add_own(&mut self, id: NodeId, logical: u64, allocated: u64) {
        let Some(node) = self.nodes.get_mut(id.0 as usize) else {
            return;
        };
        node.logical = node.logical.saturating_add(logical);
        node.allocated = node.allocated.saturating_add(allocated);
        if let Some(dir) = self.dirs.get_mut(node.dir as usize) {
            dir.add(logical, allocated, 0, 0);
        }
    }

    /// Makes the root a synthetic one, as [`join`](Self::join) does.
    pub(crate) fn mark_joined(&mut self) {
        self.joined = true;
    }

    /// Appends a name to the shared buffer and returns its offset and length.
    fn push_name(&mut self, name: &[u16]) -> Result<(u32, u16), ModelError> {
        // Each unit takes at least one byte, so this bounds the work below.
        if name.len() > usize::from(u16::MAX) {
            return Err(ModelError::NameTooLong);
        }
        let start = self.names.len();
        encode_wtf8(name, &mut self.names);
        self.finish_name(start)
    }

    /// [`push_name`](Self::push_name) for a name already in its stored form.
    fn push_name_bytes(&mut self, name: &[u8]) -> Result<(u32, u16), ModelError> {
        if name.len() > usize::from(u16::MAX) {
            return Err(ModelError::NameTooLong);
        }
        let start = self.names.len();
        self.names.extend_from_slice(name);
        self.finish_name(start)
    }

    /// The offset and length of the name appended at `start`, which is removed again if
    /// they do not fit.
    fn finish_name(&mut self, start: usize) -> Result<(u32, u16), ModelError> {
        let offset = u32::try_from(start);
        let length = u16::try_from(self.names.len() - start);
        let fits = u32::try_from(self.names.len()).is_ok();
        match (offset, length) {
            (Ok(offset), Ok(length)) if fits => Ok((offset, length)),
            (_, length) => {
                self.names.truncate(start);
                Err(if length.is_err() {
                    ModelError::NameTooLong
                } else {
                    ModelError::NamesFull
                })
            }
        }
    }

    fn propagate(&mut self, from: u32, logical: u64, allocated: u64, files: u32, dirs: u32) {
        let mut current = from;
        // `NONE` is past the end of `nodes`, which ends the walk at the root.
        while let Some(node) = self.nodes.get(current as usize) {
            current = node.parent;
            if let Some(dir) = self.dirs.get_mut(node.dir as usize) {
                dir.add(logical, allocated, files, dirs);
            }
        }
    }

    /// Adds flags to a node.
    pub fn set_flags(&mut self, id: NodeId, flags: NodeFlags) {
        if let Some(node) = self.nodes.get_mut(id.0 as usize) {
            node.flags = node.flags.union(flags);
        }
    }

    /// Sets the times (FILETIME ticks) and attributes of a node. [`new`](Self::new) leaves
    /// those of the root at 0, "unknown".
    pub fn set_info(&mut self, id: NodeId, modified: u64, created: u64, attributes: u32) {
        if let Some(node) = self.nodes.get_mut(id.0 as usize) {
            node.modified = modified;
            node.created = created;
            node.attributes = attributes;
        }
    }

    fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.0 as usize)
    }

    fn dir(&self, id: NodeId) -> Option<&Dir> {
        self.dirs.get(self.node(id)?.dir as usize)
    }

    pub fn kind(&self, id: NodeId) -> NodeKind {
        match self.dir(id) {
            Some(_) => NodeKind::Dir,
            None => NodeKind::File,
        }
    }

    pub fn flags(&self, id: NodeId) -> NodeFlags {
        self.node(id).map_or_else(NodeFlags::default, |n| n.flags)
    }

    pub fn attributes(&self, id: NodeId) -> u32 {
        self.node(id).map_or(0, |n| n.attributes)
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.node(id)?.parent;
        (parent != NONE).then_some(NodeId(parent))
    }

    /// The child that was added first.
    pub(crate) fn first_child(&self, id: NodeId) -> Option<NodeId> {
        self.dir(id)
            .map(|dir| dir.first_child)
            .filter(|&child| child != NONE)
            .map(NodeId)
    }

    /// The child of the same parent that was added next.
    pub(crate) fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.node(id)
            .map(|node| node.next_sibling)
            .filter(|&sibling| sibling != NONE)
            .map(NodeId)
    }

    /// The children in the order they were added.
    pub fn children(&self, id: NodeId) -> Vec<NodeId> {
        self.child_ids(id).collect()
    }

    fn child_ids(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        // `NONE` is past the end of `nodes`, which ends the list.
        let existing = move |index: u32| self.nodes.get(index as usize).map(|_| NodeId(index));
        let first = self.dir(id).and_then(|dir| existing(dir.first_child));
        std::iter::successors(first, move |&child| {
            existing(self.node(child)?.next_sibling)
        })
    }

    /// The children, largest total allocated size first; equal sizes by name.
    pub fn children_by_allocated(&self, id: NodeId) -> Vec<NodeId> {
        let mut children = self.children(id);
        children.sort_by(|&a, &b| {
            self.total_allocated(b)
                .cmp(&self.total_allocated(a))
                .then_with(|| self.name_bytes(a).cmp(self.name_bytes(b)))
                .then_with(|| a.cmp(&b))
        });
        children
    }

    /// The stored (WTF-8) form of a name.
    pub(crate) fn name_bytes(&self, id: NodeId) -> &[u8] {
        match self.node(id) {
            Some(node) => self.stored_name(id.0 as usize, node),
            None => &[],
        }
    }

    /// The stored name of `node`, which is at `index`.
    fn stored_name(&self, index: usize, node: &Node) -> &[u8] {
        if index == 0 {
            return &self.root_name;
        }
        let start = node.name_offset as usize;
        start
            .checked_add(usize::from(node.name_len))
            .and_then(|end| self.names.get(start..end))
            .unwrap_or_default()
    }

    /// The exact name in UTF-16.
    pub fn name_wide(&self, id: NodeId) -> Vec<u16> {
        decode_wtf8(self.name_bytes(id))
    }

    /// A readable form of the name.
    pub fn name_lossy(&self, id: NodeId) -> String {
        lossy_wtf8(self.name_bytes(id)).into_owned()
    }

    /// The node and its ancestors, root first. Empty if the node does not exist.
    pub fn ancestors(&self, id: NodeId) -> Vec<NodeId> {
        let mut ancestors = Vec::new();
        let mut current = self.node(id).map(|_| id);
        while let Some(node) = current {
            ancestors.push(node);
            current = self.parent(node);
        }
        ancestors.reverse();
        ancestors
    }

    /// The nodes whose names make up the path of `id`: its ancestors without a synthetic
    /// root.
    fn path_nodes(&self, id: NodeId) -> Vec<NodeId> {
        let mut nodes = self.ancestors(id);
        if self.joined && !nodes.is_empty() {
            nodes.remove(0);
        }
        nodes
    }

    /// The names from the root down to the node, including a synthetic root. Without the
    /// first one they are what [`find_wide`](Self::find_wide) takes.
    pub fn path_components(&self, id: NodeId) -> Vec<Vec<u16>> {
        self.ancestors(id)
            .into_iter()
            .map(|node| self.name_wide(node))
            .collect()
    }

    /// The exact Windows path, with `\` between names but not doubled after a root such as
    /// `C:\`. Empty for a node that does not exist and for a synthetic root, which is not
    /// a folder on disk.
    pub fn path_wide(&self, id: NodeId) -> Vec<u16> {
        const SEPARATOR: u16 = b'\\' as u16;
        let mut path = Vec::new();
        for node in self.path_nodes(id) {
            if path.last().is_some_and(|&last| last != SEPARATOR) {
                path.push(SEPARATOR);
            }
            path.extend(self.name_wide(node));
        }
        path
    }

    /// The node with these names below the root, which must match exactly; the root itself
    /// if there are none. In a joined tree the first name is that of a part, such as
    /// `C:\`.
    pub fn find_wide(&self, path: &[Vec<u16>]) -> Option<NodeId> {
        let mut current = self.root();
        let mut stored = Vec::new();
        for name in path {
            stored.clear();
            encode_wtf8(name, &mut stored);
            current = self
                .child_ids(current)
                .find(|&child| self.name_bytes(child) == stored)?;
        }
        Some(current)
    }

    /// The readable path. No separator is doubled after a root such as `C:\`. A synthetic
    /// root is left out, and has only its label for a path itself.
    pub fn path_lossy(&self, id: NodeId, separator: char) -> String {
        if self.joined && id == self.root() {
            return self.name_lossy(id);
        }
        let mut path = String::new();
        for node in self.path_nodes(id) {
            if !path.is_empty() && !path.ends_with(separator) {
                path.push(separator);
            }
            path.push_str(&lossy_wtf8(self.name_bytes(node)));
        }
        path
    }

    pub fn own_logical(&self, id: NodeId) -> u64 {
        self.node(id).map_or(0, |n| n.logical)
    }

    pub fn own_allocated(&self, id: NodeId) -> u64 {
        self.node(id).map_or(0, |n| n.allocated)
    }

    /// The logical size of the node and everything below it.
    pub fn total_logical(&self, id: NodeId) -> u64 {
        match self.dir(id) {
            Some(dir) => dir.total_logical,
            None => self.own_logical(id),
        }
    }

    /// The allocated size of the node and everything below it.
    pub fn total_allocated(&self, id: NodeId) -> u64 {
        match self.dir(id) {
            Some(dir) => dir.total_allocated,
            None => self.own_allocated(id),
        }
    }

    /// The number of files below the node.
    pub fn file_count(&self, id: NodeId) -> u64 {
        self.dir(id).map_or(0, |d| u64::from(d.files))
    }

    /// The number of folders below the node.
    pub fn dir_count(&self, id: NodeId) -> u64 {
        self.dir(id).map_or(0, |d| u64::from(d.dirs))
    }

    pub fn modified(&self, id: NodeId) -> u64 {
        self.node(id).map_or(0, |n| n.modified)
    }

    pub fn created(&self, id: NodeId) -> u64 {
        self.node(id).map_or(0, |n| n.created)
    }

    /// The ids of all files, in the order they were added.
    pub(crate) fn file_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        // `link_child` keeps the number of nodes within `u32`.
        (0..)
            .zip(&self.nodes)
            .filter(|(_, node)| node.dir == NONE)
            .map(|(index, _)| NodeId(index))
    }

    /// Up to `limit` files matching `filter`, largest allocated size first, then
    /// largest logical size. Keeps only `limit` candidates in memory.
    pub fn largest_files(&self, limit: usize, filter: &Filter) -> Vec<NodeId> {
        if limit == 0 {
            return Vec::new();
        }
        let matcher = filter.matcher();
        // A min-heap: the top is the weakest candidate. Older nodes win ties.
        let mut heap = BinaryHeap::with_capacity(limit.min(self.len()).saturating_add(1));
        for id in self.file_ids() {
            let key = (self.own_allocated(id), self.own_logical(id), Reverse(id.0));
            let full = heap.len() >= limit;
            let too_small = full && heap.peek().is_some_and(|Reverse(least)| key <= *least);
            if too_small || !matcher.matches(self, id) {
                continue;
            }
            heap.push(Reverse(key));
            if full {
                heap.pop();
            }
        }
        heap.into_sorted_vec()
            .into_iter()
            .map(|Reverse((_, _, Reverse(id)))| NodeId(id))
            .collect()
    }

    /// The approximate heap and inline memory used by the tree.
    pub fn memory_bytes(&self) -> usize {
        size_of::<Self>()
            + self.nodes.capacity() * size_of::<Node>()
            + self.dirs.capacity() * size_of::<Dir>()
            + self.names.capacity()
            + self.root_name.capacity()
    }

    /// Checks links, parent order (which rules out cycles), names, and that the totals
    /// and counts of every folder equal its own share plus those of its children.
    pub fn check_invariants(&self) -> Result<(), String> {
        let count = self.nodes.len();
        match self.nodes.first() {
            Some(root) if root.parent == NONE && root.dir != NONE => {}
            _ => return Err("the root is missing or malformed".to_string()),
        }

        let mut expected: Vec<Dir> = self
            .nodes
            .iter()
            .map(|n| Dir::new(n.logical, n.allocated))
            .collect();
        // Children come after their parents, so a reverse pass sees each node's
        // subtree complete before adding it to the parent.
        for (index, node) in self.nodes.iter().enumerate().rev() {
            let Some(own) = expected.get(index).cloned() else {
                return Err(format!("node {index}: out of range"));
            };
            let name_end = (node.name_offset as usize).checked_add(usize::from(node.name_len));
            if name_end.is_none_or(|end| end > self.names.len()) {
                return Err(format!("node {index}: name outside the buffer"));
            }
            let is_dir = node.dir != NONE;
            if is_dir {
                let Some(dir) = self.dirs.get(node.dir as usize) else {
                    return Err(format!("node {index}: bad folder record"));
                };
                if (dir.total_logical, dir.total_allocated, dir.files, dir.dirs)
                    != (own.total_logical, own.total_allocated, own.files, own.dirs)
                {
                    return Err(format!("node {index}: totals do not match its children"));
                }
            }
            if index == 0 {
                continue;
            }
            let parent = node.parent as usize;
            let parent_is_dir = self.nodes.get(parent).is_some_and(|p| p.dir != NONE);
            if parent >= index || !parent_is_dir {
                return Err(format!("node {index}: bad parent"));
            }
            if let Some(sum) = expected.get_mut(parent) {
                sum.total_logical = sum.total_logical.saturating_add(own.total_logical);
                sum.total_allocated = sum.total_allocated.saturating_add(own.total_allocated);
                sum.files = sum.files.saturating_add(own.files + u32::from(!is_dir));
                sum.dirs = sum.dirs.saturating_add(own.dirs + u32::from(is_dir));
            }
        }

        let mut linked = 0usize;
        for (index, node) in self.nodes.iter().enumerate() {
            let Some(dir) = self.dirs.get(node.dir as usize) else {
                continue;
            };
            let mut current = dir.first_child;
            let mut last = NONE;
            while current != NONE {
                let Some(child) = self.nodes.get(current as usize) else {
                    return Err(format!("node {index}: child link out of range"));
                };
                // Increasing sibling indices also rule out a looping list.
                if child.parent as usize != index || (last != NONE && current <= last) {
                    return Err(format!("node {index}: bad child list"));
                }
                linked += 1;
                last = current;
                current = child.next_sibling;
            }
            if dir.last_child != last {
                return Err(format!("node {index}: wrong last child"));
            }
        }
        if linked != count - 1 {
            return Err(format!("{linked} of {count} nodes are linked"));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
