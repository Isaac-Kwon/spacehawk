//! Rasterisation into a pixel buffer.

use crate::layout::{Item, Rect};

/// Largest bitmap [`render_bgra`] produces, in bytes (256 MiB).
pub const MAX_BITMAP_BYTES: u64 = 256 * 1024 * 1024;

/// Colour of pixels not covered by a leaf cell, such as directory frames.
const BACKGROUND: [u8; 4] = [32, 32, 32, 255];

/// The pixel range `from..to` covered by a span, clipped to `0..limit`. Adjacent spans
/// share their rounded edge, so they neither overlap nor leave a gap.
fn span(start: f32, length: f32, limit: usize) -> (usize, usize) {
    // Float to integer casts saturate, and NaN becomes 0.
    let from = (start.round() as usize).min(limit);
    let to = ((start + length).round() as usize).min(limit);
    (from, to.max(from))
}

fn fill(pixels: &mut [u8], color: [u8; 4]) {
    let (whole, _) = pixels.as_chunks_mut::<4>();
    whole.fill(color);
}

/// The size of a bitmap, or `None` if a side is 0 or it exceeds [`MAX_BITMAP_BYTES`].
fn bitmap_bytes(width: u32, height: u32) -> Option<usize> {
    u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|&bytes| bytes > 0 && bytes <= MAX_BITMAP_BYTES)
        .and_then(|bytes| usize::try_from(bytes).ok())
}

/// Paints the leaf items into a `width` x `height` bitmap of premultiplied, opaque BGRA
/// pixels, row by row from the top without padding.
///
/// `color_of` returns red, green and blue. Cells of at least 3 x 3 pixels get a darker
/// border 1 pixel wide. The result is empty if either side is 0 or the bitmap would exceed
/// [`MAX_BITMAP_BYTES`].
pub fn render_bgra<Id>(
    items: &[Item<Id>],
    width: u32,
    height: u32,
    color_of: impl Fn(&Item<Id>) -> [u8; 3],
) -> Vec<u8> {
    let Some(bytes) = bitmap_bytes(width, height) else {
        return Vec::new();
    };
    let mut buffer = vec![0; bytes];
    fill(&mut buffer, BACKGROUND);

    // These fit: the whole bitmap is at most 256 MiB.
    let (width, height) = (width as usize, height as usize);
    let stride = width * 4;

    for item in items.iter().filter(|item| item.leaf) {
        let (left, right) = span(item.rect.x, item.rect.w, width);
        let (top, bottom) = span(item.rect.y, item.rect.h, height);
        if left == right || top == bottom {
            continue;
        }
        let [r, g, b] = color_of(item);
        let inside = [b, g, r, 255];
        let darken = |c: u8| (u16::from(c) * 3 / 5) as u8;
        let edge = [darken(b), darken(g), darken(r), 255];
        let bordered = right - left >= 3 && bottom - top >= 3;

        let rows = buffer.chunks_exact_mut(stride).take(bottom).skip(top);
        for (y, row) in (top..).zip(rows) {
            let Some(cell) = row.get_mut(left * 4..right * 4) else {
                continue;
            };
            if bordered && (y == top || y + 1 == bottom) {
                fill(cell, edge);
                continue;
            }
            fill(cell, inside);
            if bordered {
                if let Some(first) = cell.get_mut(..4) {
                    first.copy_from_slice(&edge);
                }
                let last = cell.len() - 4;
                if let Some(last) = cell.get_mut(last..) {
                    last.copy_from_slice(&edge);
                }
            }
        }
    }
    buffer
}

/// How [`render_shaded`] fills a cell. Colours are red, green, blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    /// Shaded as part of the cushion surface.
    Cushion([u8; 3]),
    /// One plain colour.
    Flat([u8; 3]),
    /// Diagonal stripes of two colours.
    Striped([u8; 3], [u8; 3]),
}

