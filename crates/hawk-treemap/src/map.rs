//! The treemap of a [`Tree`]: layout, picture, highlight and lookups in one place.

use hawk_model::{NodeId, NodeKind, Tree};

use crate::age::AgeBand;
use crate::blocks::{self, Blocks};
use crate::color::raw_extension;
use crate::layout::{Item, LayoutOptions, Rect, TreeSource, layout_inside, layout_until};
use crate::render::{Fill, render_borders, render_shaded, render_veil};
use crate::{HitIndex, extension_color, extension_of};

/// What a cell of a [`Treemap`] stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    /// The whole map, when free or unexplained space is shown next to the files.
    Root,
    /// A file or folder.
    Node(NodeId),
    /// The space a folder uses itself, such as its index.
    Own(NodeId),
    /// Free space of the volume.
    Free,
    /// Space in use that the scan does not explain.
    Unexplained,
}

/// What the colours of files mean.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorBy {
    #[default]
    Extension,
    /// How long ago a file was modified, seen from `now` (FILETIME ticks).
    Age { now: u64 },
}

/// Everything that decides how a [`Treemap`] of a given tree looks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapOptions {
    /// The folder that fills the map.
    pub zoom: NodeId,
    /// Size in physical pixels.
    pub width: u32,
    pub height: u32,
    /// Bytes shown as an extra tile; 0 = no tile.
    pub free: u64,
    /// Bytes shown as an extra tile; 0 = no tile.
    pub unexplained: u64,
    /// Colours for a dark theme.
    pub dark: bool,
    /// What the colours of files mean.
    pub color: ColorBy,
    /// Shows folders as closed blocks; `None` subdivides everything.
    pub blocks: Option<Blocks>,
}

/// Presents a [`Tree`] to [`layout`](crate::layout()).
#[derive(Clone, Copy, Debug)]
pub struct ModelSource<'a> {
    tree: &'a Tree,
    zoom: NodeId,
    free: u64,
    unexplained: u64,
    blocks: Option<&'a Blocks>,
}

impl<'a> ModelSource<'a> {
    pub fn new(tree: &'a Tree, options: &'a MapOptions) -> Self {
        Self {
            tree,
            zoom: options.zoom,
            free: options.free,
            unexplained: options.unexplained,
            blocks: options.blocks.as_ref(),
        }
    }

    /// The tile to start the layout with.
    pub fn root(&self) -> Tile {
        if self.free == 0 && self.unexplained == 0 {
            Tile::Node(self.zoom)
        } else {
            Tile::Root
        }
    }
}

impl TreeSource for ModelSource<'_> {
    type Id = Tile;

    fn children(&self, id: Tile, out: &mut Vec<Tile>) {
        match id {
            Tile::Root => out.extend([Tile::Node(self.zoom), Tile::Free, Tile::Unexplained]),
            Tile::Node(node) => {
                out.extend(self.tree.children(node).into_iter().map(Tile::Node));
                // Without this tile the children would look larger than they are.
                if self.tree.own_allocated(node) > 0 {
                    out.push(Tile::Own(node));
                }
            }
            Tile::Own(_) | Tile::Free | Tile::Unexplained => {}
        }
    }

    fn size(&self, id: Tile) -> u64 {
        match id {
            Tile::Root => self
                .tree
                .total_allocated(self.zoom)
                .saturating_add(self.free)
                .saturating_add(self.unexplained),
            Tile::Node(node) => self.tree.total_allocated(node),
            Tile::Own(node) => self.tree.own_allocated(node),
            Tile::Free => self.free,
            Tile::Unexplained => self.unexplained,
        }
    }

    fn is_leaf(&self, id: Tile) -> bool {
        match id {
            Tile::Root => false,
            Tile::Node(node) => {
                self.tree.kind(node) == NodeKind::File
                    || self
                        .blocks
                        .is_some_and(|blocks| node != self.zoom && !blocks.open.contains(&node))
            }
            Tile::Own(_) | Tile::Free | Tile::Unexplained => true,
        }
    }
}

