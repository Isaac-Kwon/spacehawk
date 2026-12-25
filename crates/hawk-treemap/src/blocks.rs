//! The folder block view: folders are closed blocks that are opened one by one.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::sync::Arc;

use hawk_model::{NodeId, NodeKind, Tree};

use crate::layout::{Edges, Rect};
use crate::map::{Tile, Treemap};

/// Folder block view: only the zoomed folder and the folders in `open` are subdivided.
///
/// The lengths are physical pixels. An open folder keeps `frame` pixels free on every side
/// and `header` more at its top for its name; the zoomed folder keeps nothing free.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocks {
    /// The open folders. One inside a closed folder has no effect until that is opened.
    pub open: Arc<BTreeSet<NodeId>>,
    /// Height of the strip for the name of an open folder.
    pub header: u32,
    /// Width of the frame of an open folder.
    pub frame: u32,
    /// Smaller siblings are merged, and a folder with less space inside stays closed. At
    /// least 1.
    pub min_side: u32,
}

/// What a click on a cell of the block view does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockClick {
    /// Opens this closed folder.
    Split(NodeId),
    /// This closed folder has no room for its contents.
    TooSmall(NodeId),
    /// Closes this open folder.
    Merge(NodeId),
}

impl Blocks {
    pub(crate) fn min_side(&self) -> f32 {
        self.min_side.max(1) as f32
    }

    /// The part of a folder with this rectangle that its contents may fill.
    pub(crate) fn inner(&self, rect: Rect, framed: bool) -> Edges {
        if !framed {
            return Edges::inner(rect, 0.0);
        }
        let mut inner = Edges::inner(rect, f64::from(self.frame));
        inner.y0 += f64::from(self.header);
        inner
    }
}

/// Colour of closed folders. Bluer than the grey of merged items, and calm enough for a
/// white name in the dark theme and a black one in the light theme.
pub(crate) fn folder_color(dark: bool) -> [u8; 3] {
    if dark { [58, 96, 150] } else { [150, 190, 235] }
}

impl Treemap {
    /// What a click on a cell does in the block view. `None` for cells that cannot be opened
    /// or closed, for the zoomed folder, and in the full view.
    pub fn block_click(&self, tree: &Tree, index: usize) -> Option<BlockClick> {
        let blocks = self.options().blocks.as_ref()?;
        let item = self.items().get(index).filter(|item| item.merged == 0)?;
        let Tile::Node(node) = item.id else {
            return None;
        };
        if node == self.options().zoom || tree.kind(node) != NodeKind::Dir {
            return None;
        }
        if !item.leaf {
            return Some(BlockClick::Merge(node));
        }
        let children = tree.children(node);
        if !children.into_iter().any(|id| tree.total_allocated(id) > 0) {
            return None;
        }
        let inner = blocks.inner(item.rect, true);
        Some(if inner.has_room(f64::from(blocks.min_side())) {
            BlockClick::Split(node)
        } else {
            BlockClick::TooSmall(node)
        })
    }

    /// Whether this folder is visibly subdivided.
    pub fn is_split(&self, node: NodeId) -> bool {
        self.item_of(node).is_some_and(|item| !item.leaf)
    }

    /// The cells of the block view with room for a caption, largest first, at most `most`.
    /// Closed cells need `width` x `height` pixels, open folders only `width`, because they
    /// have their header. Merged cells get no caption. Empty in the full view.
    pub fn captions(&self, width: f32, height: f32, most: usize) -> Vec<usize> {
        if self.options().blocks.is_none() {
            return Vec::new();
        }
        let mut found: Vec<(Reverse<u64>, usize)> = self
            .items()
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.merged == 0
                    && item.rect.w >= width
                    && if item.leaf {
                        item.rect.h >= height
                    } else {
                        item.depth > 0 && item.id != Tile::Node(self.options().zoom)
                    }
            })
            .map(|(index, item)| (Reverse(item.size), index))
            .collect();
        found.sort_unstable();
        found.truncate(most);
        found.into_iter().map(|(_, index)| index).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::folder_color;
    use crate::map::FOLDER;
    use crate::vision::{VISION, distance};

    #[test]
    fn closed_folders_differ_from_merged_items_for_everyone() {
        for dark in [false, true] {
            for vision in &VISION {
                let difference = distance(folder_color(dark), FOLDER, vision);
                assert!(difference > 15.0, "dark {dark}: {difference}");
            }
        }
    }
}
