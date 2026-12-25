//! The changes tab: the saved snapshots, or what differs from one of them.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use hawk_model::Tree;
use hawk_model::diff::{Diff, DiffId, DiffKind, Presence};
use windows_reactor::*;

use super::chrome::entry_menu;
use super::keys::{ListKey, moved};
use super::list::{CellContent, EXPANDER_QUIET, ListEvent, ListInput, RowContent, RowList, Rows};
use super::lists::{ALLOCATED, Cached, NoRows, Parts, address, blank, index_key, input, plain};
use super::root::{Message, Root, Ui};
use crate::app::changes::{ChangesAction, Comparison, StoredSnapshot, change_text, is_same_kind};
use crate::app::columns::{NameRoom, Room};
use crate::app::i18n::{self, Lang, Text, fill, t};
use crate::app::state::{Action, AppState};

/// The change stays when the space runs out; it follows from the other two sizes.
const AFTER: Room = Room::new(80.0, 72.0, 1);
const BEFORE: Room = Room::new(80.0, 72.0, 2);
/// Long explanations scroll, so that the list keeps its place.
const HELP_HEIGHT: f64 = 84.0;

/// Each list has its own message, so that a late event of one cannot act on the other.
pub(crate) enum ChangesMessage {
    Stored(ListEvent),
    Changed(ListEvent),
}

/// The rows of the lists of this tab.
pub(crate) struct ChangesSource {
    stored: Cached,
    changed: Cached,
    /// The last use of an expander. It exchanges the rows, so that a double click would hit
    /// another expander the second time.
    toggled: Option<Instant>,
}

impl ChangesSource {
    pub(crate) fn new() -> Self {
        Self {
            stored: Cached::new(),
            changed: Cached::new(),
            toggled: None,
        }
    }

    /// Brings the rows up to date after every action; must be cheap when nothing changed.
    pub(crate) fn refresh(&mut self, state: &AppState) {
        let lang = state.lang;
        let changes = &state.changes;
        self.stored.renew((0, address(&changes.stored), lang), || {
            Rc::new(StoredSource {
                lang,
                snapshots: Arc::clone(&changes.stored),
            })
        });
        let comparison = changes.comparison.as_ref();
        let rows = comparison.map_or(0, |comparison| address(&comparison.rows));
        self.changed
            .renew((state.tree_revision, rows, lang), || match comparison {
                Some(comparison) => Rc::new(ChangeSource {
                    lang,
                    diff: Arc::clone(&comparison.diff),
                    rows: Arc::clone(&comparison.rows),
                }),
                None => Rc::new(NoRows),
            });
    }
}

struct StoredSource {
    lang: Lang,
    snapshots: Arc<Vec<StoredSnapshot>>,
}

impl Rows for StoredSource {
    fn count(&self) -> usize {
        self.snapshots.len()
    }

    fn key(&self, index: usize) -> u32 {
        index_key(index)
    }

    fn content(&self, index: usize) -> RowContent {
        let Some(snapshot) = self.snapshots.get(index) else {
            return blank();
        };
        let time = snapshot.info.taken;
        let accuracy = if snapshot.info.estimated {
            Text::SnapshotEstimated
        } else {
            Text::SnapshotExact
        };
        let accuracy = t(self.lang, accuracy);
        let size = i18n::size(snapshot.len);
        RowContent {
            description: format!(
                "{}: {}, {accuracy}, {}: {size}",
                t(self.lang, Text::SnapshotTaken),
                i18n::full_date(time),
                t(self.lang, Text::ColumnFileSize),
            ),
            text: i18n::date(time),
            note: Some(accuracy.to_string()),
            cells: vec![CellContent::Text(size)],
            ..blank()
        }
    }
}

struct ChangeSource {
    lang: Lang,
    diff: Arc<Diff>,
    rows: Arc<Vec<DiffId>>,
}

impl Rows for ChangeSource {
    fn count(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, index: usize) -> u32 {
        self.rows.get(index).map_or(u32::MAX, |id| id.0)
    }