/// Colour of folders that are too small to subdivide, of merged small items and of the
/// space folders use themselves.
pub(crate) const FOLDER: [u8; 3] = [120, 120, 120];
/// Nodes handled between two looks at the cancel flag.
const CANCEL_STEP: u32 = 4096;

/// A finished layout with its lookup tables. The areas of all cells are proportional to
/// their allocated sizes. Siblings smaller than one pixel are merged into one cell, and
/// items of size 0 do not appear.
///
/// The methods that take a [`Tree`] expect the one the map was built from.
#[derive(Clone, Debug)]
pub struct Treemap {
    options: MapOptions,
    items: Vec<Item<Tile>>,
    hits: HitIndex,
    /// Laid out nodes with their item, sorted by node.
    nodes: Vec<(NodeId, u32)>,
}

impl Treemap {
    /// Computes the layout. Slow for large trees, so not for the UI thread. Returns `None`
    /// soon after `cancelled` returns true.
    pub fn build(
        tree: &Tree,
        options: MapOptions,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Treemap> {
        let source = ModelSource::new(tree, &options);
        let bounds = Rect {
            x: 0.0,
            y: 0.0,
            w: options.width as f32,
            h: options.height as f32,
        };
        let items = match &options.blocks {
            None => {
                let layout = LayoutOptions {
                    min_side: 1.0,
                    ..LayoutOptions::default()
                };
                layout_until(&source, source.root(), bounds, &layout, cancelled)?
            }
            Some(blocks) => {
                let layout = LayoutOptions {
                    min_side: blocks.min_side(),
                    max_depth: u32::MAX,
                    padding: 0.0,
                };
                // The zoomed folder must open in any space, and the caller names it anyway.
                let whole = if source.root() == Tile::Root { 1 } else { 0 };
                let inner = |rect, depth| blocks.inner(rect, depth > whole);
                layout_inside(&source, source.root(), bounds, &layout, &inner, cancelled)?
            }
        };
        let mut nodes: Vec<(NodeId, u32)> = (0u32..)
            .zip(&items)
            .filter_map(|(index, item)| match item.id {
                Tile::Node(node) => Some((node, index)),
                _ => None,
            })
            .collect();
        nodes.sort_unstable();
        if cancelled() {
            return None;
        }
        let hits = HitIndex::new(&items);
        Some(Treemap {
            options,
            items,
            hits,
            nodes,
        })
    }

    pub fn options(&self) -> &MapOptions {
        &self.options
    }

    /// All cells, folders before their contents. Empty if there is nothing to show.
    pub fn items(&self) -> &[Item<Tile>] {
        &self.items
    }

    /// Index of the cell at a pixel position.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.hits.hit(&self.items, x, y)
    }

    /// The node that stands for a cell: for merged small items their folder, for free and
    /// unexplained space none.
    pub fn node_of(&self, index: usize) -> Option<NodeId> {
        let item = self.items.get(index)?;
        let shown = if item.merged == 0 {
            item
        } else {
            self.items.get(item.parent as usize)?
        };
        match shown.id {
            Tile::Node(node) | Tile::Own(node) => Some(node),
            Tile::Root => Some(self.options.zoom),
            Tile::Free | Tile::Unexplained => None,
        }
    }

    /// The cell of a node, if it has one of its own.
    pub(crate) fn item_of(&self, node: NodeId) -> Option<&Item<Tile>> {
        let position = self.nodes.binary_search_by_key(&node, |entry| entry.0);
        let (_, index) = self.nodes.get(position.ok()?)?;
        self.items.get(*index as usize)
    }

    /// Where a node is. If it has no cell of its own (merged, empty, or inside a folder too
    /// small to subdivide), this is the cell of its nearest ancestor that has one. `None`
    /// if the node is outside the zoomed folder.
    pub fn locate(&self, tree: &Tree, node: NodeId) -> Option<Rect> {
        let mut current = Some(node);
        while let Some(node) = current {
            if let Ok(position) = self.nodes.binary_search_by_key(&node, |entry| entry.0) {
                let (_, index) = self.nodes.get(position)?;
                return self.items.get(*index as usize).map(|item| item.rect);
            }
            current = tree.parent(node);
        }
        None
    }

