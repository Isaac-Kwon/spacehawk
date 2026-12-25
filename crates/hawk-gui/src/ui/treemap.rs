//! The treemap view.
//!
//! Layout, picture and highlight are computed on worker threads and cached. A frame only
//! draws the cached bitmaps and, over them, the selection and the tooltip. While a new
//! picture is computed, the old one stays on screen, stretched to the canvas.
//!
//! `windows-reactor` 0.101.0 reports no mouse wheel events, so zooming uses double clicks
//! and the buttons above the map.
//!
//! There are two views. The full view shows every file and zooms with a double click. The
//! block view starts with the folders of the first level; a click splits a folder in its
//! place, and a click on its title bar merges it again. See `super::blocks` for its names.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use hawk_model::{NodeId, NodeKind, Tree};
use hawk_treemap::{
    AgeBand, BlockClick, ColorBy, MAX_BITMAP_BYTES, MapOptions, Tile, Treemap, zoom_step,
};
use windows_canvas::{
    Bitmap, Canvas, ColorF, DrawContext, GpuDevice, Invalidator, Rect, Result, Vector2,
};
use windows_reactor::{
    Border, Button, Callback, Color, Component, ComponentContext, ComponentTask, Grid, GridLength,
    LocalSender, PointerCallback, PointerEventInfo, RoutedCallback, TextBlock, TextTrimming,
    TextWrapping, Thickness, VerticalAlignment, View, ViewContext,
};
use windows_text::{TextFormat, TextLayout};

use super::blocks::{self, Captions};
use crate::app::i18n::{self, Lang, Text, fill, t};
use crate::app::rows::is_ancestor;
use crate::app::types::Highlight;
use crate::app::worker::filetime;

/// What the user did in the treemap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TreemapEvent {
    Select(NodeId),
    /// Zoom into this folder. For a file directly in the zoomed folder, the file itself.
    Open(NodeId),
    /// The node under the pointer changed.
    Hover(Option<NodeId>),
    ZoomOut,
    /// Nothing is to be highlighted any more.
    ClearHighlight,
    /// A right click; comes before the context menu opens.
    Menu(NodeId),
    /// Split this folder in the block view. Valid only for the tree with this revision: under
    /// another one the id would change the wrong folder.
    Split(NodeId, u64),
    /// Merge this folder again; with the revision of the tree.
    Merge(NodeId, u64),
    MergeAll,
    /// Switch to the block view, or to the full view.
    ShowBlocks(bool),
}

#[derive(Clone)]
pub(crate) struct TreemapInput {
    pub(crate) lang: Lang,
    pub(crate) tree: Arc<Tree>,
    /// Must change whenever `tree` changes.
    pub(crate) revision: u64,
    pub(crate) zoom: NodeId,
    pub(crate) selected: Option<NodeId>,
    pub(crate) highlight: Option<Highlight>,
    /// Bytes for the free space tile. Extra tiles are shown only at the root of the tree.
    pub(crate) free: Option<u64>,
    pub(crate) unexplained: Option<u64>,
    pub(crate) dark: bool,
    /// The colours of files show their age instead of their extension.
    pub(crate) by_age: bool,
    /// The split folders of the block view; `None` for the full view.
    pub(crate) blocks: Option<Arc<BTreeSet<NodeId>>>,
    pub(crate) on_event: Callback<TreemapEvent>,
}

impl PartialEq for TreemapInput {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.tree, &other.tree)
            && self.lang == other.lang
            && self.revision == other.revision
            && self.zoom == other.zoom
            && self.selected == other.selected
            && self.highlight == other.highlight
            && self.free == other.free
            && self.unexplained == other.unexplained
            && self.dark == other.dark
            && self.by_age == other.by_age
            && self.blocks == other.blocks
            && self.on_event == other.on_event
    }
}

/// Identifies a picture: the data by its revision, everything else by the options.
#[derive(Clone, PartialEq, Eq)]
struct PictureKey {
    revision: u64,
    options: MapOptions,
}

impl PictureKey {
    /// Whether two pictures show the same folder in the same size and theme with colours
    /// of the same meaning, so that one can stand in for the other while a scan keeps
    /// changing the numbers.
    fn same_view(&self, other: &Self) -> bool {
        let (a, b) = (&self.options, &other.options);
        (a.zoom, a.width, a.height, a.dark, is_age(a))
            == (b.zoom, b.width, b.height, b.dark, is_age(b))
            // Another tree has other ids for the same split folders.
            && if self.revision == other.revision {
                a.blocks == b.blocks
            } else {
                a.blocks.is_some() == b.blocks.is_some()
            }
    }
}

fn is_age(options: &MapOptions) -> bool {
    matches!(options.color, ColorBy::Age { .. })
}

/// A finished picture with the tree it shows, whose node ids it uses.
pub(crate) struct Picture {
    key: PictureKey,
    pub(super) tree: Arc<Tree>,
    pub(super) map: Treemap,
    pixels: Vec<u8>,
}

