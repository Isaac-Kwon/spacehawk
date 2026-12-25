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
        }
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
    fn link_child(&mut self, parent: NodeId, node: &NewNode<'_>) -> Result<NodeId, ModelError> {
        let parent_dir = self.node(parent).ok_or(ModelError::BadNode)?.dir;
        let last_child = self
            .dirs
            .get(parent_dir as usize)
            .ok_or(ModelError::NotADirectory)?
            .last_child;
        let id = u32::try_from(self.nodes.len())
            .ok()
            .filter(|&id| id != NONE)
            .ok_or(ModelError::TooManyNodes)?;
        let (name_offset, name_len) = self.push_name(node.name)?;

        let dir = match node.kind {
            NodeKind::File => NONE,
            NodeKind::Dir => {
                // There are never more folders than nodes, so this fits.
                let index = u32::try_from(self.dirs.len()).map_err(|_| ModelError::TooManyNodes)?;
                self.dirs.push(Dir::new(node.logical, node.allocated));
                index
            }
        };
        self.nodes.push(Node {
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
        });
        if let Some(previous) = self.nodes.get_mut(last_child as usize) {
            previous.next_sibling = id;
        }
        if let Some(record) = self.dirs.get_mut(parent_dir as usize) {
            if record.first_child == NONE {
                record.first_child = id;
            }
            record.last_child = id;
        }
        Ok(NodeId(id))
    }

    /// Appends a name to the shared buffer and returns its offset and length.
    fn push_name(&mut self, name: &[u16]) -> Result<(u32, u16), ModelError> {
        // Each unit takes at least one byte, so this bounds the work below.
        if name.len() > usize::from(u16::MAX) {
            return Err(ModelError::NameTooLong);
        }
        let start = self.names.len();
        encode_wtf8(name, &mut self.names);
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
                dir.total_logical = dir.total_logical.saturating_add(logical);
                dir.total_allocated = dir.total_allocated.saturating_add(allocated);
                dir.files = dir.files.saturating_add(files);
                dir.dirs = dir.dirs.saturating_add(dirs);
            }
        }
    }

    /// Adds flags to a node.
    pub fn set_flags(&mut self, id: NodeId, flags: NodeFlags) {
        if let Some(node) = self.nodes.get_mut(id.0 as usize) {
            node.flags = node.flags.union(flags);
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
        let mut children = Vec::new();
        let mut current = self.dir(id).map_or(NONE, |d| d.first_child);
        while let Some(node) = self.nodes.get(current as usize) {
            children.push(NodeId(current));
            current = node.next_sibling;
        }
        children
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
        if id.0 == 0 {
            return &self.root_name;
        }
        let Some(node) = self.node(id) else {
            return &[];
        };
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

    /// The node and its ancestors, root first.
    fn lineage(&self, id: NodeId) -> Vec<NodeId> {
        let mut lineage = Vec::new();
        let mut current = self.node(id).map(|_| id);
        while let Some(node) = current {
            lineage.push(node);
            current = self.parent(node);
        }
        lineage.reverse();
        lineage
    }

    /// The names from the root down to the node.
    pub fn path_components(&self, id: NodeId) -> Vec<Vec<u16>> {
        self.lineage(id)
            .into_iter()
            .map(|node| self.name_wide(node))
            .collect()
    }

    /// The readable path. No separator is doubled after a root such as `C:\`.
    pub fn path_lossy(&self, id: NodeId, separator: char) -> String {
        let mut path = String::new();
        for node in self.lineage(id) {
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
