//! The extensions tab: extensions one by one, or grouped into kinds of files.

use std::rc::Rc;
use std::sync::Arc;

use hawk_model::ExtensionStat;
use hawk_model::category::{Category, CategoryStat};
use windows_reactor::*;

use super::chrome::extension_menu;
use super::keys::{ListKey, moved};
use super::list::{CellContent, ListEvent, ListInput, RowContent, RowList, Rows};
use super::lists::{
    ALLOCATED, Cached, FILES, LOGICAL, PERCENT, Parts, address, blank, extension_row, input, plain,
};
use super::root::{Message, Root, Ui};
use crate::app::columns::{NameRoom, Room};
use crate::app::i18n::{Lang, Text, t};
use crate::app::rows::Key;
use crate::app::state::{Action, AppState};
use crate::app::types::{
    Highlight, KindRow, Types, TypesAction, can_open, kind_cells, kind_details,
};
use crate::app::view::ExtensionCells;

/// The captions, with whether they stand for the kinds.
const VIEWS: [(bool, Text); 2] = [(false, Text::Extensions), (true, Text::ViewKinds)];

/// The names of kinds are longer than extensions, so in a narrow list even the share goes.
const SHARE: Room = Room {
    give_up: 1,
    ..PERCENT
};

pub(crate) enum TypesMessage {
    /// The caption of the chosen view.
    View(Option<Rc<str>>),
    Kinds(ListEvent),
}

/// The rows of the list of kinds.
pub(crate) struct TypesSource(Cached);

impl TypesSource {
    pub(crate) fn new() -> Self {
        Self(Cached::new())
    }

    /// Brings the rows up to date after every action; must be cheap when nothing changed.
    pub(crate) fn refresh(&mut self, state: &AppState) {
        let lang = state.lang;
        let stamp = (state.tree_revision, address(&state.types.rows), lang);
        self.0.renew(stamp, || {
            let tree = state.tree.as_ref();
            Rc::new(KindSource {
                lang,
                whole: tree.map_or(0, |tree| tree.total_allocated(tree.root())),
                types: state.types.clone(),
                extensions: Arc::clone(&state.extensions),
            })
        });
    }

    fn input(&self, state: &AppState, context: &ViewContext<Root>) -> ListInput {
        let lang = state.lang;
        let parts = Parts {
            name: Text::ViewKinds,
            empty: String::new(),
            columns: vec![
                plain(lang, Text::ColumnKind, None),
                plain(lang, Text::ColumnPercent, Some(SHARE)),
                plain(lang, Text::ColumnAllocated, Some(ALLOCATED)),
                plain(lang, Text::ColumnLogical, Some(LOGICAL)),
                plain(lang, Text::ColumnFiles, Some(FILES)),
            ],
            name_room: NameRoom::Width(170.0),
            selected: state.marked_kind_row(),
            reveal: 0,
            menu: extension_menu(state, context),
            on_event: context
                .callback(|event: ListEvent| Message::Types(TypesMessage::Kinds(event))),
        };
        // The keys mean the same until the tree changes, so opening a kind keeps the place.
        input(lang, &self.0, state.tree_revision, parts)
    }
}

struct KindSource {
    lang: Lang,
    whole: u64,
    types: Types,
    extensions: Arc<Vec<ExtensionStat>>,
}

impl KindSource {
    fn kind(&self, position: usize) -> Option<&CategoryStat> {
        self.types.kinds.get(position)
    }
}

impl Rows for KindSource {
    fn count(&self) -> usize {
        self.types.rows.len()
    }

    fn key(&self, index: usize) -> u32 {
        let (position, of_extension) = match self.types.rows.get(index) {
            Some(&KindRow::Kind(position)) => (position, false),
            Some(&KindRow::Extension(position)) => (position, true),
            None => return u32::MAX,
        };
        // Even numbers for kinds, odd ones for extensions.
        u32::try_from(position)
            .ok()
            .and_then(|position| {
                position
                    .checked_mul(2)?
                    .checked_add(u32::from(of_extension))
            })
            .unwrap_or(u32::MAX)
    }