impl Picture {
    /// Whether this folder was split since the `old` picture of the same view, but has no room
    /// for its contents.
    fn opened_in_vain(&self, old: &Picture, node: NodeId) -> bool {
        let (new, old) = (&self.key, &old.key);
        let (Some(open), Some(before)) = (&new.options.blocks, &old.options.blocks) else {
            return false;
        };
        let same = |options: &MapOptions| (options.zoom, options.width, options.height);
        new.revision == old.revision
            && same(&new.options) == same(&old.options)
            && open.open.contains(&node)
            && !before.open.contains(&node)
            && self.tree.total_allocated(node) > 0
            && !self.map.is_split(node)
    }
}

/// The overlay that dims everything but the highlighted files.
pub(crate) struct Veil {
    picture: Arc<Picture>,
    highlight: Highlight,
    pixels: Vec<u8>,
}

impl Veil {
    fn new(
        picture: &Arc<Picture>,
        highlight: &Highlight,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Self> {
        let wanted = |extension: &str| highlight.contains(extension);
        let pixels = picture
            .map
            .highlight_where(&picture.tree, &wanted, cancelled)?;
        Some(Self {
            picture: Arc::clone(picture),
            highlight: highlight.clone(),
            pixels,
        })
    }

    fn is_for(&self, picture: &Arc<Picture>, highlight: &Highlight) -> bool {
        Arc::ptr_eq(&self.picture, picture) && self.highlight == *highlight
    }
}

/// Computes a picture and, if something is highlighted, its overlay in one go, so that
/// the highlight does not flicker when the size changes.
fn compute(
    tree: Arc<Tree>,
    key: PictureKey,
    highlight: Option<&Highlight>,
    cancelled: &dyn Fn() -> bool,
) -> Option<(Arc<Picture>, Option<Arc<Veil>>)> {
    let map = Treemap::build(&tree, key.options.clone(), cancelled)?;
    let pixels = map.render(&tree, cancelled)?;
    let picture = Arc::new(Picture {
        key,
        tree,
        map,
        pixels,
    });
    let veil = match highlight {
        Some(highlight) => Some(Arc::new(Veil::new(&picture, highlight, cancelled)?)),
        None => None,
    };
    Some((picture, veil))
}

/// The size of the canvas.
#[derive(Clone, Copy, PartialEq)]
struct Surface {
    /// In DIPs.
    width: f32,
    height: f32,
    /// Physical pixels per DIP.
    scale: f32,
}

impl Surface {
    /// The size of the picture in pixels, as the canvas computes it. Only absurdly large
    /// canvases get a smaller picture, which is then stretched.
    fn pixels(&self) -> (u32, u32) {
        /// The largest bitmap side that Direct3D 11 supports.
        const MAX_SIDE: u32 = 16_384;
        let side = |dips: f32| ((dips * self.scale) as u32).clamp(1, MAX_SIDE);
        let (mut width, mut height) = (side(self.width), side(self.height));
        while u64::from(width) * u64::from(height) * 4 > MAX_BITMAP_BYTES {
            width = (width / 2).max(1);
            height = (height / 2).max(1);
        }
        (width, height)
    }
}

/// A bitmap on the GPU with the number of the device that owns it.
type Upload = Option<(u32, Bitmap)>;

fn upload<'a>(
    frame: &DrawContext<'_>,
    slot: &'a mut Upload,
    device: u32,
    pixels: &[u8],
    options: &MapOptions,
) -> Result<&'a Bitmap> {
    let current = slot.take().filter(|(owner, _)| *owner == device);
    let entry = match current {
        Some(entry) => entry,
        None => (
            device,
            frame.create_bitmap(pixels, options.width, options.height)?,
        ),
    };
    Ok(&slot.insert(entry).1)
}

/// The cell under the pointer.
struct Hover {
    cell: usize,
    /// Pointer position in DIPs when it entered the cell.
    x: f32,
    y: f32,
    text: String,
}

/// State shared by the component, the draw callback and the pointer handlers. All of them
/// run on the UI thread, and none calls another while it borrows this.
struct Shared {
    lang: Lang,
    dark: bool,
    revision: u64,
    selected: Option<NodeId>,
    surface: Option<Surface>,
    /// Counts GPU devices, so that bitmaps of a lost device are not used.
    device: u32,
    /// An error was reported and no frame has succeeded since.
    failed: bool,
    picture: Option<Arc<Picture>>,
    veil: Option<Arc<Veil>>,
    picture_upload: Upload,
    veil_upload: Upload,
    hover: Option<Hover>,
    /// The node of the last left click; a double click does not report a position.
    clicked: Option<NodeId>,
    /// When and where the last click changed a block.
    block_clicked: Option<(Instant, f64, f64)>,
    /// The names in the block view, until something they depend on changes.
    captions: Option<Captions>,
}

impl Shared {
    fn new(input: &TreemapInput) -> Self {
        Self {
            lang: input.lang,
            dark: input.dark,
            revision: input.revision,
            selected: input.selected,
            surface: None,
            device: 0,
            failed: false,
            picture: None,
            veil: None,
            picture_upload: None,
            veil_upload: None,
            hover: None,
            clicked: None,
            block_clicked: None,
            captions: None,
        }
    }

