//! Rasterisation into a pixel buffer.

use crate::layout::Item;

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
    let bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|&bytes| bytes > 0 && bytes <= MAX_BITMAP_BYTES)
        .and_then(|bytes| usize::try_from(bytes).ok());
    let Some(bytes) = bytes else {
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
