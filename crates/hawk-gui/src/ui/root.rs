//! The root component. It is the only one with the state: it turns events into actions and
//! starts the effects that the state answers with.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use hawk_actions::How;
use hawk_platform::DriveLetter;
use windows_reactor::*;

use super::basket::{BasketMessage, BasketSource};
use super::changes::{ChangesMessage, ChangesSource};
use super::chrome::{self, Command, command_action};
use super::cleanup::{CleanupMessage, CleanupSource};
use super::dialogs::{self, DialogKind, chosen_target, language_action, theme_action};
use super::keys::{ListKey, is_find, is_refresh, moved};
use super::list::ListEvent;
use super::lists::{Sources, selected_file};
use super::pages;
use super::search::{SearchMessage, SearchSource};
use super::smoke::{self, Smoke, Verdict};
use super::split::{DragStep, Edge, Split, splitter};
use super::treemap::TreemapEvent;
use super::types::{TypesMessage, TypesSource};
use crate::app::details::DetailsAction;
use crate::app::i18n::{Lang, Text, t};
use crate::app::settings::{self, Settings, Theme, WindowBounds};
use crate::app::state::{Action, AppState, Dialog, Effect, FilterField, Origin, SimpleDialog};
use crate::app::types::Highlight;
use crate::app::worker;
use crate::app::zone;

/// Shown in the title bar. The icon of the program (see `build.rs`) is made from it.
const LOGO: &[u8] = include_bytes!("../../assets/spacehawk.svg");

/// Assumed for dragging a border until the window reports its size.
const FIRST_SIZE: WindowSize = WindowSize {
    width: 1280.0,
    height: 800.0,
};
/// Fits a screen of 1024 x 768, and one of 1366 x 768 at 125 percent. The columns of the
/// lists adapt to it.
const LEAST_SIZE: WindowSize = WindowSize {
    width: 800.0,
    height: 520.0,
};
/// How long the window must stay where it is before that is saved.
const SETTLED: Duration = Duration::from_secs(1);
/// Smallest size of a panel, whatever its share.
const LEAST_PANEL: f64 = 160.0;

/// What the program was started for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Start {
    Normal,
    /// The test mode, with the folder to scan. Nothing can be deleted in it.
    Smoke(PathBuf),
}

pub(crate) enum Message {
    /// Something for the state, from the interface or from a worker.
    Act(Action),
    Tree(ListEvent),
    Extensions(ListEvent),
    Files(ListEvent),
    Hints(ListEvent),
    Basket(BasketMessage),
    Cleanup(CleanupMessage),
    Search(SearchMessage),
    Types(TypesMessage),
    Changes(ChangesMessage),
    Map(TreemapEvent),
    MapKey(ListKey),
    Menu(Key),
    Tab(Option<Rc<str>>),
    TargetText(Rc<str>),
    /// Scans what is in the target field, or asks if it is empty.
    ScanTyped,
    Filter(FilterField, Rc<str>),
    ShowFilter(bool),
    Split(Edge, DragStep),
    Resized(WindowSize),
    /// The window was moved, resized or maximized.
    Placed(WindowPlacement),
    /// It has stayed there.
    Settled(WindowBounds),
    Scheme(ColorScheme),
    Drive(DriveLetter, bool),
    FolderText(Rc<str>),
    ExportPath(Rc<str>),
    Remember(bool),
    Language(Option<usize>),
    Theme(Option<usize>),
    DialogClosed(DialogKind, ContentDialogResult),
    SmokeTick,
}

/// What only the interface needs to know.
pub(crate) struct Ui {
    pub(crate) sources: Sources,
    pub(crate) basket: BasketSource,
    pub(crate) cleanup: CleanupSource,
    pub(crate) search: SearchSource,
    pub(crate) types: TypesSource,
    pub(crate) changes: ChangesSource,
    pub(crate) split: Split,
    pub(crate) dark: bool,
    pub(crate) target_text: String,
    pub(crate) filter_open: bool,
    /// The dialog that the fields below were prepared for.
    dialog: Option<DialogKind>,
    pub(crate) drives: Vec<DriveLetter>,
    pub(crate) folder_text: String,
    pub(crate) export_path: String,
    pub(crate) remember: bool,
}