    fn set_veil(&mut self, veil: Option<Arc<Veil>>) {
        self.veil = veil;
        self.veil_upload = None;
    }

    /// The picture, if its node ids are those of the current tree.
    fn current_picture(&self) -> Option<&Arc<Picture>> {
        let picture = self.picture.as_ref()?;
        (picture.key.revision == self.revision).then_some(picture)
    }

    /// DIPs per picture pixel. An up-to-date picture is drawn pixel by pixel; an old one is
    /// stretched to the canvas.
    fn stretch(picture: &Picture, surface: Surface) -> (f32, f32) {
        let options = &picture.key.options;
        if (options.width, options.height) == surface.pixels() && surface.scale > 0.0 {
            // At the size limit this ratio would not fill the canvas.
            let ratio = 1.0 / surface.scale;
            if options.width as f32 * ratio + 1.0 >= surface.width
                && options.height as f32 * ratio + 1.0 >= surface.height
            {
                return (ratio, ratio);
            }
        }
        (
            surface.width / options.width as f32,
            surface.height / options.height as f32,
        )
    }

    /// The cell at a position in DIPs.
    fn cell_at(&self, info: &PointerEventInfo) -> Option<usize> {
        let picture = self.current_picture()?;
        let (x, y) = Self::stretch(picture, self.surface?);
        picture.map.hit(info.x as f32 / x, info.y as f32 / y)
    }

    fn node_at(&self, info: &PointerEventInfo) -> Option<NodeId> {
        let cell = self.cell_at(info)?;
        self.current_picture()?.map.node_of(cell)
    }

    /// What a left click at this position does to the blocks. The second press of a double
    /// click does nothing, or it would also split what the first one brought up; `None` then.
    fn press_block(&mut self, info: &PointerEventInfo) -> Option<Option<TreemapEvent>> {
        /// The usual time and distance of a double click.
        const AGAIN: Duration = Duration::from_millis(500);
        const NEAR: f64 = 4.0;
        let again = self.block_clicked.take().is_some_and(|(time, x, y)| {
            time.elapsed() < AGAIN && (info.x - x).abs() <= NEAR && (info.y - y).abs() <= NEAR
        });
        if again {
            return None;
        }
        let event = self.block_event(info);
        if event.is_some() {
            self.block_clicked = Some((Instant::now(), info.x, info.y));
        }
        Some(event)
    }

    fn block_event(&self, info: &PointerEventInfo) -> Option<TreemapEvent> {
        let cell = self.cell_at(info)?;
        let picture = self.current_picture()?;
        match picture.map.block_click(&picture.tree, cell)? {
            BlockClick::Split(node) => Some(TreemapEvent::Split(node, self.revision)),
            // Going deeper always works, only not in the same place.
            BlockClick::TooSmall(node) => Some(TreemapEvent::Open(node)),
            BlockClick::Merge(node) => {
                // The thin frame on the other sides is too easy to hit by accident.
                let (_, y) = Self::stretch(picture, self.surface?);
                let title = blocks::title(&picture.map, cell)?;
                (info.y as f32 / y < title.y + title.h)
                    .then_some(TreemapEvent::Merge(node, self.revision))
            }
        }
    }

    /// Follows the pointer. Returns the node under it if the cell changed.
    fn hover_at(&mut self, info: &PointerEventInfo) -> Option<Option<NodeId>> {
        let cell = self.cell_at(info);
        if cell == self.hover.as_ref().map(|hover| hover.cell) {
            return None;
        }
        let hover = cell.and_then(|cell| {
            let picture = self.current_picture()?;
            Some(Hover {
                cell,
                x: info.x as f32,
                y: info.y as f32,
                text: describe(self.lang, picture, cell),
            })
        });
        self.hover = hover;
        Some(cell.and_then(|cell| self.current_picture()?.map.node_of(cell)))
    }

    /// Draws a frame from cached data only.
    fn paint(&mut self, frame: &DrawContext<'_>) -> Result<()> {
        let tone = if self.dark { 32 } else { 243 };
        frame.clear(ColorF::from_rgb8(tone, tone, tone));
        let (Some(surface), Some(picture)) = (self.surface, self.picture.clone()) else {
            return Ok(());
        };
        let options = &picture.key.options;
        let (sx, sy) = Self::stretch(&picture, surface);
        let whole = Rect::from_xywh(
            0.0,
            0.0,
            options.width as f32 * sx,
            options.height as f32 * sy,
        );
        let bitmap = upload(
            frame,
            &mut self.picture_upload,
            self.device,
            &picture.pixels,
            options,
        )?;
        frame.draw_bitmap(bitmap, &whole, 1.0);
        if let Some(veil) = &self.veil
            && Arc::ptr_eq(&veil.picture, &picture)
        {
            let bitmap = upload(
                frame,
                &mut self.veil_upload,
                self.device,
                &veil.pixels,
                options,
            )?;
            frame.draw_bitmap(bitmap, &whole, 1.0);
        }

        let ink = Ink::new(frame, self.dark)?;
        if options.blocks.is_some() {
            let known = self.captions.take();
            let captions = known.filter(|names| names.fit(&picture, (sx, sy)));
            let captions = captions.unwrap_or_else(|| Captions::new(&picture, (sx, sy)));
            captions.paint(frame, &ink.text, &ink.plate);
            self.captions = Some(captions);
        }
        self.paint_tile_names(frame, &picture, (sx, sy), &ink);
        // Another tree has other node ids, and an outline around everything says nothing.
        if let Some(node) = self.selected
            && picture.key.revision == self.revision
            && node != options.zoom
            && let Some(cell) = picture.map.locate(&picture.tree, node)
        {
            outline(frame, &grown(scaled(cell, sx, sy), &whole), &ink);
        }
        if let Some(hover) = &self.hover {
            tooltip(frame, hover, &ink);
        }
        Ok(())
    }

