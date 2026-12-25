//! The list used for the folder tree, the extensions and the large files: an `ItemsRepeater`
//! with a virtual source, plus what that control lacks: sortable headers, selection, keyboard
//! input and scrolling the selection into view.
//!
//! `windows-reactor` compares every key of the source whenever the component that owns the
//! repeater renders, and asks for all keys again whenever `key_revision` changes. Therefore
//! each list is a component of its own, and `key_revision` moves only with the rows: a new
//! selection replaces just the row builder, which rebuilds the few visible rows.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows_reactor::*;

use super::keys::ListKey;
use crate::app::columns::{Layout, NameRoom, Room, SPACING, end_of_path, layout};

pub(crate) const ROW_HEIGHT: f64 = 28.0;
const INDENT: f64 = 16.0;
/// Deep folders stop moving to the right, so that the name stays visible.
const MAX_INDENT_LEVELS: u32 = 24;
const EXPANDER_WIDTH: f64 = 18.0;
const SWATCH_WIDTH: f64 = 18.0;
/// Room for a share as text, beside its bar.
const PERCENT_WIDTH: f64 = 48.0;
/// Average width of a character of a name and of a cell.
const NAME_CHARACTER: f64 = 7.4;
const CELL_CHARACTER: f64 = 6.4;
/// Assumed until the list has been laid out for the first time.
const FIRST_WIDTH: f64 = 600.0;
/// Smaller changes of the width of the list are ignored.
const WIDTH_STEP: f64 = 4.0;
/// A change of this many rows or more is reported to WinUI as a new list, not row by row.
const MAX_GRANULAR_CHANGE: usize = 500;
/// The scroll range grows only after the layout of new rows, so one request may fall short.
const REVEAL_ATTEMPTS: u32 = 12;
/// A double click on an expander also arrives as a double click on its row.
pub(super) const EXPANDER_QUIET: Duration = Duration::from_millis(700);

/// Rows built so far, as evidence in the test mode that the lists show something.
pub(crate) static ROWS_BUILT: AtomicU64 = AtomicU64::new(0);

