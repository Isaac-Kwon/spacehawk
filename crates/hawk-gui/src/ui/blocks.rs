//! The names in the block view of the treemap, and its measures.

use std::collections::BTreeSet;
use std::sync::Arc;

use hawk_model::{NodeId, NodeKind};
use hawk_treemap::{Blocks, Tile, Treemap};
use windows_canvas::{Brush, DrawContext, Rect, Vector2};
use windows_text::{TextFormat, TextLayout, Trimming, WordWrapping};

use super::treemap::{Picture, scaled};
use crate::app::i18n;

// All in DIPs.
/// Height of the title bar of a split folder.
const TITLE: f32 = 20.0;
const FRAME: f32 = 3.0;
/// Smaller items share one block: nobody could hit them.
const SMALLEST: f32 = 8.0;
/// The least size of a block with a name.
const NAMED_WIDTH: f32 = 44.0;
const NAMED_HEIGHT: f32 = 20.0;
/// From this height on, the size has its own line.
const TWO_LINES: f32 = 40.0;
/// Space between the edge of a plate and its text.
const PADDING: f32 = 4.0;
/// More names than this cannot be read at once, and each costs time in every frame.
const MOST: usize = 300;

/// The layout of the block view for a screen with this many pixels per DIP.
pub(super) fn options(open: &Arc<BTreeSet<NodeId>>, scale: f32) -> Blocks {
    // Float to integer casts saturate.
    let pixels = |dips: f32| ((dips * scale).round() as u32).max(1);
    Blocks {
        open: Arc::clone(open),
        header: pixels(TITLE),
        frame: pixels(FRAME),
        min_side: pixels(SMALLEST),
    }
}

/// The part of a split folder that is its title bar, in pixels of the picture.
pub(super) fn title(map: &Treemap, cell: usize) -> Option<hawk_treemap::Rect> {
    let blocks = map.options().blocks.as_ref()?;
    let item = map.items().get(cell).filter(|item| !item.leaf)?;
    let height = (blocks.frame.saturating_add(blocks.header)) as f32;
    Some(hawk_treemap::Rect {
        h: height.min(item.rect.h),
        ..item.rect
    })
}

struct Caption {
    /// Where the text begins.
    origin: Vector2,
    text: TextLayout,
    /// Behind the text; a title bar needs none.
    plate: Option<Rect>,
    clip: Rect,
}

/// The names of one picture, ready to be drawn.
pub(super) struct Captions {
    picture: Arc<Picture>,
    stretch: (f32, f32),
    all: Vec<Caption>,
}

impl Captions {
    pub(super) fn new(picture: &Arc<Picture>, stretch: (f32, f32)) -> Self {
        let font = TextFormat::new("Segoe UI", 12.0)
            .with_word_wrapping(WordWrapping::NoWrap)
            .with_trimming(Trimming::Character);
        let (map, tree) = (&picture.map, &picture.tree);
        let (sx, sy) = stretch;
        let cells = if sx > 0.0 && sy > 0.0 {
            map.captions(NAMED_WIDTH / sx, NAMED_HEIGHT / sy, MOST)
        } else {
            Vec::new()
        };
        let caption = |cell: usize| {
            let item = map.items().get(cell)?;
            // Free and unexplained space have names in both views.
            let (Tile::Node(node) | Tile::Own(node)) = item.id else {
                return None;
            };
            let name = tree.name_lossy(node);
            let size = i18n::size(item.size);
            let title = title(map, cell);
            let area = scaled(title.unwrap_or(item.rect), sx, sy);
            // The marks of an open and a closed folder in the folder list.
            let mark = match item.id {
                Tile::Node(_) if title.is_some() => "\u{25BE} ",
                Tile::Node(_) if tree.kind(node) == NodeKind::Dir => "\u{25B8} ",
                _ => "",
            };
            let break_line = title.is_none() && area.height() >= TWO_LINES;
            let gap = if break_line { "\n" } else { "  " };
            let text = format!("{mark}{name}{gap}{size}");
            let room = area.width() - 2.0 * PADDING;
            let text = TextLayout::new(&text, &font, room.max(1.0), area.height().max(1.0));
            let metrics = text.metrics();
            let plate = title.is_none().then(|| {
                let width = (metrics.width + 2.0 * PADDING).min(area.width());
                let height = (metrics.height + 2.0).min(area.height());
                Rect::from_xywh(area.left, area.top, width, height)
            });
            let top = if title.is_some() {
                ((area.height() - metrics.height) / 2.0).max(0.0)
            } else {
                1.0
            };
            Some(Caption {
                origin: Vector2::new(area.left + PADDING, area.top + top),
                text,
                plate,
                clip: area,
            })
        };
        Self {
            picture: Arc::clone(picture),
            stretch,
            all: cells.into_iter().filter_map(caption).collect(),
        }
    }

    /// Whether these are the names for this picture at this scale.
    pub(super) fn fit(&self, picture: &Arc<Picture>, stretch: (f32, f32)) -> bool {
        Arc::ptr_eq(&self.picture, picture) && self.stretch == stretch
    }

    pub(super) fn paint(&self, frame: &DrawContext<'_>, ink: &Brush, plate: &Brush) {
        for caption in &self.all {
            frame.with_clip(&caption.clip, || {
                if let Some(area) = &caption.plate {
                    frame.fill_rect(area, plate);
                }
                frame.draw_text_layout(caption.origin, &caption.text, ink);
            });
        }
    }
}