    /// Names the tiles that are not files, so that they are not told apart by colour alone.
    fn paint_tile_names(
        &self,
        frame: &DrawContext<'_>,
        picture: &Picture,
        (sx, sy): (f32, f32),
        ink: &Ink,
    ) {
        // These tiles are among the at most three children of the root.
        for item in picture.map.items().iter().skip(1).take(3) {
            let name = match item.id {
                Tile::Free => Text::FreeSpace,
                Tile::Unexplained => Text::Unexplained,
                _ => continue,
            };
            let cell = scaled(item.rect, sx, sy);
            let place = Rect::new(
                cell.left + 6.0,
                cell.top + 4.0,
                cell.right - 6.0,
                cell.bottom - 4.0,
            );
            if place.width() < 48.0 || place.height() < 18.0 {
                continue;
            }
            let text = format!("{}\n{}", t(self.lang, name), i18n::size(item.size));
            frame.with_clip(&place, || {
                frame.draw_text(&text, &ink.font, &place, &ink.text);
            });
        }
    }
}

/// Brushes and font of the overlays.
struct Ink {
    text: windows_canvas::Brush,
    paper: windows_canvas::Brush,
    /// Lies under the names of blocks, so that they can be read on any colour.
    plate: windows_canvas::Brush,
    font: TextFormat,
}

impl Ink {
    fn new(frame: &DrawContext<'_>, dark: bool) -> Result<Self> {
        let (text, paper) = if dark { (255, 32) } else { (0, 255) };
        Ok(Self {
            text: frame.create_solid_brush(ColorF::from_rgb8(text, text, text))?,
            paper: frame.create_solid_brush(ColorF::from_rgb8(paper, paper, paper))?,
            plate: frame.create_solid_brush(ColorF::from_rgba8(paper, paper, paper, 184))?,
            font: TextFormat::new("Segoe UI", 12.0),
        })
    }
}

pub(super) fn scaled(r: hawk_treemap::Rect, sx: f32, sy: f32) -> Rect {
    Rect::from_xywh(r.x * sx, r.y * sy, r.w * sx, r.h * sy)
}

/// Enlarges a tiny rectangle so that its outline can be seen, and keeps the outline inside
/// the picture.
fn grown(cell: Rect, whole: &Rect) -> Rect {
    const LEAST: f32 = 9.0;
    let axis = |from: f32, to: f32, limit: f32| {
        let extra = ((LEAST - (to - from)) / 2.0).max(0.0);
        let from = (from - extra).max(0.0) + 1.5;
        let to = (to + extra).min(limit) - 1.5;
        (from, to.max(from))
    };
    let (left, right) = axis(cell.left, cell.right, whole.right);
    let (top, bottom) = axis(cell.top, cell.bottom, whole.bottom);
    Rect::new(left, top, right, bottom)
}

/// A line in both ink colours, which shows on any cell colour.
fn outline(frame: &DrawContext<'_>, place: &Rect, ink: &Ink) {
    frame.draw_rect(place, &ink.paper, 3.0);
    frame.draw_rect(place, &ink.text, 1.0);
}

fn tooltip(frame: &DrawContext<'_>, hover: &Hover, ink: &Ink) {
    const PADDING: f32 = 6.0;
    let widest = (frame.width - 4.0 * PADDING).clamp(1.0, 420.0);
    let layout = TextLayout::new(&hover.text, &ink.font, widest, 400.0);
    let metrics = layout.metrics();
    let (width, height) = (
        metrics.width + 2.0 * PADDING,
        metrics.height + 2.0 * PADDING,
    );
    // Below and right of the pointer; on the other side where there is no room.
    let place = |pointer: f32, size: f32, limit: f32| {
        if pointer + 16.0 + size <= limit {
            pointer + 16.0
        } else {
            (pointer - 8.0 - size).max(0.0)
        }
    };
    let x = place(hover.x, width, frame.width);
    let y = place(hover.y, height, frame.height);
    let area = Rect::from_xywh(x, y, width, height);
    frame.fill_rect(&area, &ink.paper);
    frame.draw_rect(&area, &ink.text, 1.0);
    frame.draw_text_layout(Vector2::new(x + PADDING, y + PADDING), &layout, &ink.text);
}

