//! Fast hit tests.

use crate::layout::{Item, Rect};

/// Side of a bucket in pixels to start with, and the most buckets allowed.
const BUCKET: f64 = 32.0;
const MAX_BUCKETS: usize = 1 << 16;

/// A grid of buckets over a layout. Each bucket lists the items that touch it, so a hit
/// test looks at a few items instead of all.
#[derive(Clone, Debug)]
pub struct HitIndex {
    grid: Grid,
    /// `entries[starts[b]..starts[b + 1]]` are the items of bucket `b`, in item order.
    starts: Vec<usize>,
    entries: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
struct Grid {
    x: f64,
    y: f64,
    side: f64,
    columns: usize,
    rows: usize,
}

impl Grid {
    fn new(bounds: Rect, side: f64) -> Grid {
        let count = |length: f32| ((f64::from(length) / side).ceil() as usize).max(1);
        Grid {
            x: f64::from(bounds.x),
            y: f64::from(bounds.y),
            side,
            columns: count(bounds.w),
            rows: count(bounds.h),
        }
    }

    /// Column and row of a point. Both grow with the coordinate and are clamped, so every
    /// point of a rectangle falls between the buckets of its corners.
    fn bucket(&self, x: f32, y: f32) -> (usize, usize) {
        let place = |value: f32, origin: f64, count: usize| {
            // The cast turns negative values and NaN into 0.
            (((f64::from(value) - origin) / self.side) as usize).min(count - 1)
        };
        (place(x, self.x, self.columns), place(y, self.y, self.rows))
    }

    /// The buckets a rectangle touches.
    fn cover(&self, r: Rect) -> impl Iterator<Item = usize> + use<> {
        let (left, top) = self.bucket(r.x, r.y);
        let (right, bottom) = self.bucket(r.x + r.w, r.y + r.h);
        let columns = self.columns;
        (top..=bottom).flat_map(move |row| (left..=right).map(move |column| row * columns + column))
    }

    fn cover_len(&self, r: Rect) -> usize {
        let (left, top) = self.bucket(r.x, r.y);
        let (right, bottom) = self.bucket(r.x + r.w, r.y + r.h);
        (right - left + 1) * (bottom - top + 1)
    }
}

impl HitIndex {
    /// Builds the index of the output of [`layout`](crate::layout()).
    pub fn new<Id>(items: &[Item<Id>]) -> HitIndex {
        let bounds = items.first().map(|root| root.rect).unwrap_or_default();
        let limit = items.len().saturating_mul(4).saturating_add(1 << 18);
        let mut side = BUCKET;
        // Doubling the side always ends: one bucket holds each item once.
        let grid = loop {
            let grid = Grid::new(bounds, side);
            let buckets = grid.columns.saturating_mul(grid.rows);
            if buckets == 1 || (buckets <= MAX_BUCKETS && fits(&grid, items, limit)) {
                break grid;
            }
            side *= 2.0;
        };

        // Count, turn the counts into start positions, then fill.
        let mut starts = vec![0usize; grid.columns * grid.rows + 1];
        for item in items {
            for bucket in grid.cover(item.rect) {
                if let Some(count) = starts.get_mut(bucket + 1) {
                    *count += 1;
                }
            }
        }
        let mut total = 0;
        for start in &mut starts {
            total += *start;
            *start = total;
        }
        let mut next = starts.clone();
        let mut entries = vec![0u32; total];
        // Layouts have far fewer than 2^32 items.
        for (index, item) in (0u32..).zip(items) {
            for bucket in grid.cover(item.rect) {
                if let Some(position) = next.get_mut(bucket) {
                    if let Some(entry) = entries.get_mut(*position) {
                        *entry = index;
                    }
                    *position += 1;
                }
            }
        }
        HitIndex {
            grid,
            starts,
            entries,
        }
    }

    /// The same result as [`hit_test`](crate::hit_test) for the items the index was built
    /// from.
    pub fn hit<Id>(&self, items: &[Item<Id>], x: f32, y: f32) -> Option<usize> {
        let (column, row) = self.grid.bucket(x, y);
        let bucket = row * self.grid.columns + column;
        let range = *self.starts.get(bucket)?..*self.starts.get(bucket + 1)?;
        self.entries
            .get(range)?
            .iter()
            .filter_map(|&index| Some((index as usize, items.get(index as usize)?)))
            .filter(|(_, item)| item.rect.contains(x, y))
            .max_by_key(|(_, item)| item.depth)
            .map(|(index, _)| index)
    }
}

/// Whether the buckets of `grid` hold at most `limit` entries together.
fn fits<Id>(grid: &Grid, items: &[Item<Id>], limit: usize) -> bool {
    let mut left = limit;
    items.iter().all(|item| {
        let needed = grid.cover_len(item.rect);
        let enough = needed <= left;
        left = left.saturating_sub(needed);
        enough
    })
}