    fn content(&self, index: usize) -> RowContent {
        let Some(&id) = self.rows.get(index) else {
            return blank();
        };
        let Some(entry) = self.diff.entry(id) else {
            return blank();
        };
        let lang = self.lang;
        let name = match entry.kind {
            DiffKind::SmallFiles => t(lang, Text::SmallFilesRow).to_string(),
            DiffKind::File => String::from_utf16_lossy(&self.diff.name_wide(id)),
            DiffKind::Folder => {
                let mut name = String::from_utf16_lossy(&self.diff.name_wide(id));
                // The name of a drive ends with one already.
                if !name.ends_with('\\') {
                    name.push('\\');
                }
                name
            }
        };
        let presence = match entry.presence {
            Presence::Both => None,
            Presence::OnlyAfter => Some(t(lang, Text::ChangeNew)),
            Presence::OnlyBefore => Some(t(lang, Text::ChangeGone)),
        };
        let before = i18n::size(entry.before);
        let after = i18n::size(entry.after);
        let change = change_text(&entry);
        let mut description = name.clone();
        if let Some(presence) = presence {
            description = format!("{description}, {presence}");
        }
        for (title, value) in [
            (Text::ColumnChange, &change),
            (Text::ColumnBefore, &before),
            (Text::ColumnAfter, &after),
        ] {
            description = format!("{description}, {}: {value}", t(lang, title));
        }
        RowContent {
            in_tree: true,
            // Closed, because a folder opens in place of the list, not below its row.
            expanded: (entry.kind == DiffKind::Folder).then_some(false),
            text: name,
            note: presence.map(str::to_string),
            cells: vec![
                CellContent::Text(before),
                CellContent::Text(after),
                CellContent::Text(change),
            ],
            description,
            ..blank()
        }
    }
}

fn can_save(state: &AppState) -> bool {
    state.tree.is_some() && !state.is_partial() && !state.is_busy() && !state.changes.saving
}

/// The results of a cancelled scan can be compared too, with a warning.
fn can_compare(state: &AppState) -> bool {
    state.tree.is_some() && !state.is_busy() && !state.changes.comparing
}

/// Whether the marked row is also the selected entry of the current tree, on which the keys
/// and the context menu act. A row may be gone, or stand for several small files.
fn on_entry(state: &AppState) -> bool {
    let (Some(tree), Some(selected), Some(comparison)) =
        (&state.tree, state.selected, &state.changes.comparison)
    else {
        return false;
    };
    let marked = comparison.selected.and_then(|row| comparison.rows.get(row));
    marked.is_some_and(|&id| {
        let diff = &comparison.diff;
        diff.entry(id)
            .is_some_and(|entry| {
                entry.kind != DiffKind::SmallFiles && is_same_kind(entry.kind, tree, selected)
            })
            // Without the root, which is the same place even if it was typed differently.
            && diff
                .path_components(id)
                .iter()
                .skip(1)
                .eq(tree.path_components(selected).iter().skip(1))
    })
}

/// The path of the folder whose entries are listed.
fn folder_text(comparison: &Comparison, tree: Option<&Tree>) -> String {
    let names = comparison.diff.path_components(comparison.folder);
    // The root above several drives is no folder, so it shows only when it is the one.
    let is_label = names.len() > 1 && tree.is_some_and(Tree::is_joined);
    path_text(names.get(usize::from(is_label)..).unwrap_or_default())
}

fn path_text(names: &[Vec<u16>]) -> String {
    let mut path = String::new();
    for name in names {
        if !path.is_empty() && !path.ends_with('\\') {
            path.push('\\');
        }
        path.push_str(&String::from_utf16_lossy(name));
    }
    path
}

pub(crate) fn page(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    match &state.changes.comparison {
        Some(comparison) => compared(state, comparison, ui, context),
        None => snapshots(state, ui, context),
    }
}

fn line(text: &str) -> TextBlock {
    TextBlock::new()
        .text(text)
        .font_size(12.0)
        .text_wrapping(TextWrapping::Wrap)
}

/// A button that sends this action, or a disabled one if there is none.
fn button(
    lang: Lang,
    text: Text,
    action: Option<fn() -> ChangesAction>,
    context: &ViewContext<Root>,
) -> Button {
    let button = Button::new()
        .automation_name(t(lang, text))
        .content(line(t(lang, text)))
        .is_enabled(action.is_some());
    match action {
        Some(action) => {
            button.on_click(context.callback(move |()| Message::Act(Action::Changes(action()))))
        }
        None => button,
    }
}