/// The tooltip of a cell.
fn describe(lang: Lang, picture: &Picture, cell: usize) -> String {
    let (tree, map) = (&*picture.tree, &picture.map);
    let Some(item) = map.items().get(cell) else {
        return String::new();
    };
    let shown = i18n::size(item.size);
    let Some(node) = map.node_of(cell) else {
        let name = if item.id == Tile::Free {
            Text::FreeSpace
        } else {
            Text::Unexplained
        };
        return format!("{}\n{shown}", t(lang, name));
    };
    let mut lines = vec![
        tree.name_lossy(node),
        shortened(&tree.path_lossy(node, '\\')),
    ];
    let allocated = format!("{}: {shown}", t(lang, Text::ColumnAllocated));
    if item.merged > 0 {
        lines.push(format!(
            "{}: {}",
            t(lang, Text::TreemapSmallItems),
            item.merged
        ));
        lines.push(allocated);
    } else if matches!(item.id, Tile::Own(_)) {
        lines.push(format!("{}: {shown}", t(lang, Text::TreemapFolderItself)));
    } else {
        let estimated = tree.flags(node).contains(hawk_model::NodeFlags::ESTIMATED);
        lines.push(if estimated {
            format!(
                "{allocated} ({})",
                t(lang, Text::EstimatedValue).to_lowercase()
            )
        } else {
            allocated
        });
        let logical = i18n::size(tree.total_logical(node));
        lines.push(format!("{}: {logical}", t(lang, Text::ColumnLogical)));
        if tree.kind(node) == NodeKind::Dir {
            lines.push(format!(
                "{}: {}",
                t(lang, Text::ColumnFiles),
                i18n::count(tree.file_count(node))
            ));
        }
        if is_age(&picture.key.options) {
            let modified = match i18n::date(tree.modified(node)) {
                date if date.is_empty() => t(lang, Text::AgeUnknown).to_owned(),
                date => date,
            };
            lines.push(format!("{}: {modified}", t(lang, Text::ColumnModified)));
        }
        let hint = map.block_click(tree, cell).map(|click| match click {
            BlockClick::Split(_) => Text::BlockSplitHint,
            BlockClick::TooSmall(_) => Text::BlockZoomHint,
            BlockClick::Merge(_) => Text::BlockMergeHint,
        });
        lines.extend(hint.map(|hint| t(lang, hint).to_owned()));
    }
    lines.join("\n")
}

/// What the colours of the ages mean, each in words next to its colour. Long words wrap
/// inside their column, so that nothing is cut off in a small window.
fn legend(lang: Lang) -> Grid {
    /// Keeps the entries together in a wide window.
    const WIDEST: f64 = 140.0;
    let words = |text| {
        TextBlock::new()
            .text(t(lang, text))
            .font_size(12.0)
            .text_wrapping(TextWrapping::Wrap)
            .vertical_alignment(VerticalAlignment::Center)
    };
    let mut cells: Vec<View> = vec![words(Text::AgeLegend).into()];
    for (column, band) in (1..).zip(AgeBand::ALL) {
        let text = match band {
            AgeBand::Month => Text::AgeMonth,
            AgeBand::HalfYear => Text::AgeUnderHalfYear,
            AgeBand::Year => Text::AgeUnderYear,
            AgeBand::TwoYears => Text::AgeUnderTwoYears,
            AgeBand::Older => Text::AgeOlder,
            AgeBand::Unknown => Text::AgeUnknown,
        };
        let [r, g, b] = band.color();
        let swatch = Border::new()
            .width(12.0)
            .height(12.0)
            .vertical_alignment(VerticalAlignment::Center)
            .corner_radius(2.0)
            .border_thickness(1.0)
            .border_brush(Color::argb(128, 128, 128, 128))
            .background(Color::rgb(r, g, b));
        cells.push(
            Grid::new()
                .grid_column(column)
                .columns([GridLength::Auto, GridLength::STAR])
                .column_spacing(6.0)
                .children((swatch, words(text).grid_column(1)))
                .into(),
        );
    }
    let mut columns = vec![GridLength::Auto];
    columns.extend(AgeBand::ALL.map(|_| GridLength::STAR.max(WIDEST)));
    Grid::new()
        .columns(columns)
        .column_spacing(10.0)
        .margin(Thickness::new(4.0, 0.0, 4.0, 4.0))
        .children(cells)
}

/// Cuts the middle out of a long path; its start and its end say the most.
fn shortened(path: &str) -> String {
    const HALF: usize = 80;
    let count = path.chars().count();
    if count <= 2 * HALF {
        return path.to_owned();
    }
    let head: String = path.chars().take(HALF).collect();
    let tail: String = path.chars().skip(count - HALF).collect();
    format!("{head}\u{2026}{tail}")
}

