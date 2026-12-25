//! The treemap view.
//!
//! Layout, picture and highlight are computed on worker threads and cached. A frame only
//! draws the cached bitmaps and, over them, the selection and the tooltip. While a new
//! picture is computed, the old one stays on screen, stretched to the canvas.
//!
//! `windows-reactor` 0.101.0 reports no mouse wheel events, so zooming uses double clicks
//! and the two buttons above the map.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use hawk_model::format::human_bytes;
use hawk_model::{NodeId, NodeKind, Tree};
use hawk_treemap::{MAX_BITMAP_BYTES, MapOptions, Tile, Treemap, zoom_step};
use windows_canvas::{
    Bitmap, Canvas, ColorF, DrawContext, GpuDevice, Invalidator, Rect, Result, Vector2,
};
use windows_reactor::{
    Border, Button, Callback, Component, ComponentContext, ComponentTask, Grid, GridLength,
    LocalSender, Orientation, PointerCallback, PointerEventInfo, RoutedCallback, StackPanel,
    TextBlock, VerticalAlignment, View, ViewContext,
};
use windows_text::{TextFormat, TextLayout};

use crate::app::i18n::Lang;

/// What the user did in the treemap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TreemapEvent {
    Select(NodeId),
    /// Zoom into this folder. For a file directly in the zoomed folder, the file itself.
    Open(NodeId),
    /// The node under the pointer changed.
    Hover(Option<NodeId>),
    ZoomOut,
    /// A right click; comes before the context menu opens.
    Menu(NodeId),
}

#[derive(Clone)]
pub(crate) struct TreemapInput {
    pub(crate) lang: Lang,
    pub(crate) tree: Arc<Tree>,
    /// Must change whenever `tree` changes.
    pub(crate) revision: u64,
    pub(crate) zoom: NodeId,
    pub(crate) selected: Option<NodeId>,
    /// An extension in the form of `ExtensionStat::extension`.
    pub(crate) highlight: Option<String>,
    /// Bytes for the free space tile. Extra tiles are shown only at the root of the tree.
    pub(crate) free: Option<u64>,
    pub(crate) unexplained: Option<u64>,
    pub(crate) dark: bool,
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
            && self.on_event == other.on_event
    }
}

struct Labels {
    name: &'static str,
    zoom_in: &'static str,
    zoom_out: &'static str,
    allocated: &'static str,
    logical: &'static str,
    estimated: &'static str,
    files: &'static str,
    small_items: &'static str,
    folder_itself: &'static str,
    free: &'static str,
    unexplained: &'static str,
    failed: &'static str,
}

fn labels(lang: Lang) -> &'static Labels {
    match lang {
        Lang::Ko => &Labels {
            name: "트리맵",
            zoom_in: "확대",
            zoom_out: "축소",
            allocated: "할당 크기",
            logical: "논리 크기",
            estimated: "추정",
            files: "파일 수",
            small_items: "작은 항목 수",
            folder_itself: "폴더 자체가 쓰는 공간",
            free: "여유 공간",
            unexplained: "설명되지 않은 공간",
            failed: "트리맵을 그릴 수 없습니다",
        },
        Lang::En => &Labels {
            name: "Treemap",
            zoom_in: "Zoom in",
            zoom_out: "Zoom out",
            allocated: "Allocated",
            logical: "Logical size",
            estimated: "estimated",
            files: "Files",
            small_items: "Small items",
            folder_itself: "Used by the folder itself",
            free: "Free space",
            unexplained: "Unexplained space",
            failed: "The treemap cannot be drawn",
        },
    }
}

/// Identifies a picture: the data by its revision, everything else by the options.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PictureKey {
    revision: u64,
    options: MapOptions,
}

impl PictureKey {
    /// Whether two pictures show the same folder in the same size and theme, so that one
    /// can stand in for the other while a scan keeps changing the numbers.
    fn same_view(&self, other: &Self) -> bool {
        let (a, b) = (&self.options, &other.options);
        (a.zoom, a.width, a.height, a.dark) == (b.zoom, b.width, b.height, b.dark)
    }
}