pub(crate) struct Root {
    pub(super) state: AppState,
    pub(super) ui: Ui,
    smoke: Option<Smoke>,
    /// Dropping it would stop the test mode.
    timer: Option<ComponentTimer>,
    /// Where the window opens. Only its first value counts.
    placement: WindowPlacement,
    /// Saves the place of the window; a new one cancels it.
    placing: Option<ComponentTimer>,
}

impl Root {
    pub(super) fn act(&mut self, action: Action, context: &ComponentContext<Self>) {
        let target = self.state.target.clone();
        let effects = self.state.handle(action);
        self.start(effects, context);
        if self.state.target != target
            && let Some(target) = &self.state.target
        {
            self.ui.target_text = target.text();
        }
        self.prepare_dialog();
        self.ui.sources.refresh(&self.state);
        self.ui.basket.refresh(&self.state);
        self.ui.cleanup.refresh(&self.state);
        self.ui.search.refresh(&self.state);
        self.ui.types.refresh(&self.state);
        self.ui.changes.refresh(&self.state);
    }

    /// Whether this is the test mode.
    pub(super) fn is_smoke(&self) -> bool {
        self.smoke.is_some()
    }

    fn start(&mut self, effects: Vec<Effect>, context: &ComponentContext<Self>) {
        for effect in effects {
            if let Some(smoke) = &mut self.smoke
                && !smoke.permits(&effect)
            {
                continue;
            }
            let completion = context.completion();
            worker::run(effect, move |action| {
                // False means that the window is gone; nobody is left to tell.
                _ = completion
                    .clone()
                    .complete_with(move || Message::Act(action));
            });
        }
    }

    /// Fills the fields of a dialog that has just opened.
    fn prepare_dialog(&mut self) {
        let open = self.state.dialog.as_ref();
        let kind = open.map(DialogKind::of);
        if kind == self.ui.dialog {
            return;
        }
        self.ui.dialog = kind;
        match open {
            Some(Dialog::ChooseTarget) => {
                self.ui.drives.clear();
                self.ui.folder_text.clear();
            }
            Some(Dialog::AdminNotice { .. }) => self.ui.remember = false,
            Some(Dialog::Export { path, .. }) => self.ui.export_path.clone_from(path),
            _ => {}
        }
    }

    pub(super) fn key(&mut self, key: ListKey, context: &ComponentContext<Self>) {
        let action = match key {
            ListKey::GoUp => Action::GoUp,
            ListKey::CopyPath => Action::CopyPath,
            ListKey::Details => Action::Details(DetailsAction::Open),
            ListKey::Recycle => Action::RequestDelete(How::Recycle),
            ListKey::Move(_) | ListKey::Activate => return,
        };
        self.act(action, context);
    }

    fn tree_event(&mut self, event: ListEvent, context: &ComponentContext<Self>) {
        let action = match event {
            ListEvent::Select(index) => Action::SelectRow(index),
            ListEvent::Toggle(index) | ListEvent::Open(index) => {
                match self.state.rows.rows.get(index) {
                    Some(row) => Action::Toggle(row.id),
                    None => return,
                }
            }
            ListEvent::Sort(index) => match settings::Column::ALL.get(index) {
                Some(column) => Action::SortBy(column.sort_key()),
                None => return,
            },
            ListEvent::Key(ListKey::Move(key), page) => Action::Key(key, page),
            ListEvent::Key(ListKey::Activate, _) => match self.state.rows.cursor_id() {
                Some(id) => Action::Toggle(id),
                None => return,
            },
            ListEvent::Key(key, _) => {
                // Not on a selection that waits for its row or was made in another list.
                let cursor = self.state.rows.cursor_id();
                if key == ListKey::GoUp || (cursor.is_some() && cursor == self.state.selected) {
                    self.key(key, context);
                }
                return;
            }
        };
        self.act(action, context);
    }

