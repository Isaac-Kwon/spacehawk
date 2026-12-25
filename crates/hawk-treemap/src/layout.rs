//! Squarified layout.

use std::cmp::Reverse;

/// An axis-aligned rectangle in pixels. `x`, `y` is the top left corner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

impl Rect {
    /// Whether the point is inside. Left and top edges belong to the rectangle, right and
    /// bottom edges do not.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }
}

/// The tree that is laid out.
pub trait TreeSource {
    /// Handle of one node.
    type Id: Copy;

    /// Appends the children of `id` to `out`. [`layout`] passes an empty vector.
    fn children(&self, id: Self::Id, out: &mut Vec<Self::Id>);

    /// Size of the node, including its whole subtree.
    fn size(&self, id: Self::Id) -> u64;

    /// True if the node is never subdivided.
    fn is_leaf(&self, id: Self::Id) -> bool;
}

/// Settings of [`layout`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutOptions {
    /// Siblings whose area is below `min_side * min_side` pixels are merged into one cell,
    /// and a directory whose inner width or height is below `min_side` is not subdivided.
    /// Negative or non-finite values count as 0.
    pub min_side: f32,
    /// Largest depth of an item; the root has depth 0. Depths are also limited to
    /// `u16::MAX`.
    pub max_depth: u32,
    /// Frame in pixels left free inside each subdivided directory. Negative or non-finite
    /// values count as 0.
    pub padding: f32,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            min_side: 2.0,
            max_depth: 64,
            padding: 0.0,
        }
    }
}

/// One cell of the treemap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item<Id> {
    /// The node shown. For a merged cell this is the largest of the merged siblings.
    pub id: Id,
    /// The size shown; for a merged cell the sum of the merged siblings.
    pub size: u64,
    /// Where the cell is.
    pub rect: Rect,
    /// Distance from the root.
    pub depth: u16,
    /// True if no other items lie inside this cell. This includes files, merged cells and
    /// directories that were not subdivided.
    pub leaf: bool,
    /// How many siblings were merged into this cell, 0 = none.
    pub merged: u32,
    /// Index of the item that contains this one; the root names itself.
    pub parent: u32,
}

/// A rectangle given by its edges, in `f64` so that rounding errors stay small.
#[derive(Clone, Copy)]
pub(crate) struct Edges {
    pub(crate) x0: f64,
    pub(crate) y0: f64,
    pub(crate) x1: f64,
    pub(crate) y1: f64,
}

impl Edges {
    fn to_rect(self) -> Rect {
        let (x, y) = (self.x0 as f32, self.y0 as f32);
        Rect {
            x,
            y,
            w: (self.x1 as f32 - x).max(0.0),
            h: (self.y1 as f32 - y).max(0.0),
        }
    }

    /// The area inside `rect` after removing `padding` on every side.
    pub(crate) fn inner(rect: Rect, padding: f64) -> Edges {
        let (x, y) = (f64::from(rect.x), f64::from(rect.y));
        Edges {
            x0: x + padding,
            y0: y + padding,
            x1: x + f64::from(rect.w) - padding,
            y1: y + f64::from(rect.h) - padding,
        }
    }

    /// Whether a directory with this area inside is subdivided.
    pub(crate) fn has_room(self, min_side: f64) -> bool {
        let (width, height) = (self.x1 - self.x0, self.y1 - self.y0);
        width > 0.0 && height > 0.0 && width >= min_side && height >= min_side
    }
}

/// One child waiting to be placed.
struct Entry<Id> {
    id: Id,
    size: u64,
    merged: u32,
}

fn non_negative(value: f32) -> f64 {
    if value.is_finite() && value > 0.0 {
        f64::from(value)
    } else {
        0.0
    }
}

