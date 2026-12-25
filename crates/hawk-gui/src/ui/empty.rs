//! The view of the cleanup tab with the folders that hold no files.

use std::rc::Rc;
use std::sync::Arc;

use hawk_model::Tree;
use hawk_model::empty::EmptyFolders;
use windows_reactor::*;

use super::chrome::entry_menu;
use super::cleanup::{CleanupMessage, small};
use super::list::{CellContent, ListEvent, ListInput, RowContent, RowList, Rows};
use super::lists::{
    Cached, FOLDER, MODIFIED, NoRows, Parts, address, blank, input, plain, with_marks,
};
use super::pages::{LEAST_LIST, NOTE_HEIGHT};
use super::root::{Message, Root, Ui};
use crate::app::columns::{NameRoom, Room};
use crate::app::i18n::{self, Lang, Text, fill, t};
use crate::app::state::AppState;
use crate::app::view::marks_signs;

/// The number of folders inside. Its title is wider than the numbers.
const INSIDE: Room = Room::new(100.0, 84.0, 2);

/// The rows of the list.
pub(super) struct EmptySource {
    rows: Cached,
}

impl EmptySource {
    pub(super) fn new() -> Self {
        Self {
            rows: Cached::new(),
        }
    }

    /// Brings the rows up to date after every action; must be cheap when nothing changed.
    pub(super) fn refresh(&mut self, state: &AppState) {
        let lang = state.lang;
        let empty = &state.cleanup.empty;
        self.rows.renew(
            (state.tree_revision, address(empty), lang),
            || match &state.tree {
                Some(tree) => Rc::new(EmptyRows {
                    lang,
                    tree: Arc::clone(tree),
                    empty: Arc::clone(empty),
                }),
                None => Rc::new(NoRows),
            },
        );
    }

    fn input(&self, state: &AppState, context: &ViewContext<Root>) -> ListInput {
        let lang = state.lang;
        let selected = selected(state);
        let parts = Parts {
            name: Text::ViewEmpty,
            empty: reason_for_nothing(state).map_or_else(String::new, |text| t(lang, text).into()),
            columns: vec![
                plain(lang, Text::ColumnName, None),
                plain(lang, Text::ColumnInside, Some(INSIDE)),
                plain(lang, Text::ColumnModified, Some(MODIFIED)),
                plain(lang, Text::ColumnPath, Some(FOLDER)),
            ],
            name_room: NameRoom::Share(0.36),
            selected,
            reveal: 0,
            menu: entry_menu(state, selected.is_some(), context),
            on_event: context
                .callback(|event: ListEvent| Message::Cleanup(CleanupMessage::Empty(event))),
        };
        input(lang, &self.rows, self.rows.revision, parts)
    }
}

/// The row of the selected entry.
pub(super) fn selected(state: &AppState) -> Option<usize> {
    let selected = state.selected?;
    let mut entries = state.cleanup.empty.entries.iter();
    entries.position(|entry| entry.id == selected)
}

/// What an empty list says; `None` while there is nothing to say.
fn reason_for_nothing(state: &AppState) -> Option<Text> {
    let cleanup = &state.cleanup;
    if state.is_partial() {
        Some(Text::EmptyPartial)
    } else if state.tree.is_none() || cleanup.finding_empty {
        None
    } else if cleanup.empty_failed {
        Some(Text::InternalError)
    } else if cleanup.empty.lost {
        Some(Text::EmptyLost)
    } else if cleanup.empty.in_program_place {
        Some(Text::EmptyProgramPlace)
    } else {
        Some(Text::NoEmpty)
    }
}

/// The line below the list.
fn status(state: &AppState) -> String {
    let (lang, cleanup) = (state.lang, &state.cleanup);
    let empty = &cleanup.empty;
    let listed = empty.entries.len() as u64;
    let omitted = empty.total.saturating_sub(listed);
    if cleanup.finding_empty {
        return t(lang, Text::Searching).to_string();
    }
    let mut parts = Vec::new();
    if omitted > 0 {
        parts.push(fill(lang, Text::OldOmitted, &[&i18n::count(omitted)]));
    }
    // An empty list says this itself.
    if empty.lost && listed > 0 {
        parts.push(t(lang, Text::EmptyLost).to_string());
    }
    parts.join(" ")
}

struct EmptyRows {
    lang: Lang,
    tree: Arc<Tree>,
    empty: Arc<EmptyFolders>,
}