    fn file_event(&mut self, event: ListEvent, context: &ComponentContext<Self>) {
        let files = &self.state.large_files;
        let target = match event {
            ListEvent::Select(index) => files.get(index).copied(),
            ListEvent::Key(ListKey::Move(key), page) => {
                moved(key, selected_file(&self.state), files.len(), page)
                    .and_then(|index| files.get(index).copied())
            }
            // Shows where the file is among its neighbours.
            ListEvent::Open(index) => {
                if let Some(&id) = files.get(index) {
                    self.act(Action::ZoomIn(id), context);
                }
                return;
            }
            ListEvent::Key(ListKey::Activate, _) => {
                if let Some(id) = self.state.selected {
                    self.act(Action::ZoomIn(id), context);
                }
                return;
            }
            ListEvent::Key(key, _) => {
                if key == ListKey::GoUp || selected_file(&self.state).is_some() {
                    self.key(key, context);
                }
                return;
            }
            ListEvent::Toggle(_) | ListEvent::Sort(_) => None,
        };
        if let Some(id) = target {
            self.act(Action::Select(id, Origin::Elsewhere), context);
        }
    }

    fn hint_event(&mut self, event: ListEvent, context: &ComponentContext<Self>) {
        let sources = &mut self.ui.sources;
        let index = match event {
            ListEvent::Select(index) => Some(index),
            ListEvent::Key(ListKey::Move(key), page) => {
                moved(key, sources.hint_selected(), sources.hint_count(), page)
            }
            ListEvent::Key(key, _) => {
                // The title of a group is no entry, and the selection behind it is not
                // what the user sees marked in this list.
                let on_entry = sources
                    .hint_selected()
                    .and_then(|index| sources.select_hint(index))
                    .is_some_and(|id| self.state.selected == Some(id));
                if on_entry {
                    self.key(key, context);
                }
                return;
            }
            ListEvent::Open(_) | ListEvent::Toggle(_) | ListEvent::Sort(_) => None,
        };
        if let Some(id) = index.and_then(|index| sources.select_hint(index)) {
            self.act(Action::Select(id, Origin::Elsewhere), context);
        }
    }

    fn extension_event(&mut self, event: ListEvent, context: &ComponentContext<Self>) {
        let stats = &self.state.extensions;
        let index = match event {
            ListEvent::Select(index) => Some(index),
            // The other keys act on an entry, and this list has none.
            ListEvent::Key(ListKey::Move(key), page) => {
                let current = match &self.state.highlight {
                    Some(Highlight::Extension(marked)) => {
                        stats.iter().position(|stat| stat.extension == *marked)
                    }
                    Some(Highlight::Kind(_)) | None => None,
                };
                moved(key, current, stats.len(), page)
            }
            _ => None,
        };
        let extension = index
            .and_then(|index| stats.get(index))
            .map(|stat| stat.extension.clone());
        if extension.is_some() {
            self.act(Action::HighlightExtension(extension), context);
        }
    }

    fn map_event(&mut self, event: TreemapEvent, context: &ComponentContext<Self>) {
        let action = match event {
            TreemapEvent::Select(id) | TreemapEvent::Menu(id) => {
                Action::Select(id, Origin::Elsewhere)
            }
            TreemapEvent::Open(id) => Action::ZoomIn(id),
            TreemapEvent::Hover(id) => Action::Hover(id),
            TreemapEvent::ZoomOut => Action::ZoomOut,
            TreemapEvent::ClearHighlight => Action::HighlightExtension(None),
            TreemapEvent::Split(_, revision) | TreemapEvent::Merge(_, revision)
                if revision != self.state.tree_revision =>
            {
                return;
            }
            TreemapEvent::Split(id, _) => Action::SplitBlock(id),
            TreemapEvent::Merge(id, _) => Action::MergeBlock(id),
            TreemapEvent::MergeAll => Action::MergeAllBlocks,
            TreemapEvent::ShowBlocks(show) => Action::SetTreemapBlocks(show),
        };
        self.act(action, context);
    }