/// Lays out the subtree of `root` in `bounds`.
///
/// Items are returned in breadth-first order, so a directory always comes before its
/// contents. Children are placed largest first and fill their directory in proportion to
/// their sizes. Zero-size nodes are skipped. The result is empty if the bounds have no
/// finite positive area or the root has size 0.
pub fn layout<S: TreeSource>(
    source: &S,
    root: S::Id,
    bounds: Rect,
    options: &LayoutOptions,
) -> Vec<Item<S::Id>> {
    layout_until(source, root, bounds, options, &|| false).unwrap_or_default()
}

/// Items handled between two looks at the cancel flag.
const CANCEL_STEP: usize = 256;

/// Like [`layout`], but gives up with `None` soon after `cancelled` returns true.
pub fn layout_until<S: TreeSource>(
    source: &S,
    root: S::Id,
    bounds: Rect,
    options: &LayoutOptions,
    cancelled: &dyn Fn() -> bool,
) -> Option<Vec<Item<S::Id>>> {
    let padding = non_negative(options.padding);
    let inner = |rect, _| Edges::inner(rect, padding);
    layout_inside(source, root, bounds, options, &inner, cancelled)
}

/// Like [`layout_until`], but `inner` says which part of a directory with the given
/// rectangle and depth its contents may fill; `options.padding` is not used.
pub(crate) fn layout_inside<S: TreeSource>(
    source: &S,
    root: S::Id,
    bounds: Rect,
    options: &LayoutOptions,
    inner: &dyn Fn(Rect, u16) -> Edges,
    cancelled: &dyn Fn() -> bool,
) -> Option<Vec<Item<S::Id>>> {
    let mut items = Vec::new();
    let finite = [
        bounds.x,
        bounds.y,
        bounds.w,
        bounds.h,
        bounds.x + bounds.w,
        bounds.y + bounds.h,
    ]
    .iter()
    .all(|v| v.is_finite());
    if !finite || bounds.w <= 0.0 || bounds.h <= 0.0 || source.size(root) == 0 {
        return Some(items);
    }
    items.push(Item {
        id: root,
        size: source.size(root),
        rect: bounds,
        depth: 0,
        leaf: true,
        merged: 0,
        parent: 0,
    });

    let min_side = non_negative(options.min_side);
    let mut children: Vec<S::Id> = Vec::new();
    let mut entries: Vec<Entry<S::Id>> = Vec::new();

    // `items` doubles as the work queue.
    let mut next = 0;
    while let Some(&item) = items.get(next) {
        let index = next;
        next += 1;
        if index.is_multiple_of(CANCEL_STEP) && cancelled() {
            return None;
        }
        if item.merged != 0 || u32::from(item.depth) >= options.max_depth || source.is_leaf(item.id)
        {
            continue;
        }
        let Some(depth) = item.depth.checked_add(1) else {
            continue;
        };
        let area = inner(item.rect, item.depth);
        if !area.has_room(min_side) {
            continue;
        }
        let (width, height) = (area.x1 - area.x0, area.y1 - area.y0);

        children.clear();
        source.children(item.id, &mut children);
        entries.clear();
        entries.extend(children.iter().filter_map(|&id| {
            let size = source.size(id);
            (size > 0).then_some(Entry {
                id,
                size,
                merged: 0,
            })
        }));
        if entries.is_empty() {
            continue;
        }
        // Stable, so equal sizes keep the order of the source.
        entries.sort_by_key(|e| Reverse(e.size));

        let total: u128 = entries.iter().map(|e| u128::from(e.size)).sum();
        let scale = width * height / total as f64;
        merge_small(&mut entries, scale, min_side * min_side);

        if let Some(parent) = items.get_mut(index) {
            parent.leaf = false;
        }
        // There is about one item per pixel at most, so the index always fits.
        let parent = u32::try_from(index).unwrap_or(u32::MAX);
        squarify(&entries, scale, area, (depth, parent), &mut items);
    }
    Some(items)
}