/// A finished picture with the tree it shows, whose node ids it uses.
pub(crate) struct Picture {
    key: PictureKey,
    tree: Arc<Tree>,
    map: Treemap,
    pixels: Vec<u8>,
}

/// The overlay that dims everything but one extension.
pub(crate) struct Veil {
    picture: Arc<Picture>,
    extension: String,
    pixels: Vec<u8>,
}

impl Veil {
    fn new(picture: &Arc<Picture>, extension: &str, cancelled: &dyn Fn() -> bool) -> Option<Self> {
        let pixels = picture.map.highlight(&picture.tree, extension, cancelled)?;
        Some(Self {
            picture: Arc::clone(picture),
            extension: extension.to_owned(),
            pixels,
        })
    }

    fn is_for(&self, picture: &Arc<Picture>, extension: &str) -> bool {
        Arc::ptr_eq(&self.picture, picture) && self.extension == extension
    }
}

/// Computes a picture and, if an extension is highlighted, its overlay in one go, so that
/// the highlight does not flicker when the size changes.
fn compute(
    tree: Arc<Tree>,
    key: PictureKey,
    highlight: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Option<(Arc<Picture>, Option<Arc<Veil>>)> {
    let map = Treemap::build(&tree, key.options, cancelled)?;
    let pixels = map.render(&tree, cancelled)?;
    let picture = Arc::new(Picture {
        key,
        tree,
        map,
        pixels,
    });
    let veil = match highlight {
        Some(extension) => Some(Arc::new(Veil::new(&picture, extension, cancelled)?)),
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
                text: describe(&picture.tree, &picture.map, cell, labels(self.lang)),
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
        let labels = labels(self.lang);
        // These tiles are among the at most three children of the root.
        for item in picture.map.items().iter().skip(1).take(3) {
            let name = match item.id {
                Tile::Free => labels.free,
                Tile::Unexplained => labels.unexplained,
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
            let text = format!("{name}\n{}", human_bytes(item.size));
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
    font: TextFormat,
}

impl Ink {
    fn new(frame: &DrawContext<'_>, dark: bool) -> Result<Self> {
        let (text, paper) = if dark { (255, 32) } else { (0, 255) };
        Ok(Self {
            text: frame.create_solid_brush(ColorF::from_rgb8(text, text, text))?,
            paper: frame.create_solid_brush(ColorF::from_rgb8(paper, paper, paper))?,
            font: TextFormat::new("Segoe UI", 12.0),
        })
    }
}

fn scaled(r: hawk_treemap::Rect, sx: f32, sy: f32) -> Rect {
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
fn describe(tree: &Tree, map: &Treemap, cell: usize, labels: &Labels) -> String {
    let Some(item) = map.items().get(cell) else {
        return String::new();
    };
    let shown = human_bytes(item.size);
    let Some(node) = map.node_of(cell) else {
        let name = if item.id == Tile::Free {
            labels.free
        } else {
            labels.unexplained
        };
        return format!("{name}\n{shown}");
    };
    let mut lines = vec![
        tree.name_lossy(node),
        shortened(&tree.path_lossy(node, '\\')),
    ];
    let allocated = format!("{}: {shown}", labels.allocated);
    if item.merged > 0 {
        lines.push(format!("{}: {}", labels.small_items, item.merged));
        lines.push(allocated);
    } else if matches!(item.id, Tile::Own(_)) {
        lines.push(format!("{}: {shown}", labels.folder_itself));
    } else {
        let estimated = tree.flags(node).contains(hawk_model::NodeFlags::ESTIMATED);
        lines.push(if estimated {
            format!("{allocated} ({})", labels.estimated)
        } else {
            allocated
        });
        let logical = human_bytes(tree.total_logical(node));
        lines.push(format!("{}: {logical}", labels.logical));
        if tree.kind(node) == NodeKind::Dir {
            lines.push(format!("{}: {}", labels.files, tree.file_count(node)));
        }
    }
    lines.join("\n")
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
    /// Which overlay is being computed: for which picture and extension.
    veiling: Option<(Arc<Picture>, String, ComponentTask)>,
    failure: Option<String>,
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
                let hovered = {
                    let mut shared = self.shared.borrow_mut();
                    shared.picture = Some(picture);
                    shared.picture_upload = None;
                    shared.set_veil(veil);
                    shared.hover.take().is_some()
                };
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
        let labels = labels(input.lang);
        let zoom_out = Button::new()
            .content(labels.zoom_out)
            .is_enabled(input.zoom != input.tree.root())
            .on_click(context.callback(|()| TreemapMessage::ZoomOut));
        let zoom_in = Button::new()
            .content(labels.zoom_in)
            .is_enabled(zoom_target(input).is_some())
            .on_click(context.callback(|()| TreemapMessage::ZoomIn));
        let caption = self.failure.as_ref().map_or_else(
            || shortened(&input.tree.path_lossy(input.zoom, '\\')),
            |reason| format!("{}: {reason}", labels.failed),
        );
        let bar = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(8.0)
            .margin(4.0)
            .children((
                zoom_out,
                zoom_in,
                TextBlock::new()
                    .text(caption)
                    .vertical_alignment(VerticalAlignment::Center),
            ));
        Grid::new()
            .automation_name(labels.name)
            .rows([GridLength::Auto, GridLength::STAR])
            .children((bar, Border::new().grid_row(1).content(self.map.clone())))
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

    fn refresh_picture(&mut self, input: &TreemapInput, context: &ComponentContext<Self>) {
        let (surface, shown) = {
            let shared = self.shared.borrow();
            let shown = shared.picture.as_ref().map(|picture| picture.key);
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
            },
        };
        if let Some((running, task)) = &self.drawing {
            // During a scan new trees may arrive faster than pictures are made. Finishing
            // the running one first keeps the map moving; the newest tree comes next.
            if *running == key || (shown != Some(key) && running.same_view(&key)) {
                return;
            }
            task.cancel();
            self.drawing = None;
        }
        if shown == Some(key) {
            return;
        }
        let tree = Arc::clone(&input.tree);
        let highlight = input.highlight.clone();
        let task = context.spawn_background(move |token| {
            TreemapMessage::Drawn(compute(tree, key, highlight.as_deref(), &|| {
                token.is_cancelled()
            }))
        });
        self.drawing = Some((key, task));
    }

    fn refresh_veil(&mut self, input: &TreemapInput, context: &ComponentContext<Self>) {
        let picture = self.shared.borrow().picture.clone();
        let wanted = picture.zip(input.highlight.clone());
        if let Some((for_picture, for_extension, task)) = &self.veiling {
            if wanted.as_ref().is_some_and(|(picture, extension)| {
                Arc::ptr_eq(picture, for_picture) && extension == for_extension
            }) {
                return;
            }
            task.cancel();
            self.veiling = None;
        }
        let Some((picture, extension)) = wanted else {
            self.shared.borrow_mut().set_veil(None);
            return;
        };
        let done = self
            .shared
            .borrow()
            .veil
            .as_ref()
            .is_some_and(|veil| veil.is_for(&picture, &extension));
        if done {
            return;
        }
        let task = {
            let picture = Arc::clone(&picture);
            let extension = extension.clone();
            context.spawn_background(move |token| {
                let veil = Veil::new(&picture, &extension, &|| token.is_cancelled());
                TreemapMessage::Veiled(veil.map(Arc::new))
            })
        };
        self.veiling = Some((picture, extension, task));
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
        if info.is_left_button_pressed {
            state.borrow_mut().clicked = node;
        }
        let event = node.and_then(|node| {
            if info.is_right_button_pressed {
                Some(TreemapEvent::Menu(node))
            } else {
                info.is_left_button_pressed
                    .then_some(TreemapEvent::Select(node))
            }
        });
        if let Some(event) = event {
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