/// Two buttons that share the width of the panel, and a text below them.
fn head((first, second): (Button, Button), text: TextBlock) -> StackPanel {
    StackPanel::new()
        .spacing(6.0)
        .margin(Thickness::uniform(6.0))
        .children((
            Grid::new()
                .columns([GridLength::STAR, GridLength::STAR])
                .column_spacing(6.0)
                .children((
                    first.horizontal_alignment(HorizontalAlignment::Stretch),
                    second
                        .grid_column(1)
                        .horizontal_alignment(HorizontalAlignment::Stretch),
                )),
            text.automation_live_setting(AutomationLiveSetting::Polite),
        ))
}

fn snapshots(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let changes = &state.changes;
    let marked = changes
        .stored_selected
        .filter(|&index| index < changes.stored.len());
    let compare = Button::new()
        .automation_name(t(lang, Text::CompareNow))
        .content(line(t(lang, Text::CompareNow)))
        .is_enabled(marked.is_some() && can_compare(state))
        .on_click(context.callback(|()| Message::Changes(ChangesMessage::Stored(ACTIVATE))));
    let save = can_save(state).then_some((|| ChangesAction::Save) as fn() -> ChangesAction);
    let progress = if changes.saving {
        t(lang, Text::SavingSnapshot)
    } else if changes.comparing {
        t(lang, Text::Comparing)
    } else {
        ""
    };
    let source = &ui.changes.stored;
    let list = ListInput {
        name: t(lang, Text::Snapshots).to_string(),
        empty_text: t(lang, Text::NoSnapshots).to_string(),
        columns: Rc::new(vec![
            plain(lang, Text::ColumnTaken, None),
            plain(lang, Text::ColumnFileSize, Some(ALLOCATED)),
        ]),
        name_room: NameRoom::Share(0.5),
        rows: Rc::clone(&source.rows),
        revision: source.revision,
        epoch: source.revision,
        selected: marked,
        reveal: 0,
        // A snapshot is no entry of the tree, so the usual commands do not apply.
        menu: None,
        on_event: context.callback(|event| Message::Changes(ChangesMessage::Stored(event))),
    };
    Grid::new()
        .rows([GridLength::Auto, GridLength::STAR])
        .children((
            head(
                (button(lang, Text::SaveSnapshot, save, context), compare),
                line(progress),
            ),
            Border::new()
                .grid_row(1)
                .content(component::<RowList>("snapshots", list)),
        ))
        .into()
}

/// What the button "compare" does: the same as Enter in the list.
const ACTIVATE: ListEvent = ListEvent::Key(ListKey::Activate, 1);

fn compared(
    state: &AppState,
    comparison: &Comparison,
    ui: &Ui,
    context: &ViewContext<Root>,
) -> View {
    let lang = state.lang;
    let diff = &comparison.diff;
    let folder = folder_text(comparison, state.tree.as_deref());
    let change = diff
        .entry(comparison.folder)
        .map(|entry| change_text(&entry))
        .unwrap_or_default();
    let taken = i18n::full_date(comparison.snapshot.info.taken);
    let summary = fill(lang, Text::ChangeSummary, &[&change, &taken]);
    let up = diff
        .parent(comparison.folder)
        .is_some()
        .then_some((|| ChangesAction::Up) as fn() -> ChangesAction);

    let parts = Parts {
        name: Text::Changes,
        empty: t(lang, Text::NoChanges).to_string(),
        columns: vec![
            plain(lang, Text::ColumnName, None),
            plain(lang, Text::ColumnBefore, Some(BEFORE)),
            plain(lang, Text::ColumnAfter, Some(AFTER)),
            plain(lang, Text::ColumnChange, Some(ALLOCATED)),
        ],
        name_room: NameRoom::Share(0.41),
        selected: comparison.selected,
        reveal: 0,
        menu: entry_menu(state, on_entry(state), context),
        on_event: context.callback(|event| Message::Changes(ChangesMessage::Changed(event))),
    };
    let source = &ui.changes.changed;
    let list = input(lang, source, source.revision, parts);

    let mut notes: Vec<View> = Vec::new();
    if diff.mixed_accuracy {
        notes.push(line(t(lang, Text::MixedAccuracy)).into());
    }
    if diff.incomplete {
        notes.push(line(t(lang, Text::IncompleteComparison)).into());
    }
    notes.push(line(t(lang, Text::RenamedHelp)).into());
    Grid::new()
        .rows([GridLength::Auto, GridLength::STAR, GridLength::Auto])
        .children((
            head(
                (
                    button(
                        lang,
                        Text::BackToSnapshots,
                        Some(|| ChangesAction::CloseComparison),
                        context,
                    ),
                    button(lang, Text::UpFolder, up, context),
                ),
                line(&format!("{folder}: {summary}")),
            ),
            Border::new()
                .grid_row(1)
                .content(component::<RowList>("changes", list)),
            ScrollViewer::new()
                .grid_row(2)
                .max_height(HELP_HEIGHT)
                .content(
                    StackPanel::new()
                        .spacing(4.0)
                        .margin(Thickness::uniform(6.0))
                        .children(notes),
                ),
        ))
        .into()
}