/// Slope coefficients of the cushion surface `x2 * x^2 + x1 * x + y2 * y^2 + y1 * y`.
#[derive(Clone, Copy, Default)]
struct Surface {
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

/// Height of the ridge of the first level, and the factor from each level to the next.
const RIDGE: f64 = 0.5;
const RIDGE_FACTOR: f64 = 0.75;
/// Ambient light; the rest up to 1 is reflected light. More than the 40 of the paper, with
/// which the shaded sides of large folders were almost black.
const AMBIENT: f32 = 96.0 / 255.0;
/// Direction of the light, (1, 2, 10) normalised.
const LIGHT: [f32; 3] = [0.097_59, 0.195_18, 0.975_9];

impl Surface {
    /// Adds a parabolic ridge that is 0 at the edges of `rect`.
    fn with_ridge(mut self, rect: Rect, height: f64) -> Surface {
        let ridge = |start: f32, length: f32| {
            let (start, length) = (f64::from(start), f64::from(length));
            let curve = 4.0 * height / length;
            (curve * (2.0 * start + length), curve)
        };
        if rect.w > 0.0 {
            let (linear, square) = ridge(rect.x, rect.w);
            self.x1 += linear;
            self.x2 -= square;
        }
        if rect.h > 0.0 {
            let (linear, square) = ridge(rect.y, rect.h);
            self.y1 += linear;
            self.y2 -= square;
        }
        self
    }
}

/// The normal of a parabola at the centre of pixel `first`, and its change per pixel.
fn normal(linear: f64, square: f64, first: usize) -> (f32, f32) {
    let start = -(2.0 * square * (first as f64 + 0.5) + linear);
    (start as f32, (-2.0 * square) as f32)
}

/// Items painted between two looks at the cancel flag.
const CANCEL_STEP: usize = 256;

/// The pixels `left..right` of row `y`.
fn row_pixels(
    buffer: &mut [u8],
    stride: usize,
    y: usize,
    (left, right): (usize, usize),
) -> &mut [[u8; 4]] {
    // `span` keeps both within the bitmap, which is at most 256 MiB.
    let start = y * stride;
    let row = buffer.get_mut(start + left * 4..start + right * 4);
    row.unwrap_or_default().as_chunks_mut::<4>().0
}

/// Paints the leaf items as a cushion treemap (van Wijk and van de Wetering, "Cushion
/// Treemaps: Visualization of Hierarchical Information", 1999): every level adds a
/// parabolic ridge across its rectangle, and the sum is lit by one distant light, so the
/// shading shows which cells belong to the same folder.
///
/// `items` must be complete output of [`layout`](crate::layout()) with its origin at 0, 0.
/// The format is that of [`render_bgra`]. Returns `None` if the bitmap would be empty or
/// larger than [`MAX_BITMAP_BYTES`], or soon after `cancelled` returns true.
pub fn render_shaded<Id>(
    items: &[Item<Id>],
    width: u32,
    height: u32,
    background: [u8; 3],
    fill_of: impl Fn(&Item<Id>) -> Fill,
    cancelled: &dyn Fn() -> bool,
) -> Option<Vec<u8>> {
    let mut buffer = vec![0; bitmap_bytes(width, height)?];
    let bgra = |[r, g, b]: [u8; 3]| [b, g, r, 255];
    fill(&mut buffer, bgra(background));
    let (width, height) = (width as usize, height as usize);
    let stride = width * 4;

    let mut surfaces: Vec<Surface> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        if index.is_multiple_of(CANCEL_STEP) && cancelled() {
            return None;
        }
        // The root has no ridge, as in the paper. Parents come before their contents.
        let surface = if item.depth == 0 {
            Surface::default()
        } else {
            let below = surfaces.get(item.parent as usize);
            let level = i32::from(item.depth) - 1;
            below
                .copied()
                .unwrap_or_default()
                .with_ridge(item.rect, RIDGE * RIDGE_FACTOR.powi(level))
        };
        surfaces.push(surface);
        if !item.leaf {
            continue;
        }
        let columns = span(item.rect.x, item.rect.w, width);
        let (top, bottom) = span(item.rect.y, item.rect.h, height);
        if columns.0 == columns.1 || top == bottom {
            continue;
        }
        match fill_of(item) {
            Fill::Flat(color) => {
                for y in top..bottom {
                    row_pixels(&mut buffer, stride, y, columns).fill(bgra(color));
                }
            }
            Fill::Striped(first, second) => {
                let (first, second) = (bgra(first), bgra(second));
                for y in top..bottom {
                    let row = row_pixels(&mut buffer, stride, y, columns);
                    for (x, pixel) in (columns.0..).zip(row) {
                        *pixel = if (x + y) % 12 < 6 { first } else { second };
                    }
                }
            }
            Fill::Cushion(color) => {
                let [r, g, b] = color.map(f32::from);
                let (nx, step_x) = normal(surface.x1, surface.x2, columns.0);
                let (ny, step_y) = normal(surface.y1, surface.y2, top);
                for (line, y) in (top..bottom).enumerate() {
                    let ny = ny + step_y * line as f32;
                    let row = row_pixels(&mut buffer, stride, y, columns);
                    for (column, pixel) in row.iter_mut().enumerate() {
                        let nx = nx + step_x * column as f32;
                        let cosine = (nx * LIGHT[0] + ny * LIGHT[1] + LIGHT[2])
                            / (nx * nx + ny * ny + 1.0).sqrt();
                        let light = AMBIENT + (1.0 - AMBIENT) * cosine.max(0.0);
                        *pixel = [(b * light) as u8, (g * light) as u8, (r * light) as u8, 255];
                    }
                }
            }
        }
    }
    Some(buffer)
}