/// Replaces the entries that are smaller than `min_area` by one entry, if there are at
/// least two. `entries` is sorted by size, largest first, and stays sorted.
fn merge_small<Id: Copy>(entries: &mut Vec<Entry<Id>>, scale: f64, min_area: f64) {
    let first = entries.partition_point(|e| e.size as f64 * scale >= min_area);
    let Some(small) = entries.get(first..) else {
        return;
    };
    let (Some(largest), true) = (small.first(), small.len() >= 2) else {
        return;
    };
    let sum: u128 = small.iter().map(|e| u128::from(e.size)).sum();
    let cell = Entry {
        id: largest.id,
        size: u64::try_from(sum).unwrap_or(u64::MAX),
        merged: u32::try_from(small.len()).unwrap_or(u32::MAX),
    };
    entries.truncate(first);
    let position = entries.partition_point(|e| e.size >= cell.size);
    entries.insert(position, cell);
}

/// Worst aspect ratio of a row with total area `sum`, whose largest and smallest members
/// are `max` and `min`, laid along a side of length `side`.
fn worst(sum: f64, max: f64, min: f64, side: f64) -> f64 {
    let side2 = side * side;
    let sum2 = sum * sum;
    (side2 * max / sum2).max(sum2 / (side2 * min))
}

/// Places `entries` (largest first) in `free`, row by row.
fn squarify<Id: Copy>(
    entries: &[Entry<Id>],
    scale: f64,
    mut free: Edges,
    (depth, parent): (u16, u32),
    items: &mut Vec<Item<Id>>,
) {
    let mut rest = entries;
    while let Some(head) = rest.first() {
        let width = (free.x1 - free.x0).max(0.0);
        let height = (free.y1 - free.y0).max(0.0);
        let side = width.min(height);

        // Grow the row while its worst aspect ratio does not get worse.
        let max = head.size as f64 * scale;
        let mut sum = max;
        let mut count = 1;
        let mut ratio = worst(sum, max, max, side);
        for (position, entry) in rest.iter().enumerate().skip(1) {
            let area = entry.size as f64 * scale;
            let candidate = worst(sum + area, max, area, side);
            if candidate > ratio {
                break;
            }
            ratio = candidate;
            sum += area;
            count = position + 1;
        }
        let (row, tail) = rest.split_at(count);
        rest = tail;

        // A wide area gets a column at its left, a tall one a row at its top. The last
        // row takes all that is left so that rounding leaves no gap.
        let column = width >= height;
        let thickness = if side > 0.0 { sum / side } else { 0.0 };
        let (start, end, limit) = if column {
            (free.y0, free.y1, free.x1)
        } else {
            (free.x0, free.x1, free.y1)
        };
        let near = if column { free.x0 } else { free.y0 };
        let far = if rest.is_empty() {
            limit
        } else {
            (near + thickness).min(limit)
        };

        let mut used = 0.0;
        let mut from = start;
        for (position, entry) in row.iter().enumerate() {
            used += entry.size as f64 * scale;
            let to = if position + 1 == row.len() {
                end
            } else {
                (start + (end - start) * (used / sum)).clamp(from, end.max(from))
            };
            let cell = if column {
                Edges {
                    x0: near,
                    y0: from,
                    x1: far,
                    y1: to,
                }
            } else {
                Edges {
                    x0: from,
                    y0: near,
                    x1: to,
                    y1: far,
                }
            };
            items.push(Item {
                id: entry.id,
                size: entry.size,
                rect: cell.to_rect(),
                depth,
                leaf: true,
                merged: entry.merged,
                parent,
            });
            from = to;
        }

        if column {
            free.x0 = far;
        } else {
            free.y0 = far;
        }
    }
}

/// Index of the deepest item that contains the point. Looks at every item; use
/// [`HitIndex`](crate::HitIndex) for repeated tests.
pub fn hit_test<Id: Copy>(items: &[Item<Id>], x: f32, y: f32) -> Option<usize> {
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.rect.contains(x, y))
        .max_by_key(|(_, item)| item.depth)
        .map(|(index, _)| index)
}