    fn dialog_closed(
        &mut self,
        kind: DialogKind,
        result: ContentDialogResult,
        context: &ComponentContext<Self>,
    ) {
        // The state may have replaced the dialog while the answer was on its way. An answer
        // must never count for a question that the user has not seen.
        if self.state.dialog.as_ref().map(DialogKind::of) != Some(kind) {
            return;
        }
        let action = match (kind, result) {
            (DialogKind::ChooseTarget, ContentDialogResult::Primary) => {
                chosen_target(&self.ui.drives, &self.ui.folder_text)
            }
            (DialogKind::AdminNotice, ContentDialogResult::Primary) => {
                Some(Action::ContinueWithoutRights {
                    remember: self.ui.remember,
                })
            }
            (DialogKind::AdminNotice, ContentDialogResult::Secondary) => {
                _ = context.close_window();
                None
            }
            (DialogKind::ConfirmRecycle(_), ContentDialogResult::Primary) => {
                Some(Action::ConfirmDelete(How::Recycle))
            }
            (DialogKind::ConfirmPermanent(_), ContentDialogResult::Primary) => {
                Some(Action::ConfirmDelete(How::Permanent))
            }
            (DialogKind::Export, ContentDialogResult::Primary) => {
                Some(Action::ConfirmExport(self.ui.export_path.clone()))
            }
            _ => None,
        };
        let had_answer = action.is_some();
        self.act(action.unwrap_or(Action::CloseDialog), context);
        // The dialog is gone from the screen. An answer that the state did not accept must
        // not bring the same question back, except for an export with a wrong path.
        if had_answer
            && kind != DialogKind::Export
            && self.state.dialog.as_ref().map(DialogKind::of) == Some(kind)
        {
            self.act(Action::CloseDialog, context);
        }
    }

    fn scan_typed(&mut self, context: &ComponentContext<Self>) {
        let action = if self.ui.target_text.trim().is_empty() {
            Action::OpenDialog(SimpleDialog::ChooseTarget)
        } else {
            Action::ScanText(self.ui.target_text.clone())
        };
        self.act(action, context);
    }

    fn smoke_tick(&mut self, context: &ComponentContext<Self>) {
        let Some(smoke) = &mut self.smoke else {
            return;
        };
        match smoke.tick(&self.state) {
            Verdict::Continue(messages) => {
                for message in messages {
                    self.update(message, context);
                }
                self.timer = Some(tick_later(context));
            }
            Verdict::Done => {
                self.timer = None;
                _ = context.close_window();
            }
        }
    }
}

fn tick_later(context: &ComponentContext<Root>) -> ComponentTimer {
    context.set_local_timeout(smoke::TICK, || Message::SmokeTick)
}

impl Component for Root {
    type Input = Start;
    type Message = Message;

    fn create(input: &Start, context: &ComponentContext<Self>) -> Self {
        let smoke = match input {
            Start::Normal => None,
            Start::Smoke(folder) => Some(Smoke::new(folder.clone())),
        };
        let zone = zone::Search::start();
        // The test mode shows the same on every computer, whatever settings there are; only
        // the dates are in the time zone of the computer.
        let (settings, lang) = if smoke.is_some() {
            (Settings::default(), Lang::En)
        } else {
            let file = settings::default_path();
            let settings = file.map_or_else(Settings::default, |path| Settings::load(&path));
            (settings, Lang::system())
        };
        // Before the first row is built, because the lists keep their texts.
        let zone = zone.finish();
        if smoke.is_some() {
            smoke::report_zone(&zone);
        }
        let target_text = settings
            .targets
            .first()
            .map_or_else(String::new, |target| target.text());
        let split = Split::new(settings.panels, FIRST_SIZE);
        let bounds = settings.window.unwrap_or(WindowBounds::FIRST);
        let (state, effects) = AppState::new(settings, lang);
        let timer = smoke.is_some().then(|| tick_later(context));
        let mut root = Self {
            state,
            ui: Ui {
                sources: Sources::new(),
                basket: BasketSource::new(),
                cleanup: CleanupSource::new(),
                search: SearchSource::new(),
                types: TypesSource::new(),
                changes: ChangesSource::new(),
                split,
                dark: false,
                target_text,
                filter_open: false,
                dialog: None,
                drives: Vec::new(),
                folder_text: String::new(),
                export_path: String::new(),
                remember: false,
            },
            smoke,
            timer,
            placement: WindowPlacement {
                x: bounds.x,
                y: bounds.y,
                width: bounds.width,
                height: bounds.height,
                maximized: bounds.maximized,
            },
            placing: None,
        };
        root.start(effects, context);
        root.ui.sources.refresh(&root.state);
        root
    }