    /// Paints the map as opaque BGRA pixels, see [`render_shaded`].
    pub fn render(&self, tree: &Tree, cancelled: &dyn Fn() -> bool) -> Option<Vec<u8>> {
        let tone = |dark: u8, light: u8| [if self.options.dark { dark } else { light }; 3];
        let fill_of = |item: &Item<Tile>| match item.id {
            _ if item.merged > 0 => Fill::Cushion(FOLDER),
            Tile::Node(node) if tree.kind(node) == NodeKind::File => {
                Fill::Cushion(match self.options.color {
                    ColorBy::Extension => extension_color(raw_extension(&tree.name_lossy(node))),
                    ColorBy::Age { now } => AgeBand::of(tree.modified(node), now).color(),
                })
            }
            Tile::Node(_) if self.options.blocks.is_some() => {
                Fill::Cushion(blocks::folder_color(self.options.dark))
            }
            Tile::Root | Tile::Node(_) | Tile::Own(_) => Fill::Cushion(FOLDER),
            Tile::Free => Fill::Flat(tone(52, 226)),
            Tile::Unexplained => Fill::Striped(tone(70, 208), tone(96, 180)),
        };
        let mut pixels = render_shaded(
            &self.items,
            self.options.width,
            self.options.height,
            tone(32, 243),
            fill_of,
            cancelled,
        )?;
        if self.options.blocks.is_some() {
            // Between blocks the background, around open folders a line.
            let (gap, line) = (tone(32, 243), tone(150, 110));
            render_borders(&mut pixels, &self.items, self.options.width, gap, line);
        }
        Some(pixels)
    }