#[derive(Clone)]
pub(crate) enum TreemapMessage {
    /// The canvas has a new size.
    Resized,
    /// A picture is finished; `None` if it could not be made.
    Drawn(Option<(Arc<Picture>, Option<Arc<Veil>>)>),
    Veiled(Option<Arc<Veil>>),
    Event(TreemapEvent),
    /// A double click on the last clicked node.
    DoubleClick,
    ZoomIn,
    ZoomOut,
    /// Drawing failed (with the reason) or works again.
    Failure(Option<String>),
}

/// The treemap with its zoom buttons.
pub(crate) struct TreemapView {
    shared: Rc<RefCell<Shared>>,
    invalidator: Invalidator,
    /// The canvas in its pointer area. Built once: a new canvas declaration would redraw the
    /// frame on every render of this component.
    map: View,
    drawing: Option<(PictureKey, ComponentTask)>,
    /// Which overlay is being computed: for which picture and highlight.
    veiling: Option<(Arc<Picture>, Highlight, ComponentTask)>,
    failure: Option<String>,
    /// The time that ages are seen from, with the revision of the tree it was taken for. A
    /// time that moved on with every render would redraw the picture without end.
    now: Option<(u64, u64)>,
}

impl Component for TreemapView {
    type Input = TreemapInput;
    type Message = TreemapMessage;

    fn create(input: &TreemapInput, context: &ComponentContext<Self>) -> Self {
        let shared = Rc::new(RefCell::new(Shared::new(input)));
        let invalidator = Invalidator::new();
        let canvas = canvas(&shared, &invalidator, &context.sender());
        let map = pointer_area(canvas, &shared, &invalidator, &context.sender());
        Self {
            shared,
            invalidator,
            map,
            drawing: None,
            veiling: None,
            failure: None,
            now: None,
        }
    }

    fn input_changed(&mut self, input: &TreemapInput, context: &ComponentContext<Self>) {
        {
            let mut shared = self.shared.borrow_mut();
            if shared.revision != input.revision {
                // These ids belong to the previous tree.
                shared.clicked = None;
                shared.hover = None;
            }
            shared.lang = input.lang;
            shared.dark = input.dark;
            shared.revision = input.revision;
            shared.selected = input.selected;
        }
        self.refresh(input, context);
        self.invalidator.invalidate();
    }

    fn update(&mut self, message: TreemapMessage, context: &ComponentContext<Self>) {
        let input = context.input();
        match message {
            TreemapMessage::Resized => self.refresh(input, context),
            TreemapMessage::Drawn(result) => {
                self.drawing = None;
                // A picture that cannot be made is not tried again until something changes.
                let Some((picture, veil)) = result else {
                    return;
                };
                let mut too_small = None;
                let hovered = {
                    let mut shared = self.shared.borrow_mut();
                    if let (Some(old), Some(node)) = (&shared.picture, input.selected)
                        && picture.key.revision == input.revision
                        && picture.opened_in_vain(old, node)
                    {
                        too_small = Some(node);
                    }
                    shared.picture = Some(picture);
                    shared.picture_upload = None;
                    shared.captions = None;
                    shared.set_veil(veil);
                    shared.hover.take().is_some()
                };
                // The menu splits without knowing the layout; a click zooms in this case too.
                if let Some(node) = too_small {
                    input
                        .on_event
                        .call(TreemapEvent::Merge(node, input.revision));
                    input.on_event.call(TreemapEvent::Open(node));
                }
                if hovered {
                    input.on_event.call(TreemapEvent::Hover(None));
                }
                self.refresh(input, context);
                self.invalidator.invalidate();
            }
            TreemapMessage::Veiled(veil) => {
                self.veiling = None;
                self.shared.borrow_mut().set_veil(veil);
                self.invalidator.invalidate();
            }
            TreemapMessage::Event(event) => input.on_event.call(event),
            // There, each click already does something.
            TreemapMessage::DoubleClick if input.blocks.is_some() => {}
            TreemapMessage::DoubleClick => {
                let clicked = self.shared.borrow().clicked;
                if let Some(node) = clicked {
                    let target = zoom_step(&input.tree, input.zoom, node).unwrap_or(node);
                    input.on_event.call(TreemapEvent::Open(target));
                }
            }
            TreemapMessage::ZoomIn => {
                if let Some(folder) = zoom_target(input) {
                    input.on_event.call(TreemapEvent::Open(folder));
                }
            }
            TreemapMessage::ZoomOut => input.on_event.call(TreemapEvent::ZoomOut),
            TreemapMessage::Failure(failure) => self.failure = failure,
        }
    }