impl Root {
    pub(super) fn changes_event(
        &mut self,
        message: ChangesMessage,
        context: &ComponentContext<Self>,
    ) {
        let action = match message {
            ChangesMessage::Stored(event) => self.stored_event(event),
            // Keys only copy and describe: `Del` in a list about the past would be too easy to
            // mistake. The context menu offers more if the entry still exists.
            ChangesMessage::Changed(ListEvent::Key(
                key @ (ListKey::CopyPath | ListKey::Details),
                _,
            )) => {
                if on_entry(&self.state) {
                    self.key(key, context);
                }
                None
            }
            ChangesMessage::Changed(ListEvent::Toggle(_)) if self.is_double_toggle() => None,
            ChangesMessage::Changed(event) => self.changed_event(event),
        };
        if let Some(action) = action {
            self.act(Action::Changes(action), context);
        }
    }

    fn is_double_toggle(&mut self) -> bool {
        let last = self.ui.changes.toggled.replace(Instant::now());
        last.is_some_and(|last| last.elapsed() < EXPANDER_QUIET)
    }

    fn stored_event(&self, event: ListEvent) -> Option<ChangesAction> {
        let changes = &self.state.changes;
        if changes.comparison.is_some() {
            return None;
        }
        let compare = |index: usize| {
            (index < changes.stored.len() && can_compare(&self.state))
                .then_some(ChangesAction::Compare(index))
        };
        match event {
            ListEvent::Select(index) => Some(ChangesAction::SelectStored(index)),
            ListEvent::Open(index) => compare(index),
            ListEvent::Key(ListKey::Activate, _) => compare(changes.stored_selected?),
            ListEvent::Key(ListKey::Move(key), page) => {
                moved(key, changes.stored_selected, changes.stored.len(), page)
                    .map(ChangesAction::SelectStored)
            }
            ListEvent::Key(..) | ListEvent::Toggle(_) | ListEvent::Sort(_) => None,
        }
    }

    fn changed_event(&self, event: ListEvent) -> Option<ChangesAction> {
        let comparison = self.state.changes.comparison.as_ref()?;
        let enter = |index: usize| {
            let entry = comparison.diff.entry(*comparison.rows.get(index)?)?;
            (entry.kind == DiffKind::Folder).then_some(ChangesAction::Enter(index))
        };
        match event {
            ListEvent::Select(index) => Some(ChangesAction::SelectRow(index)),
            ListEvent::Open(index) | ListEvent::Toggle(index) => enter(index),
            ListEvent::Key(ListKey::Activate, _) => enter(comparison.selected?),
            ListEvent::Key(ListKey::GoUp, _) => Some(ChangesAction::Up),
            ListEvent::Key(ListKey::Move(key), page) => {
                moved(key, comparison.selected, comparison.rows.len(), page)
                    .map(ChangesAction::SelectRow)
            }
            ListEvent::Key(..) | ListEvent::Sort(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_have_one_separator_after_a_drive() {
        let names = |names: &[&str]| -> Vec<Vec<u16>> {
            let names = names.iter();
            names.map(|name| name.encode_utf16().collect()).collect()
        };
        assert_eq!(path_text(&names(&["C:\\", "a", "b"])), "C:\\a\\b");
        assert_eq!(path_text(&names(&["C:\\work", "a"])), "C:\\work\\a");
        assert_eq!(path_text(&[]), "");
    }
}