    fn update(&mut self, message: Message, context: &ComponentContext<Self>) {
        match message {
            Message::Act(action) => self.act(action, context),
            Message::Tree(event) => self.tree_event(event, context),
            Message::Extensions(event) => self.extension_event(event, context),
            Message::Files(event) => self.file_event(event, context),
            Message::Hints(event) => self.hint_event(event, context),
            Message::Basket(message) => self.basket_event(message, context),
            Message::Cleanup(message) => self.cleanup_event(message, context),
            Message::Search(message) => self.search_event(message, context),
            Message::Types(message) => self.types_event(message, context),
            Message::Changes(message) => self.changes_event(message, context),
            Message::Map(event) => self.map_event(event, context),
            Message::MapKey(key) => self.key(key, context),
            Message::Menu(key) => {
                let command = Command::from_key(&key);
                if let Some(action) =
                    command.and_then(|command| command_action(command, &self.state))
                {
                    self.act(action, context);
                }
            }
            Message::Tab(caption) => {
                let tab = caption.and_then(|caption| pages::tab_of(self.state.lang, &caption));
                if let Some(tab) = tab {
                    self.act(Action::ShowTab(tab), context);
                }
            }
            Message::TargetText(text) => self.ui.target_text = text.to_string(),
            Message::ScanTyped => self.scan_typed(context),
            Message::Filter(field, text) => {
                self.act(Action::SetFilter(field, text.to_string()), context);
            }
            Message::ShowFilter(open) => self.ui.filter_open = open,
            Message::Split(edge, step) => {
                if let Some(panels) = self.ui.split.step(edge, step) {
                    self.act(Action::SetPanels(panels), context);
                }
            }
            Message::Resized(size) => {
                self.ui.split.window = size;
                if self.smoke.is_some() {
                    smoke::report_window(size);
                }
            }
            Message::Placed(placement) => {
                let bounds = WindowBounds {
                    x: placement.x,
                    y: placement.y,
                    width: placement.width,
                    height: placement.height,
                    maximized: placement.maximized,
                };
                if self.smoke.is_none() {
                    self.placing =
                        Some(context.set_local_timeout(SETTLED, move || Message::Settled(bounds)));
                }
            }
            Message::Settled(bounds) => {
                self.placing = None;
                self.act(Action::SetWindow(bounds), context);
            }
            Message::Scheme(scheme) => self.ui.dark = scheme == ColorScheme::Dark,
            Message::Drive(drive, chosen) => {
                self.ui.drives.retain(|&known| known != drive);
                if chosen {
                    self.ui.drives.push(drive);
                }
            }
            Message::FolderText(text) => self.ui.folder_text = text.to_string(),
            Message::ExportPath(text) => self.ui.export_path = text.to_string(),
            Message::Remember(remember) => self.ui.remember = remember,
            Message::Language(index) => {
                if let Some(action) = index.and_then(language_action) {
                    self.act(action, context);
                }
            }
            Message::Theme(index) => {
                if let Some(action) = index.and_then(theme_action) {
                    self.act(action, context);
                }
            }
            Message::DialogClosed(kind, result) => self.dialog_closed(kind, result, context),
            Message::SmokeTick => self.smoke_tick(context),
        }
    }

