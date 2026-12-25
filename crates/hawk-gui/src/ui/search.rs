//! The search tab: a field, a choice of files or folders, and the list of matches.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use hawk_model::Tree;
use hawk_model::search::Found;
use windows_reactor::*;

use super::chrome::entry_menu;
use super::list::{CellContent, ListEvent, ListInput, RowContent, RowList, Rows};
use super::lists::{
    ALLOCATED, Cached, MODIFIED, NoRows, Parts, address, blank, input, plain, swatch, with_marks,
};
use super::pages::{LEAST_LIST, NOTE_HEIGHT};
use super::root::{Message, Root, Ui};
use super::smoke;
use crate::app::columns::{NameRoom, Room};
use crate::app::i18n::{Lang, Text, t};
use crate::app::search::{KINDS, SearchAction};
use crate::app::state::{Action, AppState, Tab};
use crate::app::view::{entry_cells, marks_signs};

/// Where a match is says more than its date, so the date goes first when the space runs out.
const FOLDER: Room = Room::new(300.0, 160.0, 1);
const DATE: Room = Room {
    give_up: 2,
    ..MODIFIED
};

/// How often and how long to wait for the field of a tab that was just opened: it can take
/// the focus only after it was drawn.
const FOCUS_ATTEMPTS: u32 = 20;
const FOCUS_PAUSE: Duration = Duration::from_millis(50);

pub(crate) enum SearchMessage {
    /// `Ctrl+F`: shows the tab and puts the cursor into the field.
    Open,
    /// Tries to focus the field; the number of attempts left after this one.
    Focus(u32),
    /// The answer to an attempt.
    Focused {
        done: bool,
        left: u32,
    },
    Text(Rc<str>),
    /// The position of the chosen kind.
    Kinds(Option<usize>),
    List(ListEvent),
}

pub(crate) struct SearchSource {
    rows: Cached,
    field: ElementRef<TextBox>,
    /// The next attempt to focus the field. Dropping it cancels that.
    retry: Option<ComponentTimer>,
}

impl SearchSource {
    pub(crate) fn new() -> Self {
        Self {
            rows: Cached::new(),
            field: ElementRef::new(),
            retry: None,
        }
    }

    /// Brings the rows up to date after every action; costs nothing when nothing changed.
    pub(crate) fn refresh(&mut self, state: &AppState) {
        let lang = state.lang;
        let found = state.search.found.as_ref();
        let stamp = (state.tree_revision, found.map_or(0, address), lang);
        self.rows
            .renew(stamp, || match (state.tree.as_ref(), found) {
                (Some(tree), Some(found)) => Rc::new(MatchSource {
                    lang,
                    tree: Arc::clone(tree),
                    found: Arc::clone(found),
                }),
                _ => Rc::new(NoRows),
            });
    }

    fn input(&self, state: &AppState, context: &ViewContext<Root>) -> ListInput {
        let lang = state.lang;
        let selected = selected_match(state);
        let parts = Parts {
            name: Text::SearchTab,
            empty: state.search_empty_text().to_string(),
            columns: vec![
                plain(lang, Text::ColumnName, None),
                plain(lang, Text::ColumnAllocated, Some(ALLOCATED)),
                plain(lang, Text::ColumnModified, Some(DATE)),
                plain(lang, Text::ColumnPath, Some(FOLDER)),
            ],
            name_room: NameRoom::Share(0.36),
            selected,
            reveal: 0,
            // Not for an entry that was selected elsewhere and is not marked here.
            menu: entry_menu(
                state,
                selected.is_some() || state.selected.is_none(),
                context,
            ),
            on_event: context
                .callback(|event: ListEvent| Message::Search(SearchMessage::List(event))),
        };
        input(lang, &self.rows, self.rows.revision, parts)
    }
}

/// The row of the selected entry in the list of matches.
fn selected_match(state: &AppState) -> Option<usize> {
    let selected = state.selected?;
    let found = state.search.found.as_ref()?;
    found.entries.iter().position(|&id| id == selected)
}

struct MatchSource {
    lang: Lang,
    tree: Arc<Tree>,
    found: Arc<Found>,
}

impl Rows for MatchSource {
    fn count(&self) -> usize {
        self.found.entries.len()
    }

    fn key(&self, index: usize) -> u32 {
        self.found.entries.get(index).map_or(u32::MAX, |id| id.0)
    }

    fn content(&self, index: usize) -> RowContent {
        let Some(&id) = self.found.entries.get(index) else {
            return blank();
        };
        let cells = entry_cells(self.lang, &self.tree, id);
        let flags = self.tree.flags(id);
        let folder = self
            .tree
            .parent(id)
            .map(|parent| String::from_utf16_lossy(&self.tree.path_wide(parent)))
            .unwrap_or_default();
        let color = swatch(&hawk_treemap::extension_of(&cells.name));
        RowContent {
            swatch: (!cells.is_folder).then_some(color),
            details: Some(with_marks(&cells.name, self.lang, flags)),
            description: format!("{}, {folder}", cells.accessible),
            note: marks_signs(flags),
            text: if cells.is_folder {
                format!("\u{1F4C1} {}", cells.name)
            } else {
                cells.name
            },
            cells: vec![
                CellContent::Text(cells.allocated),
                CellContent::Text(cells.modified),
                CellContent::Path(folder),
            ],
            ..blank()
        }
    }
}