/// Numbers for `key_revision` and `generation` that no other list has used.
///
/// Changing the tab makes a new list, but `windows-reactor` 0.101.0 keeps the native control
/// of the old one. With a number and a length it has seen there before, it takes the old keys
/// for the new ones, and rows of the removed list come back. It then looks for the owner of
/// such a row and panics.
fn unused_number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// What the user did in a list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ListEvent {
    Select(usize),
    /// Double click.
    Open(usize),
    /// Click on the expander of a folder.
    Toggle(usize),
    /// Click on the header of a column, by its position.
    Sort(usize),
    /// A key, with the number of rows that fit in the view.
    Key(ListKey, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Column {
    pub title: String,
    /// `None` for the names, which take the remaining space.
    pub room: Option<Room>,
    /// Text such as a path starts at the left; numbers end at the right.
    pub is_text: bool,
    pub sortable: bool,
    /// The list is sorted by this column; `Some(true)` means largest first.
    pub descending: Option<bool>,
    /// What a screen reader says for the header.
    pub description: String,
}

pub(crate) enum CellContent {
    Text(String),
    /// A path, of which the end matters most.
    Path(String),
    /// A share from 0 to 1, shown as a bar and as text.
    Share(f64, String),
}

impl CellContent {
    fn text(&self) -> &str {
        match self {
            Self::Text(text) | Self::Path(text) | Self::Share(_, text) => text,
        }
    }
}

/// One row, built only while it is visible.
pub(crate) struct RowContent {
    /// Whether rows of this list can have an expander, so that all leave room for one.
    pub in_tree: bool,
    pub depth: u32,
    /// `None` for a row that cannot be expanded.
    pub expanded: Option<bool>,
    pub swatch: Option<Color>,
    pub text: String,
    /// The name is a path: if it is too long, its end is shown.
    pub is_path: bool,
    /// More about the name, for the tooltip: the names in the list are often cut off.
    pub details: Option<String>,
    /// Shown after the name, for example the sign of an online-only file.
    pub note: Option<String>,
    pub cells: Vec<CellContent>,
    /// The whole row as one sentence for screen readers.
    pub description: String,
}

pub(crate) trait Rows {
    fn count(&self) -> usize;
    /// Unique within the list.
    fn key(&self, index: usize) -> u32;
    fn content(&self, index: usize) -> RowContent;
}

#[derive(Clone)]
pub(crate) struct ListInput {
    pub name: String,
    pub empty_text: String,
    /// The names first, then the other columns in the order of [`RowContent::cells`].
    pub columns: Rc<Vec<Column>>,
    pub name_room: NameRoom,
    pub rows: Rc<dyn Rows>,
    /// Must change whenever anything that `rows` answers changes.
    pub revision: u64,
    /// Must change whenever the keys take on a new meaning, for example with a new tree.
    pub epoch: u64,
    pub selected: Option<usize>,
    /// A new value brings the selection into view even if it is the same as before.
    pub reveal: u64,
    pub menu: Option<Menu>,
    pub on_event: Callback<ListEvent>,
}

impl PartialEq for ListInput {
    fn eq(&self, other: &Self) -> bool {
        // `rows` is covered by the revision: the caller wraps it anew on every render.
        self.revision == other.revision
            && self.epoch == other.epoch
            && self.selected == other.selected
            && self.reveal == other.reveal
            && self.name == other.name
            && self.empty_text == other.empty_text
            && self.columns == other.columns
            && self.name_room == other.name_room
            && self.menu == other.menu
            && self.on_event == other.on_event
    }
}

impl ListInput {
    fn layout(&self, width: f64) -> Rc<Layout> {
        let rooms: Vec<Room> = self.columns.iter().filter_map(|c| c.room).collect();
        Rc::new(layout(width, self.name_room, &rooms))
    }

    fn selected_key(&self) -> Option<u32> {
        self.selected
            .filter(|index| *index < self.rows.count())
            .map(|index| self.rows.key(index))
    }
}

pub(crate) enum Message {
    Reveal,
    Focus(bool),
    /// The list has a new width.
    Width(f64),
}

pub(crate) struct RowList {
    width: f64,
    layout: Rc<Layout>,
    source: VirtualSource,
    key_revision: u64,
    /// Part of every key. A new value makes all keys new, which WinUI sees as a new list.
    generation: u64,
    rows_seen: (u64, u64, usize),
    selected_key: Option<u32>,
    reveal_seen: u64,
    last_toggle: Rc<Cell<Option<Instant>>>,
    scroller: ElementRef<ScrollView>,
    metrics: Rc<Cell<ScrollViewMetrics>>,
    /// Attempts left to bring the selection into view; 0 when there is nothing to do.
    reveal: Rc<Cell<u32>>,
    _observation: ElementObservation,
    /// Announcements need an element with an automation peer, which the list itself lacks.
    announcer: ElementRef<Button>,
    focused: bool,
}

impl RowList {
    fn rebuild(&mut self, input: &ListInput) {
        self.source = build_source(
            input,
            &self.layout,
            self.key_revision,
            self.generation,
            &self.last_toggle,
        );
    }

    fn try_reveal(&self, input: &ListInput, context: &ComponentContext<Self>) {
        let attempts = self.reveal.get();
        if attempts == 0 {
            return;
        }
        let Some(index) = input.selected else {
            self.reveal.set(0);
            return;
        };
        let view = self.metrics.get();
        if view.viewport_height <= 0.0 {
            // Not laid out yet; the first observation comes back here.
            return;
        }
        let top = index as f64 * ROW_HEIGHT;
        let bottom = top + ROW_HEIGHT;
        let target = if top < view.vertical_offset {
            top
        } else if bottom > view.vertical_offset + view.viewport_height {
            (bottom - view.viewport_height).max(0.0)
        } else {
            self.reveal.set(0);
            return;
        };
        self.reveal.set(attempts - 1);
        let metrics = Rc::clone(&self.metrics);
        let again = context.callback(|()| Message::Reveal);
        // Not queued means that the view is not bound yet; the first observation retries.
        _ = self
            .scroller
            .request_scroll_to(view.horizontal_offset, target, false, move |result| {
                if let Ok(view) = result {
                    metrics.set(view);
                }
                again.call(());
            });
    }

    fn announce(&self, input: &ListInput) {
        if !self.focused {
            return;
        }
        if let Some(index) = input.selected.filter(|index| *index < input.rows.count()) {
            let text = input.rows.content(index).description;
            _ = self.announcer.request_notification(
                AutomationNotification::new(text).activity_id("spacehawk-selection"),
            );
        }
    }

    fn header(&self, input: &ListInput) -> View {
        let mut cells: Vec<View> = Vec::with_capacity(input.columns.len());
        let shown = self.layout.shown.iter().map(|&(position, _)| position + 1);
        for (position, index) in (0..).zip(std::iter::once(0).chain(shown)) {
            let Some(column) = input.columns.get(index) else {
                continue;
            };
            let arrow = match column.descending {
                Some(true) => " \u{25BE}",
                Some(false) => " \u{25B4}",
                None => "",
            };
            let label = TextBlock::new()
                .text(format!("{}{arrow}", column.title))
                .font_size(12.0)
                .text_trimming(TextTrimming::CharacterEllipsis);
            let on_event = input.on_event.clone();
            let mut button = Button::new()
                .grid_column(position)
                .style(ButtonStyle::Subtle)
                .padding(if column.is_text {
                    Thickness::new(3.0, 2.0, 0.0, 2.0)
                } else {
                    Thickness::new(0.0, 2.0, 0.0, 2.0)
                })
                .min_width(0.0)
                .min_height(0.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .horizontal_content_alignment(if column.is_text {
                    HorizontalAlignment::Left
                } else {
                    HorizontalAlignment::Right
                })
                .is_enabled(column.sortable)
                .automation_name(&column.description)
                .on_click(move || on_event.call(ListEvent::Sort(index)))
                .content(label);
            if index == 0 {
                button = button.element_ref(&self.announcer);
            }
            cells.push(button.into());
        }
        Grid::new()
            .columns(grid_columns(&self.layout))
            .column_spacing(SPACING)
            .margin(Thickness::xy(6.0, 0.0))
            .children(cells)
            .into()
    }
}

impl Component for RowList {
    type Input = ListInput;
    type Message = Message;

    fn create(input: &ListInput, context: &ComponentContext<Self>) -> Self {
        let scroller = ElementRef::<ScrollView>::new();
        let metrics = Rc::new(Cell::new(ScrollViewMetrics::default()));
        let reveal = Rc::new(Cell::new(REVEAL_ATTEMPTS));
        let last_toggle = Rc::new(Cell::new(None));
        let observation = {
            let metrics = Rc::clone(&metrics);
            let reveal = Rc::clone(&reveal);
            let sender = context.sender();
            let width = Cell::new(FIRST_WIDTH);
            // Runs on every scroll step, so it renders only while a reveal is pending or
            // when the width has changed.
            scroller.observe_view(move |view| {
                metrics.set(view);
                let new = view.viewport_width;
                if new > 0.0 && (new - width.get()).abs() >= WIDTH_STEP {
                    width.set(new);
                    _ = sender.send(Message::Width(new));
                }
                if reveal.get() > 0 {
                    _ = sender.send(Message::Reveal);
                }
            })
        };
        let layout = input.layout(FIRST_WIDTH);
        let (key_revision, generation) = (unused_number(), unused_number());
        Self {
            source: build_source(input, &layout, key_revision, generation, &last_toggle),
            width: FIRST_WIDTH,
            layout,
            key_revision,
            generation,
            rows_seen: (input.revision, input.epoch, input.rows.count()),
            selected_key: input.selected_key(),
            reveal_seen: input.reveal,
            last_toggle,
            scroller,
            metrics,
            reveal,
            _observation: observation,
            announcer: ElementRef::new(),
            focused: false,
        }
    }

    fn input_changed(&mut self, input: &ListInput, context: &ComponentContext<Self>) {
        let (revision, epoch, count) = self.rows_seen;
        let new_count = input.rows.count();
        if revision != input.revision || epoch != input.epoch || count != new_count {
            self.key_revision = unused_number();
            if epoch != input.epoch || count.abs_diff(new_count) >= MAX_GRANULAR_CHANGE {
                self.generation = unused_number();
            }
            self.rows_seen = (input.revision, input.epoch, new_count);
        }
        self.layout = input.layout(self.width);
        self.rebuild(input);
        let selected_key = input.selected_key();
        let is_new = selected_key != self.selected_key;
        if is_new || input.reveal != self.reveal_seen {
            self.selected_key = selected_key;
            self.reveal_seen = input.reveal;
            self.reveal.set(REVEAL_ATTEMPTS);
            self.try_reveal(input, context);
        }
        if is_new {
            self.announce(input);
        }
    }

    fn update(&mut self, message: Message, context: &ComponentContext<Self>) {
        match message {
            Message::Reveal => self.try_reveal(context.input(), context),
            Message::Focus(focused) => self.focused = focused,
            Message::Width(width) => {
                self.width = width;
                let input = context.input();
                let layout = input.layout(width);
                if layout != self.layout {
                    self.layout = layout;
                    self.rebuild(input);
                }
            }
        }
    }

    fn view(&self, input: &ListInput, context: &mut ViewContext<Self>) -> View {
        let on_event = input.on_event.clone();
        let metrics = Rc::clone(&self.metrics);
        let keys = RoutedCallback::new(move |info: KeyEventInfo| {
            let key = ListKey::from_event(&info);
            if let Some(key) = key {
                let page = (metrics.get().viewport_height / ROW_HEIGHT) as usize;
                on_event.call(ListEvent::Key(key, page.max(1)));
            }
            key.is_some()
        });
        let content: View = if input.rows.count() == 0 {
            TextBlock::new()
                .text(&input.empty_text)
                .margin(Thickness::uniform(12.0))
                .text_wrapping(TextWrapping::Wrap)
                .into()
        } else {
            ScrollView::new()
                .element_ref(&self.scroller)
                .content(ItemsRepeater::new().virtual_source(self.source.clone()))
                .into()
        };
        let body = Border::new()
            .grid_row(1)
            .is_tab_stop(true)
            .focus_on_pointer_release(true)
            .automation_name(&input.name)
            // An element without a background gets no pointer events beside its rows.
            .background(Color::transparent())
            .border_thickness(1.0)
            .border_brush(if self.focused {
                Brush::from(ThemeBrush::Accent)
            } else {
                Brush::from(Color::transparent())
            })
            .on_preview_key_down(keys)
            .on_got_focus(context.callback(|_: FocusEventInfo| Message::Focus(true)))
            .on_lost_focus(context.callback(|_: FocusEventInfo| Message::Focus(false)))
            .content(content);
        let body: View = match &input.menu {
            Some(menu) => body.menu(menu.clone()),
            None => body.into(),
        };
        Grid::new()
            .rows([GridLength::Auto, GridLength::STAR])
            .children((self.header(input), body))
            .into()
    }
}

fn grid_columns(layout: &Layout) -> Vec<GridLength> {
    let others = layout.shown.iter().map(|&(_, width)| width);
    std::iter::once(GridLength::STAR)
        .chain(others.map(GridLength::Pixel))
        .collect()
}

fn build_source(
    input: &ListInput,
    layout: &Rc<Layout>,
    key_revision: u64,
    generation: u64,
    last_toggle: &Rc<Cell<Option<Instant>>>,
) -> VirtualSource {
    let keys = Rc::clone(&input.rows);
    let rows = Rc::clone(&input.rows);
    let columns = Rc::clone(&input.columns);
    let layout = Rc::clone(layout);
    let selected = input.selected;
    let on_event = input.on_event.clone();
    let last_toggle = Rc::clone(last_toggle);
    VirtualSource::new(
        key_revision,
        input.rows.count(),
        move |index: usize| (generation << 32) | u64::from(keys.key(index)),
        move |index: usize| {
            row(
                &columns,
                &layout,
                rows.content(index),
                index,
                selected == Some(index),
                &on_event,
                &last_toggle,
            )
        },
    )
}

fn row(
    columns: &[Column],
    layout: &Layout,
    content: RowContent,
    index: usize,
    selected: bool,
    on_event: &Callback<ListEvent>,
    last_toggle: &Rc<Cell<Option<Instant>>>,
) -> View {
    ROWS_BUILT.fetch_add(1, Ordering::Relaxed);
    let mut cells: Vec<View> = Vec::with_capacity(layout.shown.len() + 1);
    let tooltip = tooltip(columns, layout, &content);
    cells.push(name_cell(
        &content,
        layout.name,
        &tooltip,
        index,
        on_event,
        last_toggle,
    ));
    for (position, &(cell, width)) in (1..).zip(&layout.shown) {
        let Some(cell) = content.cells.get(cell) else {
            continue;
        };
        let text = |text: &str, alignment| {
            TextBlock::new()
                .grid_column(position)
                .text(text)
                .font_size(12.0)
                .vertical_alignment(VerticalAlignment::Center)
                .text_alignment(alignment)
                .text_trimming(TextTrimming::CharacterEllipsis)
        };
        cells.push(match cell {
            CellContent::Text(value) => text(value, TextAlignment::Right).into(),
            CellContent::Path(path) => {
                let path = end_of_path(path, (width / CELL_CHARACTER) as usize);
                let place = Thickness::new(4.0, 0.0, 0.0, 0.0);
                text(&path, TextAlignment::Left).margin(place).into()
            }
            CellContent::Share(share, text) => {
                share_cell(*share, text, width).grid_column(position).into()
            }
        });
    }
    let select = on_event.clone();
    let open = on_event.clone();
    let last_toggle = Rc::clone(last_toggle);
    Border::new()
        .height(ROW_HEIGHT)
        .padding(Thickness::new(3.0, 0.0, 6.0, 0.0))
        // The bar at the left edge marks the selection for those who cannot see the tint.
        .border_thickness(Thickness::new(3.0, 0.0, 0.0, 0.0))
        .border_brush(if selected {
            Brush::from(ThemeBrush::Accent)
        } else {
            Brush::from(Color::transparent())
        })
        .background(if selected {
            Color::argb(64, 0, 120, 215)
        } else {
            Color::transparent()
        })
        // The right button selects too, so that the context menu acts on the row under it.
        .on_pointer_pressed(Callback::new(move |_: PointerEventInfo| {
            select.call(ListEvent::Select(index));
        }))
        .on_double_tapped(move || {
            let quiet = last_toggle
                .get()
                .is_some_and(|toggled| toggled.elapsed() < EXPANDER_QUIET);
            if !quiet {
                open.call(ListEvent::Open(index));
            }
        })
        .content(
            Grid::new()
                .columns(grid_columns(layout))
                .column_spacing(SPACING)
                .children(cells),
        )
        .into()
}

/// The whole name, what is special about it, and the columns that did not fit.
fn tooltip(columns: &[Column], layout: &Layout, content: &RowContent) -> String {
    let mut text = content.details.as_ref().unwrap_or(&content.text).clone();
    for (position, (column, cell)) in columns.iter().skip(1).zip(&content.cells).enumerate() {
        let is_shown = layout.shown.iter().any(|&(shown, _)| shown == position);
        if !is_shown && !cell.text().is_empty() {
            text.push_str(&format!("\n{}: {}", column.title, cell.text()));
        }
    }
    text
}

fn name_cell(
    content: &RowContent,
    width: f64,
    tooltip: &str,
    index: usize,
    on_event: &Callback<ListEvent>,
    last_toggle: &Rc<Cell<Option<Instant>>>,
) -> View {
    let indent = f64::from(content.depth.min(MAX_INDENT_LEVELS)) * INDENT;
    let glyph = match content.expanded {
        Some(true) => "\u{25BE}",
        Some(false) => "\u{25B8}",
        None => "",
    };
    let mut expander = Border::new()
        .width(if content.in_tree { EXPANDER_WIDTH } else { 0.0 })
        .height(ROW_HEIGHT)
        .background(Color::transparent())
        .content(
            TextBlock::new()
                .text(glyph)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center),
        );
    if content.expanded.is_some() {
        let toggle = on_event.clone();
        let last_toggle = Rc::clone(last_toggle);
        // Routed, because only a handled press keeps the row below from being selected.
        expander =
            expander.on_pointer_pressed(RoutedCallback::new(move |info: PointerEventInfo| {
                if info.is_left_button_pressed {
                    last_toggle.set(Some(Instant::now()));
                    toggle.call(ListEvent::Toggle(index));
                }
                info.is_left_button_pressed
            }));
    }
    let swatch: View = match content.swatch {
        Some(color) => Border::new()
            .grid_column(1)
            .width(12.0)
            .height(12.0)
            .margin(Thickness::new(0.0, 0.0, 6.0, 0.0))
            .corner_radius(2.0)
            .border_thickness(1.0)
            .border_brush(Color::argb(128, 128, 128, 128))
            .background(color)
            .into(),
        None => Border::new().grid_column(1).width(0.0).into(),
    };
    let name = if content.is_path {
        let swatch = content.swatch.map_or(0.0, |_| SWATCH_WIDTH);
        let room = (width - indent - swatch).max(0.0);
        end_of_path(&content.text, (room / NAME_CHARACTER) as usize)
    } else {
        content.text.clone()
    };
    let note = TextBlock::new()
        .grid_column(3)
        .text(content.note.as_deref().unwrap_or_default())
        .font_size(11.0)
        .opacity(0.8)
        .margin(Thickness::new(6.0, 0.0, 0.0, 0.0))
        .vertical_alignment(VerticalAlignment::Center);
    Grid::new()
        .grid_column(0)
        .columns([
            GridLength::Auto,
            GridLength::Auto,
            GridLength::STAR,
            GridLength::Auto,
        ])
        .margin(Thickness::new(indent, 0.0, 0.0, 0.0))
        .children((
            expander,
            swatch,
            // Borders have no automation peer, so the row speaks through its name.
            TextBlock::new()
                .grid_column(2)
                .text(name)
                .automation_name(&content.description)
                .vertical_alignment(VerticalAlignment::Center)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .tooltip(tooltip),
            note,
        ))
        .into()
}

fn share_cell(share: f64, text: &str, width: f64) -> Grid {
    let share = if share.is_finite() {
        share.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bar = (width - PERCENT_WIDTH).max(0.0);
    Grid::new()
        .columns([GridLength::Pixel(bar), GridLength::STAR])
        .children((
            Border::new()
                .width(bar)
                .height(8.0)
                .corner_radius(2.0)
                .vertical_alignment(VerticalAlignment::Center)
                .background(Color::argb(64, 128, 128, 128))
                .content(
                    Border::new()
                        .horizontal_alignment(HorizontalAlignment::Left)
                        .width(bar * share)
                        .corner_radius(2.0)
                        .background(ThemeBrush::Accent),
                ),
            TextBlock::new()
                .grid_column(1)
                .text(text)
                .font_size(12.0)
                .vertical_alignment(VerticalAlignment::Center)
                .text_alignment(TextAlignment::Right),
        ))
}