impl Rows for EmptyRows {
    fn count(&self) -> usize {
        self.empty.entries.len()
    }

    fn key(&self, index: usize) -> u32 {
        let entry = self.empty.entries.get(index);
        entry.map_or(u32::MAX, |entry| entry.id.0)
    }

    fn content(&self, index: usize) -> RowContent {
        let Some(entry) = self.empty.entries.get(index) else {
            return blank();
        };
        let path = |id| String::from_utf16_lossy(&self.tree.path_wide(id));
        let whole = path(entry.id);
        let folder = self.tree.parent(entry.id).map(path).unwrap_or_default();
        let inside = i18n::count(entry.folders);
        let modified = i18n::date(self.tree.modified(entry.id));
        let flags = self.tree.flags(entry.id);
        let title = |text| t(self.lang, text);
        RowContent {
            description: format!(
                "{whole}, {}: {inside}, {}: {modified}",
                title(Text::ColumnInside),
                title(Text::ColumnModified)
            ),
            details: Some(with_marks(&whole, self.lang, flags)),
            text: self.tree.name_lossy(entry.id),
            note: marks_signs(flags),
            cells: vec![
                CellContent::Text(inside),
                CellContent::Text(modified),
                CellContent::Path(folder),
            ],
            ..blank()
        }
    }
}

pub(super) fn page(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    let list = component::<RowList>("empty", ui.cleanup.empty.input(state, context));
    Grid::new()
        .rows([
            GridLength::Auto,
            GridLength::STAR.min(LEAST_LIST),
            GridLength::Auto,
        ])
        .children((
            ScrollViewer::new()
                .max_height(NOTE_HEIGHT)
                .content(small(t(state.lang, Text::EmptyHelp))),
            Border::new().grid_row(1).content(list),
            // The explanation scrolls, so that the list keeps its place.
            ScrollViewer::new()
                .grid_row(2)
                .max_height(NOTE_HEIGHT)
                .content(
                    small(&status(state)).automation_live_setting(AutomationLiveSetting::Polite),
                ),
        ))
        .into()
}

#[cfg(test)]
mod tests {
    use hawk_model::NodeKind;
    use hawk_model::empty::empty_folders;

    use super::*;
    use crate::app::settings::Settings;
    use crate::app::test_support::{add, sample};

    fn state_with(tree: Tree) -> AppState {
        let (mut state, _) = AppState::new(Settings::default(), Lang::En);
        state.cleanup.empty = Arc::new(empty_folders(&tree, 1000));
        state.tree = Some(Arc::new(tree));
        state.complete = true;
        state
    }

    #[test]
    fn a_row_tells_name_number_and_path() {
        let mut tree = sample("C:\\data");
        let top = tree.root();
        let outer = add(&mut tree, top, "outer", NodeKind::Dir, 0, 1);
        add(&mut tree, outer, "inner", NodeKind::Dir, 0, 1);
        let mut state = state_with(tree);
        let mut source = EmptySource::new();
        source.refresh(&state);
        assert_eq!(source.rows.rows.count(), 1);
        assert_eq!(source.rows.rows.key(0), outer.0);
        let content = source.rows.rows.content(0);
        assert_eq!(content.text, "outer");
        assert!(content.description.starts_with("C:\\data\\outer, "));
        assert!(matches!(&content.cells[0], CellContent::Text(text) if text == "1"));
        assert!(matches!(&content.cells[2], CellContent::Path(text) if text == "C:\\data"));
        assert_eq!(selected(&state), None);
        state.selected = Some(outer);
        assert_eq!(selected(&state), Some(0));
    }

    #[test]
    fn says_why_nothing_is_listed() {
        let mut state = state_with(sample("C:\\data"));
        assert_eq!(reason_for_nothing(&state), Some(Text::NoEmpty));
        state.cleanup.finding_empty = true;
        assert_eq!(reason_for_nothing(&state), None);
        state.cleanup.finding_empty = false;
        state.cleanup.empty_failed = true;
        assert_eq!(reason_for_nothing(&state), Some(Text::InternalError));
        state.complete = false;
        assert_eq!(reason_for_nothing(&state), Some(Text::EmptyPartial));
        let state = state_with(sample("C:\\Windows"));
        assert_eq!(reason_for_nothing(&state), Some(Text::EmptyProgramPlace));
    }
}