    fn view(&self, input: &TreemapInput, context: &mut ViewContext<Self>) -> View {
        let lang = input.lang;
        let zoom_out = Button::new()
            .content(t(lang, Text::ZoomOut))
            .is_enabled(input.zoom != input.tree.root())
            .on_click(context.callback(|()| TreemapMessage::ZoomOut));
        let zoom_in = Button::new()
            .content(t(lang, Text::ZoomIn))
            .is_enabled(zoom_target(input).is_some())
            .on_click(context.callback(|()| TreemapMessage::ZoomIn));
        let caption = self.failure.as_ref().map_or_else(
            || shortened(&input.tree.path_lossy(input.zoom, '\\')),
            |reason| format!("{} {reason}", t(lang, Text::TreemapFailed)),
        );
        // Says in words what the dimmed map means, and offers the way back.
        let highlight: View = match &input.highlight {
            Some(highlight) => {
                let name = highlight.name(lang);
                Button::new()
                    .grid_column(3)
                    .content(fill(lang, Text::ClearHighlightOf, &[&name]))
                    .on_click(
                        context.callback(|()| TreemapMessage::Event(TreemapEvent::ClearHighlight)),
                    )
                    .into()
            }
            None => Border::new().grid_column(3).into(),
        };
        let merge_all: View = match &input.blocks {
            Some(open) => Button::new()
                .grid_column(4)
                .content(t(lang, Text::MergeAllBlocks))
                .is_enabled(
                    open.iter()
                        .any(|&id| is_ancestor(&input.tree, input.zoom, id)),
                )
                .on_click(context.callback(|()| TreemapMessage::Event(TreemapEvent::MergeAll)))
                .into(),
            None => Border::new().grid_column(4).into(),
        };
        // Names the view it changes to.
        let in_blocks = input.blocks.is_some();
        let other_view = if in_blocks {
            Text::FullTreemap
        } else {
            Text::FolderBlocks
        };
        let switch = Button::new().content(t(lang, other_view)).on_click(
            context.callback(move |()| TreemapMessage::Event(TreemapEvent::ShowBlocks(!in_blocks))),
        );
        let bar = Grid::new()
            .columns([
                GridLength::Auto,
                GridLength::Auto,
                GridLength::STAR,
                GridLength::Auto,
                GridLength::Auto,
                GridLength::Auto,
            ])
            .column_spacing(8.0)
            .margin(4.0)
            .children((
                zoom_out,
                zoom_in.grid_column(1),
                TextBlock::new()
                    .grid_column(2)
                    .text(caption)
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .vertical_alignment(VerticalAlignment::Center),
                highlight,
                merge_all,
                switch.grid_column(5),
            ));
        let legend: View = if input.by_age {
            legend(lang).grid_row(1).into()
        } else {
            Border::new().grid_row(1).into()
        };
        Grid::new()
            .automation_name(t(lang, Text::Treemap))
            .rows([GridLength::Auto, GridLength::Auto, GridLength::STAR])
            .children((
                bar,
                legend,
                Border::new().grid_row(2).content(self.map.clone()),
            ))
            .into()
    }
}

/// The folder the zoom-in button goes to: one level towards the selection.
fn zoom_target(input: &TreemapInput) -> Option<NodeId> {
    zoom_step(&input.tree, input.zoom, input.selected?)
}

impl TreemapView {
    /// Starts the work that the current input and canvas size need and that is neither done
    /// nor running, and cancels what is no longer needed.
    fn refresh(&mut self, input: &TreemapInput, context: &ComponentContext<Self>) {
        self.refresh_picture(input, context);
        self.refresh_veil(input, context);
    }

    /// What the colours mean. The time stays the same until the tree changes or the mode is
    /// switched on again.
    fn color(&mut self, input: &TreemapInput) -> ColorBy {
        if !input.by_age {
            self.now = None;
            return ColorBy::Extension;
        }
        let known = self.now.filter(|&(revision, _)| revision == input.revision);
        let (_, now) = *self
            .now
            .insert(known.unwrap_or_else(|| (input.revision, filetime(SystemTime::now()))));
        ColorBy::Age { now }
    }

    fn refresh_picture(&mut self, input: &TreemapInput, context: &ComponentContext<Self>) {
        let (surface, shown) = {
            let shared = self.shared.borrow();
            let shown = shared.picture.as_ref().map(|picture| picture.key.clone());
            (shared.surface, shown)
        };
        // Until the first frame the size is unknown.
        let Some(surface) = surface else {
            return;
        };
        let (width, height) = surface.pixels();
        // Free space belongs to the volume, not to a folder in it.
        let extra = |bytes: Option<u64>| match bytes {
            Some(bytes) if input.zoom == input.tree.root() => bytes,
            _ => 0,
        };
        let key = PictureKey {
            revision: input.revision,
            options: MapOptions {
                zoom: input.zoom,
                width,
                height,
                free: extra(input.free),
                unexplained: extra(input.unexplained),
                dark: input.dark,
                color: self.color(input),
                blocks: input
                    .blocks
                    .as_ref()
                    .map(|open| blocks::options(open, surface.scale)),
            },
        };
        if let Some((running, task)) = &self.drawing {
            // During a scan new trees may arrive faster than pictures are made. Finishing
            // the running one first keeps the map moving; the newest tree comes next.
            if *running == key || (shown.as_ref() != Some(&key) && running.same_view(&key)) {
                return;
            }
            task.cancel();
            self.drawing = None;
        }
        if shown.as_ref() == Some(&key) {
            return;
        }
        let tree = Arc::clone(&input.tree);
        let highlight = input.highlight.clone();
        let running = key.clone();
        let task = context.spawn_background(move |token| {
            TreemapMessage::Drawn(compute(tree, key, highlight.as_ref(), &|| {
                token.is_cancelled()
            }))
        });
        self.drawing = Some((running, task));
    }