/// Draws lines 1 pixel wide over the output of [`render_shaded`]: `gap` along the right and
/// bottom edges of leaf cells, and `line` around subdivided items except the root. Cells
/// under 3 x 3 pixels get none. `width` is that of the bitmap.
pub(crate) fn render_borders<Id>(
    buffer: &mut [u8],
    items: &[Item<Id>],
    width: u32,
    gap: [u8; 3],
    line: [u8; 3],
) {
    let width = width as usize;
    let stride = width * 4;
    let Some(height) = buffer.len().checked_div(stride) else {
        return;
    };
    let bgra = |[r, g, b]: [u8; 3]| [b, g, r, 255];
    let (gap, line) = (bgra(gap), bgra(line));
    for item in items {
        if item.depth == 0 && !item.leaf {
            continue;
        }
        let columns = span(item.rect.x, item.rect.w, width);
        let (top, bottom) = span(item.rect.y, item.rect.h, height);
        if columns.1 - columns.0 < 3 || bottom - top < 3 {
            continue;
        }
        let color = if item.leaf { gap } else { line };
        for y in top..bottom {
            let row = row_pixels(buffer, stride, y, columns);
            if y + 1 == bottom || (!item.leaf && y == top) {
                row.fill(color);
                continue;
            }
            if let Some(last) = row.last_mut() {
                *last = color;
            }
            if !item.leaf
                && let Some(first) = row.first_mut()
            {
                *first = color;
            }
        }
    }
}

/// Paints an overlay that dims everything but a selection, to be drawn over the output of
/// [`render_shaded`] of the same items and size.
///
/// `share_of` gets the index of a leaf item and says how much of it is selected, 0 to 1.
/// Cells that are at least half selected also get an outline, so that the selection does
/// not depend on brightness alone. Fails like [`render_shaded`].
pub fn render_veil<Id>(
    items: &[Item<Id>],
    width: u32,
    height: u32,
    dark: bool,
    share_of: impl Fn(usize) -> f32,
    cancelled: &dyn Fn() -> bool,
) -> Option<Vec<u8>> {
    /// Opacity of the veil over a cell that is not selected at all.
    const OPACITY: f32 = 190.0;
    let mut buffer = vec![0; bitmap_bytes(width, height)?];
    let (width, height) = (width as usize, height as usize);
    let stride = width * 4;
    let (veil, outline) = if dark { (0.0, 255) } else { (1.0, 0) };

    for (index, item) in items.iter().enumerate() {
        if index.is_multiple_of(CANCEL_STEP) && cancelled() {
            return None;
        }
        if !item.leaf {
            continue;
        }
        let columns = span(item.rect.x, item.rect.w, width);
        let (top, bottom) = span(item.rect.y, item.rect.h, height);
        if columns.0 == columns.1 {
            continue;
        }
        let share = share_of(index).clamp(0.0, 1.0);
        let alpha = OPACITY * (1.0 - share);
        // Premultiplied, so a white veil has the value of its alpha.
        let tone = (alpha * veil) as u8;
        let inside = [tone, tone, tone, alpha as u8];
        let edge = [outline, outline, outline, 255];
        let bordered = share >= 0.5 && columns.1 - columns.0 >= 5 && bottom - top >= 5;
        for y in top..bottom {
            let row = row_pixels(&mut buffer, stride, y, columns);
            if bordered && (y == top || y + 1 == bottom) {
                row.fill(edge);
                continue;
            }
            row.fill(inside);
            if bordered {
                if let Some(first) = row.first_mut() {
                    *first = edge;
                }
                if let Some(last) = row.last_mut() {
                    *last = edge;
                }
            }
        }
    }
    Some(buffer)
}