    fn content(&self, index: usize) -> RowContent {
        match self.types.rows.get(index) {
            Some(&KindRow::Kind(position)) => {
                let Some(stat) = self.kind(position) else {
                    return blank();
                };
                let kind = stat.category;
                RowContent {
                    in_tree: true,
                    expanded: can_open(kind).then(|| self.types.is_open(kind)),
                    details: Some(kind_details(self.lang, stat, &self.extensions)),
                    ..group_row(kind_cells(self.lang, stat, self.whole))
                }
            }
            Some(&KindRow::Extension(position)) => {
                let Some(stat) = self.extensions.get(position) else {
                    return blank();
                };
                RowContent {
                    in_tree: true,
                    depth: 1,
                    ..extension_row(self.lang, stat, self.whole)
                }
            }
            None => blank(),
        }
    }
}

/// The row of a group of files.
pub(super) fn group_row(cells: ExtensionCells) -> RowContent {
    RowContent {
        text: cells.name,
        cells: vec![
            CellContent::Share(cells.share, cells.percent),
            CellContent::Text(cells.allocated),
            CellContent::Text(cells.logical),
            CellContent::Text(cells.files),
        ],
        description: cells.accessible,
        ..blank()
    }
}

pub(crate) fn page(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let by_kind = state.settings.extensions_by_kind;
    let captions: Vec<View> = VIEWS
        .into_iter()
        .map(|(kinds, text)| {
            SelectorBarItem::new()
                .text(t(lang, text))
                .is_selected(by_kind == kinds)
                .into()
        })
        .collect();
    let bar = SelectorBar::new()
        .automation_name(t(lang, Text::Extensions))
        .items(captions)
        .on_selected_text_changed(
            context
                .callback(|caption: Option<Rc<str>>| Message::Types(TypesMessage::View(caption))),
        );
    let list = if by_kind {
        component::<RowList>("kinds", ui.types.input(state, context))
    } else {
        component::<RowList>("extensions", ui.sources.extensions(state, context))
    };
    let page = Grid::new()
        .rows([GridLength::Auto, GridLength::STAR])
        .children((bar, Border::new().grid_row(1).content(list)));
    // A key of its own, so that the cleanup tab does not take over this selector bar with
    // its captions and what it reports about them.
    Grid::new().keyed_children([keyed("types", page)]).into()
}

/// What a key asks for in the list of kinds, in which the row `current` is marked. Left and
/// right work as in the folder tree.
fn key_action(state: &AppState, key: ListKey, page: usize) -> Option<Action> {
    let rows = &state.types.rows;
    let current = state.marked_kind_row();
    let highlight = |index: usize| state.kind_row_highlight(index).map(highlight_action);
    let row = current.and_then(|index| Some((index, state.kind_row_highlight(index)?)));
    let set_open = |kind, open| Some(Action::Types(TypesAction::SetOpen(kind, open)));
    match (key, row) {
        (ListKey::Move(Key::Left), Some((_, Highlight::Extension(extension)))) => {
            Some(highlight_action(Highlight::Kind(Category::of(&extension))))
        }
        (ListKey::Move(Key::Left), Some((_, Highlight::Kind(kind)))) => {
            state.types.is_open(kind).then(|| set_open(kind, false))?
        }
        (ListKey::Move(Key::Right), Some((index, Highlight::Kind(kind)))) => {
            if state.types.is_open(kind) {
                highlight(index + 1)
            } else {
                can_open(kind).then(|| set_open(kind, true))?
            }
        }
        (ListKey::Move(Key::Left | Key::Right), _) => None,
        (ListKey::Move(key), _) => moved(key, current, rows.len(), page).and_then(highlight),
        (ListKey::Activate, Some((index, _))) => toggle_action(state, index),
        // The other keys act on an entry, and this list has none.
        _ => None,
    }
}

fn highlight_action(highlight: Highlight) -> Action {
    match highlight {
        Highlight::Extension(extension) => Action::HighlightExtension(Some(extension)),
        Highlight::Kind(kind) => Action::Types(TypesAction::Highlight(kind)),
    }
}

/// Opens or closes the kind in this row.
fn toggle_action(state: &AppState, index: usize) -> Option<Action> {
    let Highlight::Kind(kind) = state.kind_row_highlight(index)? else {
        return None;
    };
    let open = !state.types.is_open(kind);
    can_open(kind).then_some(Action::Types(TypesAction::SetOpen(kind, open)))
}