    /// Paints an overlay for [`Treemap::render`] that dims everything except the files with
    /// this extension, in the form of `ExtensionStat::extension`. Merged cells and small
    /// folders are dimmed according to the share of such files inside them. Needs no new
    /// layout, but reads all names, so it is not for the UI thread either.
    pub fn highlight(
        &self,
        tree: &Tree,
        extension: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Vec<u8>> {
        let wanted: String = extension.chars().flat_map(char::to_lowercase).collect();
        self.highlight_where(tree, &|extension| extension == wanted, cancelled)
    }

    /// Like [`Treemap::highlight`], for all files whose extension is `wanted`. It is asked with
    /// extensions in the form of `ExtensionStat::extension`.
    pub fn highlight_where(
        &self,
        tree: &Tree,
        wanted: &dyn Fn(&str) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Vec<u8>> {
        let shares = self.shares(tree, wanted, cancelled)?;
        render_veil(
            &self.items,
            self.options.width,
            self.options.height,
            self.options.dark,
            |index| shares.get(index).copied().unwrap_or_default(),
            cancelled,
        )
    }

    /// For every item, the part of its size that belongs to files with a wanted extension.
    fn shares(
        &self,
        tree: &Tree,
        wanted: &dyn Fn(&str) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Vec<f32>> {
        let matching = matching_bytes(tree, wanted, cancelled)?;
        let bytes_of = |id: Tile| match id {
            Tile::Node(node) => matching.get(node.0 as usize).copied().unwrap_or_default(),
            Tile::Root => matching
                .get(self.options.zoom.0 as usize)
                .copied()
                .unwrap_or_default(),
            Tile::Own(_) | Tile::Free | Tile::Unexplained => 0,
        };
        // A merged cell holds what is left of its folder after all cells of single items.
        let mut single = vec![0u64; self.items.len()];
        for item in self.items.iter().skip(1).filter(|item| item.merged == 0) {
            if let Some(sum) = single.get_mut(item.parent as usize) {
                *sum = sum.saturating_add(bytes_of(item.id));
            }
        }
        let share = |item: &Item<Tile>| {
            let bytes = if item.merged == 0 {
                bytes_of(item.id)
            } else {
                let parent = item.parent as usize;
                let whole = self
                    .items
                    .get(parent)
                    .map_or(0, |folder| bytes_of(folder.id));
                whole.saturating_sub(single.get(parent).copied().unwrap_or_default())
            };
            (bytes as f64 / item.size.max(1) as f64) as f32
        };
        Some(self.items.iter().map(share).collect())
    }
}

/// Allocated bytes of the files with a wanted extension in the subtree of every node.
fn matching_bytes(
    tree: &Tree,
    wanted: &dyn Fn(&str) -> bool,
    cancelled: &dyn Fn() -> bool,
) -> Option<Vec<u64>> {
    let mut bytes = vec![0u64; tree.len()];
    let count = u32::try_from(tree.len()).unwrap_or(u32::MAX);
    // Parents have smaller ids than their children, so each sum is complete when read.
    for id in (0..count).rev().map(NodeId) {
        if id.0.is_multiple_of(CANCEL_STEP) && cancelled() {
            return None;
        }
        if tree.kind(id) == NodeKind::File
            && tree.own_allocated(id) > 0
            && wanted(&extension_of(&tree.name_lossy(id)))
            && let Some(own) = bytes.get_mut(id.0 as usize)
        {
            *own = tree.own_allocated(id);
        }
        let sum = bytes.get(id.0 as usize).copied().unwrap_or_default();
        if let Some(parent) = tree.parent(id)
            && let Some(total) = bytes.get_mut(parent.0 as usize)
        {
            *total = total.saturating_add(sum);
        }
    }
    Some(bytes)
}

/// The folder to zoom to when going one level from `zoom` towards `node`. `None` if `node`
/// is not below `zoom` or no folder lies on the way.
pub fn zoom_step(tree: &Tree, zoom: NodeId, node: NodeId) -> Option<NodeId> {
    let mut current = node;
    loop {
        let parent = tree.parent(current)?;
        if parent == zoom {
            return (tree.kind(current) == NodeKind::Dir).then_some(current);
        }
        current = parent;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hawk_model::names::wide;
    use hawk_model::{NewNode, NodeFlags};

    #[test]
    fn shares_of_merged_cells_and_folders() {
        let mut tree = Tree::new(&wide("root"));
        let root = tree.root();
        let mut add = |parent, name: &str, kind, allocated| {
            let node = NewNode {
                name: &wide(name),
                kind,
                flags: NodeFlags::default(),
                logical: allocated,
                allocated,
                modified: 0,
                created: 0,
                attributes: 0,
            };
            tree.add_child(parent, &node).expect("add")
        };
        let folder = add(root, "folder", NodeKind::Dir, 0);
        add(folder, "large.LOG", NodeKind::File, 1_000_000_000);
        for number in 0..10 {
            let extension = if number < 5 { "log" } else { "txt" };
            let name = format!("{number}.{extension}");
            add(folder, &name, NodeKind::File, 1000);
        }
        let options = MapOptions {
            zoom: root,
            width: 100,
            height: 100,
            free: 0,
            unexplained: 0,
            dark: true,
            color: ColorBy::default(),
            blocks: None,
        };
        let map = Treemap::build(&tree, options, &|| false).expect("not cancelled");
        let shares = map
            .shares(&tree, &|e| e == "log", &|| false)
            .expect("not cancelled");
        let merged = map
            .items()
            .iter()
            .position(|item| item.merged > 0)
            .expect("a merged cell");
        assert_eq!(map.items()[merged].merged, 10);
        assert_eq!(map.items()[merged].size, 10_000);
        assert!((shares[merged] - 0.5).abs() < 1e-6);
        assert_eq!(map.node_of(merged), Some(folder));
        let large = map
            .items()
            .iter()
            .position(|item| item.size == 1_000_000_000)
            .expect("the large file");
        assert_eq!(shares[large], 1.0);
        assert!(map.shares(&tree, &|e| e == "log", &|| true).is_none());
    }
}