pub(crate) fn page(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let small = |text: &str| {
        TextBlock::new()
            .text(text)
            .font_size(12.0)
            .margin(Thickness::uniform(6.0))
            .text_wrapping(TextWrapping::Wrap)
    };
    let field = TextBox::new()
        .element_ref(&ui.search.field)
        .text(&state.search.text)
        .placeholder_text(t(lang, Text::SearchHint))
        .automation_name(t(lang, Text::SearchHint))
        .on_text_changed(
            context.callback(|text: Rc<str>| Message::Search(SearchMessage::Text(text))),
        );
    let kind = KINDS
        .into_iter()
        .position(|(kinds, _)| kinds == state.search.kinds);
    let choice = ComboBox::new()
        .grid_column(1)
        .automation_name(t(lang, Text::SearchKinds))
        .items_source(KINDS.map(|(_, text)| t(lang, text)))
        .selected_index(kind)
        .on_selection_changed(
            context.callback(|index: Option<usize>| Message::Search(SearchMessage::Kinds(index))),
        );
    let head = Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(6.0)
        .margin(Thickness::new(6.0, 6.0, 6.0, 0.0))
        .children((field, choice));
    let list = component::<RowList>("search", ui.search.input(state, context));
    Grid::new()
        .rows([
            GridLength::Auto,
            GridLength::Auto,
            GridLength::STAR.min(LEAST_LIST),
            GridLength::Auto,
        ])
        .children((
            head,
            ScrollViewer::new()
                .grid_row(1)
                .max_height(NOTE_HEIGHT)
                .content(small(t(lang, Text::SearchHelp))),
            Border::new().grid_row(2).content(list),
            // Like the help, it must not push the list away in a small window.
            ScrollViewer::new()
                .grid_row(3)
                .max_height(NOTE_HEIGHT)
                .content(
                    small(&state.search_summary())
                        .automation_live_setting(AutomationLiveSetting::Polite),
                ),
        ))
        .into()
}

impl Root {
    pub(super) fn search_event(
        &mut self,
        message: SearchMessage,
        context: &ComponentContext<Self>,
    ) {
        match message {
            SearchMessage::Open => {
                self.act(Action::ShowTab(Tab::Search), context);
                self.focus_search(FOCUS_ATTEMPTS, context);
            }
            SearchMessage::Focus(left) => self.focus_search(left, context),
            SearchMessage::Focused { done, left } => {
                if done {
                    self.ui.search.retry = None;
                    if self.is_smoke() {
                        smoke::report_search_focus();
                    }
                } else {
                    self.retry_focus(left, context);
                }
            }
            SearchMessage::Text(text) => {
                // The field also reports what it was told to show.
                if *text != *self.state.search.text {
                    let action = SearchAction::SetText(text.to_string());
                    self.act(Action::Search(action), context);
                }
            }
            SearchMessage::Kinds(index) => {
                let kinds = index.and_then(|index| KINDS.get(index)).copied();
                if let Some((kinds, _)) = kinds
                    && kinds != self.state.search.kinds
                {
                    self.act(Action::Search(SearchAction::SetKinds(kinds)), context);
                }
            }
            SearchMessage::List(event) => {
                let found = self.state.search.found.clone().unwrap_or_default();
                let count = found.entries.len();
                let entry = |index: usize| found.entries.get(index).copied();
                self.entry_event(event, selected_match(&self.state), count, entry, context);
            }
        }
    }

    fn focus_search(&mut self, left: u32, context: &ComponentContext<Self>) {
        // The user may have gone on to another tab or to a dialog meanwhile.
        if self.state.tab != Tab::Search || self.state.dialog.is_some() {
            self.ui.search.retry = None;
            return;
        }
        let answer =
            context.callback(move |done| Message::Search(SearchMessage::Focused { done, left }));
        let asked = self
            .ui
            .search
            .field
            .request_focus_result(move |result| answer.call(result.unwrap_or(false)));
        if !asked {
            self.retry_focus(left, context);
        }
    }

    fn retry_focus(&mut self, left: u32, context: &ComponentContext<Self>) {
        self.ui.search.retry = left.checked_sub(1).map(|left| {
            context.set_local_timeout(FOCUS_PAUSE, move || {
                Message::Search(SearchMessage::Focus(left))
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::columns::layout;

    #[test]
    fn a_narrow_list_keeps_the_folder_longer_than_the_date() {
        let shown = |width: f64| -> Vec<usize> {
            let layout = layout(width, NameRoom::Share(0.36), &[ALLOCATED, DATE, FOLDER]);
            layout.shown.iter().map(|&(position, _)| position).collect()
        };
        assert_eq!(shown(900.0), [0, 1, 2]);
        // The panel in a window of 1280, and in one of 800 pixels.
        assert_eq!(shown(470.0), [0, 2]);
        assert_eq!(shown(290.0), [0]);
    }
}