impl Root {
    pub(super) fn types_event(&mut self, message: TypesMessage, context: &ComponentContext<Self>) {
        let state = &self.state;
        let action = match message {
            TypesMessage::View(caption) => {
                let lang = state.lang;
                let chosen = caption.and_then(|caption| {
                    let mut views = VIEWS.into_iter();
                    views.find(|&(_, text)| t(lang, text) == &*caption)
                });
                // The control also reports what it was told to show.
                chosen
                    .filter(|&(kinds, _)| kinds != state.settings.extensions_by_kind)
                    .map(|(kinds, _)| Action::Types(TypesAction::ShowKinds(kinds)))
            }
            TypesMessage::Kinds(ListEvent::Select(index)) => {
                state.kind_row_highlight(index).map(highlight_action)
            }
            TypesMessage::Kinds(ListEvent::Open(index) | ListEvent::Toggle(index)) => {
                toggle_action(state, index)
            }
            TypesMessage::Kinds(ListEvent::Key(key, page)) => key_action(state, key, page),
            TypesMessage::Kinds(ListEvent::Sort(_)) => None,
        };
        if let Some(action) = action {
            self.act(action, context);
        }
    }
}

#[cfg(test)]
mod tests {
    use hawk_model::category::category_stats;

    use super::*;
    use crate::app::settings::Settings;

    fn state() -> AppState {
        let stat = |extension: &str, allocated| ExtensionStat {
            extension: extension.to_string(),
            files: 1,
            logical: allocated,
            allocated,
        };
        let (mut state, _) = AppState::new(Settings::default(), Lang::En);
        state.extensions = Arc::new(vec![stat("mp4", 9), stat("", 8), stat("mkv", 7)]);
        state.types_tree_changed(Arc::new(category_stats(&state.extensions)));
        state
    }

    fn press(state: &mut AppState, key: ListKey) -> Option<usize> {
        if let Some(action) = key_action(state, key, 5) {
            state.handle(action);
        }
        state.marked_kind_row()
    }

    #[test]
    fn keys_walk_through_kinds_and_their_extensions() {
        let mut state = state();
        let go = |key| ListKey::Move(key);
        assert_eq!(press(&mut state, go(Key::Down)), Some(0));
        assert_eq!(state.highlight, Some(Highlight::Kind(Category::Videos)));
        assert_eq!(press(&mut state, go(Key::Right)), Some(0));
        assert_eq!(state.types.rows.len(), 4);
        assert_eq!(press(&mut state, go(Key::Right)), Some(1));
        assert_eq!(press(&mut state, go(Key::Down)), Some(2));
        assert_eq!(state.highlight, Some(Highlight::Extension("mkv".into())));
        assert_eq!(press(&mut state, ListKey::Activate), Some(2));
        assert_eq!(press(&mut state, go(Key::Left)), Some(0));
        assert_eq!(press(&mut state, go(Key::Left)), Some(0));
        assert_eq!(state.types.rows.len(), 2);
        // Files without an extension have nothing to open.
        assert_eq!(press(&mut state, go(Key::End)), Some(1));
        assert_eq!(press(&mut state, ListKey::Activate), Some(1));
        assert_eq!(press(&mut state, go(Key::Right)), Some(1));
        assert_eq!(state.types.rows.len(), 2);
    }

    #[test]
    fn rows_have_keys_of_their_own() {
        let mut state = state();
        state.handle(Action::Types(TypesAction::SetOpen(Category::Videos, true)));
        let source = KindSource {
            lang: Lang::En,
            whole: 24,
            types: state.types.clone(),
            extensions: Arc::clone(&state.extensions),
        };
        let keys: std::collections::HashSet<u32> =
            (0..source.count()).map(|index| source.key(index)).collect();
        assert_eq!(keys.len(), 4);
        let rows: Vec<_> = (0..source.count())
            .map(|index| source.content(index))
            .map(|row| (row.text, row.depth, row.expanded))
            .collect();
        assert_eq!(
            rows,
            [
                ("Videos".to_string(), 0, Some(true)),
                (".mp4".to_string(), 1, None),
                (".mkv".to_string(), 1, None),
                ("(no extension)".to_string(), 0, None),
            ]
        );
    }
}