    fn view(&self, _input: &Start, context: &mut ViewContext<Self>) -> View {
        let (state, ui) = (&self.state, &self.ui);
        let lang = state.lang;
        context.window_visuals(
            WindowVisuals::new()
                .initial_placement(self.placement)
                .constraints(WindowConstraints {
                    min_width: Some(LEAST_SIZE.width),
                    min_height: Some(LEAST_SIZE.height),
                    ..WindowConstraints::default()
                })
                .theme(match state.settings.theme {
                    Theme::System => WindowTheme::System,
                    Theme::Light => WindowTheme::Light,
                    Theme::Dark => WindowTheme::Dark,
                }),
        );
        let resized = context.callback(Message::Resized);
        context.on_window_size(resized);
        let placed = context.callback(Message::Placed);
        context.on_window_placement(placed);
        let scheme = context.callback(Message::Scheme);
        context.on_color_scheme(scheme);

        let share = |thousandths: u16| {
            let first = f64::from(thousandths.clamp(1, 999));
            (
                GridLength::Star(first).min(LEAST_PANEL),
                GridLength::Star(1000.0 - first).min(LEAST_PANEL),
            )
        };
        let (left, right) = share(ui.split.panels.tree_width);
        let (above, below) = share(ui.split.panels.top_height);
        let upper = Grid::new()
            .columns([left, GridLength::Auto, right])
            .children((
                pages::tree(state, ui, context),
                splitter(lang, Edge::TreeAndTabs, context).grid_column(1),
                pages::tabs(state, ui, context).grid_column(2),
            ));
        let panels = Grid::new()
            .grid_row(3)
            .rows([above, GridLength::Auto, below])
            .children((
                upper,
                splitter(lang, Edge::AboveMap, context).grid_row(1),
                Border::new()
                    .grid_row(2)
                    .content(pages::map(state, ui, context)),
            ));
        let filter: View = if ui.filter_open {
            chrome::filter_bar(state, context)
        } else {
            Border::new().into()
        };
        let content = Grid::new()
            .margin(Thickness::new(10.0, 4.0, 10.0, 8.0))
            .row_spacing(6.0)
            .rows([
                GridLength::Auto,
                GridLength::Auto,
                GridLength::Auto,
                GridLength::STAR,
                GridLength::Auto,
            ])
            .children((
                chrome::top_bar(state, ui, context),
                Border::new().grid_row(1).content(filter),
                chrome::notice(state, context).grid_row(2),
                panels,
                Border::new()
                    .grid_row(4)
                    .content(chrome::status_bar(state, context)),
            ))
            .content_dialog(dialogs::dialog(state, ui, context));
        let sender = context.sender();
        let has_dialog = state.dialog.is_some();
        let highlighted = state.highlight.is_some();
        let keys = RoutedCallback::new(move |info: KeyEventInfo| {
            if is_refresh(&info) {
                return sender.send(Message::Act(Action::RefreshAll));
            }
            if is_find(&info) && !has_dialog {
                return sender.send(Message::Search(SearchMessage::Open));
            }
            highlighted
                && info.key == VirtualKey::ESCAPE
                && info.modifiers == InputModifiers::NONE
                && sender.send(Message::Act(Action::HighlightExtension(None)))
        });
        let content = Border::new().on_preview_key_down(keys).content(content);
        let title = match &state.target {
            Some(target) => format!("{} - {}", target.text(), t(lang, Text::AppName)),
            None => t(lang, Text::AppName).to_string(),
        };
        // What `ViewContext::window_frame` does, with the logo in the title bar.
        context.window_title(title.clone());
        let logo = Icon::image_svg(EncodedImage::from_static(LOGO));
        Grid::new()
            .rows([GridLength::Auto, GridLength::STAR])
            .children((
                TitleBar::new().title(title).icon(logo),
                Border::new().grid_row(1).content(content),
            ))
            .into()
    }
}