    fn refresh_veil(&mut self, input: &TreemapInput, context: &ComponentContext<Self>) {
        let picture = self.shared.borrow().picture.clone();
        let wanted = picture.zip(input.highlight.clone());
        if let Some((for_picture, for_highlight, task)) = &self.veiling {
            if wanted.as_ref().is_some_and(|(picture, highlight)| {
                Arc::ptr_eq(picture, for_picture) && highlight == for_highlight
            }) {
                return;
            }
            task.cancel();
            self.veiling = None;
        }
        let Some((picture, highlight)) = wanted else {
            self.shared.borrow_mut().set_veil(None);
            return;
        };
        let done = self
            .shared
            .borrow()
            .veil
            .as_ref()
            .is_some_and(|veil| veil.is_for(&picture, &highlight));
        if done {
            return;
        }
        let task = {
            let picture = Arc::clone(&picture);
            let highlight = highlight.clone();
            context.spawn_background(move |token| {
                let veil = Veil::new(&picture, &highlight, &|| token.is_cancelled());
                TreemapMessage::Veiled(veil.map(Arc::new))
            })
        };
        self.veiling = Some((picture, highlight, task));
    }
}

fn canvas(
    shared: &Rc<RefCell<Shared>>,
    invalidator: &Invalidator,
    sender: &LocalSender<TreemapMessage>,
) -> View {
    let state = Rc::clone(shared);
    let resized = sender.clone();
    let draw = move |frame: &DrawContext<'_>| {
        let mut shared = state.borrow_mut();
        let surface = Some(Surface {
            width: frame.width,
            height: frame.height,
            scale: frame.scale(),
        });
        if shared.surface != surface {
            shared.surface = surface;
            _ = resized.send(TreemapMessage::Resized);
        }
        shared.paint(frame)
    };

    let state = Rc::clone(shared);
    let make_device = move || {
        let device = GpuDevice::new_or_warp()?;
        let mut shared = state.borrow_mut();
        shared.device = shared.device.wrapping_add(1);
        Ok(device)
    };

    let state = Rc::clone(shared);
    let recovered = sender.clone();
    let on_submitted = move || {
        let failed = std::mem::take(&mut state.borrow_mut().failed);
        if failed {
            _ = recovered.send(TreemapMessage::Failure(None));
        }
    };

    let state = Rc::clone(shared);
    let failures = sender.clone();
    Canvas::invalidated(invalidator, draw)
        .device_factory(make_device)
        .on_submitted(on_submitted)
        // The default handler panics.
        .on_error(move |error| {
            state.borrow_mut().failed = true;
            _ = failures.send(TreemapMessage::Failure(Some(format!("{error:?}"))));
        })
        .into()
}

/// Puts the pointer handlers around the canvas. Moves are handled at once and become a
/// message only when the pointer enters another cell.
fn pointer_area(
    canvas: View,
    shared: &Rc<RefCell<Shared>>,
    invalidator: &Invalidator,
    sender: &LocalSender<TreemapMessage>,
) -> View {
    let state = Rc::clone(shared);
    let redraw = invalidator.clone();
    let events = sender.clone();
    let moved = RoutedCallback::new(move |info: PointerEventInfo| {
        let changed = state.borrow_mut().hover_at(&info);
        if let Some(node) = changed {
            redraw.invalidate();
            _ = events.send(TreemapMessage::Event(TreemapEvent::Hover(node)));
        }
        false
    });

    let state = Rc::clone(shared);
    let events = sender.clone();
    let pressed = RoutedCallback::new(move |info: PointerEventInfo| {
        let node = state.borrow().node_at(&info);
        let mut block = None;
        if info.is_left_button_pressed {
            let mut shared = state.borrow_mut();
            shared.clicked = node;
            let Some(event) = shared.press_block(&info) else {
                return false;
            };
            block = event;
        }
        let event = node.and_then(|node| {
            if info.is_right_button_pressed {
                Some(TreemapEvent::Menu(node))
            } else {
                info.is_left_button_pressed
                    .then_some(TreemapEvent::Select(node))
            }
        });
        for event in event.into_iter().chain(block) {
            _ = events.send(TreemapMessage::Event(event));
        }
        false
    });

    let state = Rc::clone(shared);
    let redraw = invalidator.clone();
    let events = sender.clone();
    let exited = RoutedCallback::new(move |_: PointerEventInfo| {
        let hovered = state.borrow_mut().hover.take().is_some();
        if hovered {
            redraw.invalidate();
            _ = events.send(TreemapMessage::Event(TreemapEvent::Hover(None)));
        }
        false
    });

    let events = sender.clone();
    Border::new()
        .on_pointer_moved(PointerCallback::Routed(moved))
        .on_pointer_pressed(PointerCallback::Routed(pressed))
        .on_pointer_exited(PointerCallback::Routed(exited))
        .on_double_tapped(move || {
            _ = events.send(TreemapMessage::DoubleClick);
        })
        .content(canvas)
        .into()
}
