//! The cleanup tab: the hints, old files, build output and empty folders, one of them at a
//! time.

use std::rc::Rc;
use std::sync::Arc;

use hawk_model::age::OldEntries;
use hawk_model::artifacts::{ArtifactKind, Project};
use hawk_model::{NodeId, Tree};
use windows_reactor::*;

use super::chrome::entry_menu;
use super::empty::{self, EmptySource};
use super::keys::{ListKey, moved};
use super::list::{CellContent, Column, ListEvent, ListInput, RowContent, RowList, Rows};
use super::lists::{
    ALLOCATED, Cached, MODIFIED, NoRows, Parts, address, blank, index_key, input, plain, with_marks,
};
use super::pages::{LEAST_LIST, NOTE_HEIGHT, hints};
use super::root::{Message, Root, Ui};
use crate::app::cleanup::{CleanupAction, CleanupView, OldAge, age_title, artifact_texts};
use crate::app::columns::{NameRoom, Room};
use crate::app::i18n::{self, Lang, Text, fill, t};
use crate::app::state::{Action, AppState, Origin};
use crate::app::view::marks_signs;

const VIEWS: [(CleanupView, Text); 4] = [
    (CleanupView::Hints, Text::ViewHints),
    (CleanupView::Old, Text::ViewOld),
    (CleanupView::Builds, Text::ViewBuilds),
    (CleanupView::Empty, Text::ViewEmpty),
];

/// The kind of an artifact, or when the sources of its project changed. The least width shows
/// a folder name such as `node_modules`, or the time.
const ABOUT: Room = Room::new(230.0, 120.0, 1);

pub(crate) enum CleanupMessage {
    /// The caption of the chosen view.
    View(Option<Rc<str>>),
    /// The position of the chosen age.
    Age(Option<usize>),
    Old(ListEvent),
    Builds(ListEvent),
    Empty(ListEvent),
}

/// The rows of the lists of this tab, except for the hints.
pub(crate) struct CleanupSource {
    old: Cached,
    builds: Cached,
    build_rows: Rc<Vec<BuildRow>>,
    pub(super) empty: EmptySource,
}

impl CleanupSource {
    pub(crate) fn new() -> Self {
        Self {
            old: Cached::new(),
            builds: Cached::new(),
            build_rows: Rc::default(),
            empty: EmptySource::new(),
        }
    }

    /// Brings the rows up to date after every action; must be cheap when nothing changed.
    pub(crate) fn refresh(&mut self, state: &AppState) {
        self.empty.refresh(state);
        let lang = state.lang;
        let revision = state.tree_revision;
        let tree = state.tree.as_ref();
        let old = &state.cleanup.old;
        self.old
            .renew((revision, address(old), lang), || match tree {
                Some(tree) => Rc::new(OldSource {
                    lang,
                    tree: Arc::clone(tree),
                    old: Arc::clone(old),
                }),
                None => Rc::new(NoRows),
            });
        let projects = &state.cleanup.projects;
        let mut build_rows = Rc::default();
        let changed = self
            .builds
            .renew((revision, address(projects), lang), || match tree {
                Some(tree) => {
                    build_rows = Rc::new(list_builds(projects));
                    Rc::new(BuildSource {
                        lang,
                        tree: Arc::clone(tree),
                        projects: Arc::clone(projects),
                        rows: Rc::clone(&build_rows),
                    })
                }
                None => Rc::new(NoRows),
            });
        if changed {
            self.build_rows = build_rows;
        }
    }

    /// The row of the selected entry in the list of build output.
    fn selected_build(&self, state: &AppState) -> Option<usize> {
        let selected = state.selected?;
        self.build_rows.iter().position(|row| row.node == selected)
    }

    fn old_input(&self, state: &AppState, context: &ViewContext<Root>) -> ListInput {
        let lang = state.lang;
        let selected = selected_old(state);
        let parts = Parts {
            name: Text::ViewOld,
            empty: empty_text(state, state.cleanup.finding_old, Text::NoOld),
            columns: vec![
                plain(lang, Text::ColumnPath, None),
                plain(lang, Text::ColumnAllocated, Some(ALLOCATED)),
                plain(lang, Text::ColumnNewest, Some(MODIFIED)),
            ],
            name_room: NameRoom::Share(0.5),
            selected,
            reveal: 0,
            menu: entry_menu(state, selected.is_some(), context),
            on_event: context
                .callback(|event: ListEvent| Message::Cleanup(CleanupMessage::Old(event))),
        };
        input(lang, &self.old, self.old.revision, parts)
    }

    fn builds_input(&self, state: &AppState, context: &ViewContext<Root>) -> ListInput {
        let lang = state.lang;
        let selected = self.selected_build(state);
        // The title of a project is its whole folder, and its size only that of the output:
        // nobody should delete the sources by mistake here.
        let on_artifact = selected
            .and_then(|index| self.build_rows.get(index))
            .is_some_and(|row| row.kind.is_some());
        let about = Column {
            is_text: true,
            ..plain(lang, Text::ViewBuilds, Some(ABOUT))
        };
        let parts = Parts {
            name: Text::ViewBuilds,
            empty: empty_text(state, state.cleanup.finding_projects, Text::NoBuilds),
            columns: vec![
                plain(lang, Text::ColumnPath, None),
                plain(lang, Text::ColumnAllocated, Some(ALLOCATED)),
                about,
            ],
            name_room: NameRoom::Share(0.5),
            selected,
            reveal: 0,
            menu: entry_menu(state, on_artifact, context),
            on_event: context
                .callback(|event: ListEvent| Message::Cleanup(CleanupMessage::Builds(event))),
        };
        input(lang, &self.builds, self.builds.revision, parts)
    }

    /// What to know about the marked row: how to get rid of this kind of build output, or
    /// when someone last worked on the project.
    fn build_advice(&self, state: &AppState) -> String {
        let row = self
            .selected_build(state)
            .and_then(|index| self.build_rows.get(index));
        let Some(row) = row else {
            return String::new();
        };
        match row.kind {
            Some(kind) => t(state.lang, artifact_texts(kind).1).to_string(),
            None => state
                .cleanup
                .projects
                .get(row.project)
                .and_then(|project| source_text(state.lang, project))
                .unwrap_or_default(),
        }
    }
}

/// The row of the selected entry in the list of old files.
fn selected_old(state: &AppState) -> Option<usize> {
    let selected = state.selected?;
    let mut entries = state.cleanup.old.entries.iter();
    entries.position(|entry| entry.id == selected)
}

/// What an empty list says. Only a finished scan is searched, so before that nothing is
/// known to be missing.
fn empty_text(state: &AppState, searching: bool, none: Text) -> String {
    if state.tree.is_none() || state.is_partial() || searching {
        String::new()
    } else {
        t(state.lang, none).to_string()
    }
}

fn source_text(lang: Lang, project: &Project) -> Option<String> {
    let date = i18n::full_date(project.source_modified);
    (!date.is_empty()).then(|| fill(lang, Text::SourceModified, &[&date]))
}

struct OldSource {
    lang: Lang,
    tree: Arc<Tree>,
    old: Arc<OldEntries>,
}

impl Rows for OldSource {
    fn count(&self) -> usize {
        self.old.entries.len()
    }

    fn key(&self, index: usize) -> u32 {
        let entry = self.old.entries.get(index);
        entry.map_or(u32::MAX, |entry| entry.id.0)
    }

    fn content(&self, index: usize) -> RowContent {
        let Some(entry) = self.old.entries.get(index) else {
            return blank();
        };
        let path = String::from_utf16_lossy(&self.tree.path_wide(entry.id));
        let allocated = i18n::size(self.tree.total_allocated(entry.id));
        let newest = i18n::date(entry.newest);
        let title = t(self.lang, Text::ColumnNewest);
        let flags = self.tree.flags(entry.id);
        RowContent {
            description: format!("{path}, {allocated}, {title}: {newest}"),
            details: Some(with_marks(&path, self.lang, flags)),
            text: path,
            is_path: true,
            note: marks_signs(flags),
            cells: vec![CellContent::Text(allocated), CellContent::Text(newest)],
            ..blank()
        }
    }
}

/// A row of the build output: the title of a project, or an artifact of it.
#[derive(Clone, Copy)]
struct BuildRow {
    project: usize,
    node: NodeId,
    /// `None` for the title.
    kind: Option<ArtifactKind>,
}

fn list_builds(projects: &[Project]) -> Vec<BuildRow> {
    let mut rows = Vec::new();
    for (project, found) in projects.iter().enumerate() {
        rows.push(BuildRow {
            project,
            node: found.root,
            kind: None,
        });
        rows.extend(found.artifacts.iter().map(|artifact| BuildRow {
            project,
            node: artifact.id,
            kind: Some(artifact.kind),
        }));
    }
    rows
}

struct BuildSource {
    lang: Lang,
    tree: Arc<Tree>,
    projects: Arc<Vec<Project>>,
    rows: Rc<Vec<BuildRow>>,
}

impl BuildSource {
    fn path(&self, id: NodeId) -> String {
        String::from_utf16_lossy(&self.tree.path_wide(id))
    }

    fn title(&self, project: &Project) -> RowContent {
        let path = self.path(project.root);
        let allocated = i18n::size(project.allocated);
        let mut details = with_marks(&path, self.lang, self.tree.flags(project.root));
        let mut description = format!("{path}, {allocated}");
        let source = source_text(self.lang, project).unwrap_or_default();
        if !source.is_empty() {
            // The column may be too narrow for the whole sentence.
            details.push_str(&format!("\n{source}"));
            description.push_str(&format!(", {source}"));
        }
        RowContent {
            description,
            details: Some(details),
            text: path,
            is_path: true,
            cells: vec![CellContent::Text(allocated), CellContent::Path(source)],
            ..blank()
        }
    }

    fn artifact(&self, project: &Project, id: NodeId, kind: ArtifactKind) -> RowContent {
        let path = self.path(id);
        let allocated = i18n::size(self.tree.total_allocated(id));
        let kind = t(self.lang, artifact_texts(kind).0);
        // The row above has the rest of the path.
        let short = path
            .strip_prefix(&self.path(project.root))
            .map(|rest| rest.trim_start_matches('\\'))
            .filter(|rest| !rest.is_empty())
            .unwrap_or(&path)
            .to_string();
        let details = with_marks(&path, self.lang, self.tree.flags(id));
        RowContent {
            depth: 1,
            description: format!("{path}, {kind}, {allocated}"),
            details: Some(format!("{details}\n{kind}")),
            text: short,
            is_path: true,
            cells: vec![
                CellContent::Text(allocated),
                CellContent::Path(kind.to_string()),
            ],
            ..blank()
        }
    }
}

impl Rows for BuildSource {
    fn count(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, index: usize) -> u32 {
        index_key(index)
    }

    fn content(&self, index: usize) -> RowContent {
        let Some(row) = self.rows.get(index) else {
            return blank();
        };
        let Some(project) = self.projects.get(row.project) else {
            return blank();
        };
        match row.kind {
            Some(kind) => self.artifact(project, row.node, kind),
            None => self.title(project),
        }
    }
}

pub(crate) fn page(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let captions: Vec<View> = VIEWS
        .into_iter()
        .map(|(view, text)| {
            SelectorBarItem::new()
                .text(t(lang, text))
                .is_selected(state.cleanup.view == view)
                .into()
        })
        .collect();
    let bar =
        SelectorBar::new()
            .automation_name(t(lang, Text::CleanupTab))
            .items(captions)
            .on_selected_text_changed(context.callback(|caption: Option<Rc<str>>| {
                Message::Cleanup(CleanupMessage::View(caption))
            }));
    // In a narrow panel the last captions are reached by scrolling.
    let bar = ScrollViewer::new()
        .horizontal_scroll_bar_visibility(ScrollBarVisibility::Auto)
        .vertical_scroll_bar_visibility(ScrollBarVisibility::Disabled)
        .content(bar);
    let content = match state.cleanup.view {
        CleanupView::Hints => hints(state, ui, context),
        CleanupView::Old => old(state, ui, context),
        CleanupView::Builds => builds(state, ui, context),
        CleanupView::Empty => empty::page(state, ui, context),
    };
    Grid::new()
        .rows([GridLength::Auto, GridLength::STAR])
        .children((bar, Border::new().grid_row(1).content(content)))
        .into()
}

pub(super) fn small(text: &str) -> TextBlock {
    TextBlock::new()
        .text(text)
        .font_size(12.0)
        .margin(Thickness::uniform(6.0))
        .text_wrapping(TextWrapping::Wrap)
}

fn old(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let age = OldAge::ALL
        .into_iter()
        .position(|age| age == state.cleanup.age);
    let choice = ComboBox::new()
        .automation_name(t(lang, Text::ViewOld))
        .items_source(OldAge::ALL.map(|age| t(lang, age_title(age))))
        .selected_index(age)
        .margin(Thickness::uniform(6.0))
        .vertical_alignment(VerticalAlignment::Center)
        .on_selection_changed(
            context.callback(|index: Option<usize>| Message::Cleanup(CleanupMessage::Age(index))),
        );
    let help = ScrollViewer::new()
        .grid_row(1)
        .max_height(NOTE_HEIGHT)
        .content(small(t(lang, Text::OldHelp)));
    let head = Grid::new()
        .rows([GridLength::Auto, GridLength::Auto])
        .children((choice, help));
    let omitted = state.cleanup.old.omitted;
    let status = if state.cleanup.finding_old {
        t(lang, Text::Searching).to_string()
    } else if omitted > 0 {
        fill(lang, Text::OldOmitted, &[&i18n::count(omitted)])
    } else {
        String::new()
    };
    let list = component::<RowList>("old", ui.cleanup.old_input(state, context));
    Grid::new()
        .rows([
            GridLength::Auto,
            GridLength::STAR.min(LEAST_LIST),
            GridLength::Auto,
        ])
        .children((
            head,
            Border::new().grid_row(1).content(list),
            small(&status)
                .grid_row(2)
                .automation_live_setting(AutomationLiveSetting::Polite),
        ))
        .into()
}

fn builds(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let advice = if state.cleanup.finding_projects {
        t(lang, Text::Searching).to_string()
    } else {
        ui.cleanup.build_advice(state)
    };
    let list = component::<RowList>("builds", ui.cleanup.builds_input(state, context));
    Grid::new()
        .rows([
            GridLength::Auto,
            GridLength::STAR.min(LEAST_LIST),
            GridLength::Auto,
        ])
        .children((
            ScrollViewer::new()
                .max_height(NOTE_HEIGHT)
                .content(small(t(lang, Text::BuildsHelp))),
            Border::new().grid_row(1).content(list),
            // Long explanations scroll, so that the list keeps its place.
            ScrollViewer::new()
                .grid_row(2)
                .max_height(NOTE_HEIGHT)
                .content(small(&advice).automation_live_setting(AutomationLiveSetting::Polite)),
        ))
        .into()
}

impl Root {
    pub(super) fn cleanup_event(
        &mut self,
        message: CleanupMessage,
        context: &ComponentContext<Self>,
    ) {
        match message {
            CleanupMessage::View(caption) => {
                let lang = self.state.lang;
                let chosen = caption.and_then(|caption| {
                    VIEWS
                        .into_iter()
                        .find(|&(_, text)| t(lang, text) == &*caption)
                });
                // The control also reports what it was told to show.
                if let Some((view, _)) = chosen
                    && view != self.state.cleanup.view
                {
                    self.act(Action::Cleanup(CleanupAction::Show(view)), context);
                }
            }
            CleanupMessage::Age(index) => {
                let age = index.and_then(|index| OldAge::ALL.get(index)).copied();
                if let Some(age) = age
                    && age != self.state.cleanup.age
                {
                    self.act(Action::Cleanup(CleanupAction::SetAge(age)), context);
                }
            }
            CleanupMessage::Old(event) => {
                let old = Arc::clone(&self.state.cleanup.old);
                let count = old.entries.len();
                let entry = |index: usize| old.entries.get(index).map(|entry| entry.id);
                self.entry_event(event, selected_old(&self.state), count, entry, context);
            }
            CleanupMessage::Empty(event) => {
                let empty = Arc::clone(&self.state.cleanup.empty);
                let count = empty.entries.len();
                let entry = |index: usize| empty.entries.get(index).map(|entry| entry.id);
                let current = empty::selected(&self.state);
                self.entry_event(event, current, count, entry, context);
            }
            CleanupMessage::Builds(event) => {
                let rows = Rc::clone(&self.ui.cleanup.build_rows);
                let current = self.ui.cleanup.selected_build(&self.state);
                let on_title = current
                    .and_then(|index| rows.get(index))
                    .is_some_and(|row| row.kind.is_none());
                // This list is about build output. Delete on a title must not ask to delete
                // the whole project with its sources.
                if on_title && matches!(event, ListEvent::Key(ListKey::Recycle, _)) {
                    return;
                }
                let entry = |index: usize| rows.get(index).map(|row| row.node);
                self.entry_event(event, current, rows.len(), entry, context);
            }
        }
    }

    /// An event of a list with `count` rows, each of which stands for the entry that `entry`
    /// returns. The row `current` is the one of the selected entry.
    pub(super) fn entry_event(
        &mut self,
        event: ListEvent,
        current: Option<usize>,
        count: usize,
        entry: impl Fn(usize) -> Option<NodeId>,
        context: &ComponentContext<Self>,
    ) {
        let select = |id| Action::Select(id, Origin::Elsewhere);
        let action = match event {
            ListEvent::Select(index) => entry(index).map(select),
            ListEvent::Key(ListKey::Move(key), page) => moved(key, current, count, page)
                .and_then(&entry)
                .map(select),
            // Shows where the entry is among its neighbours.
            ListEvent::Open(index) => entry(index).map(Action::ZoomIn),
            ListEvent::Key(ListKey::Activate, _) => current.and_then(&entry).map(Action::ZoomIn),
            ListEvent::Key(key, _) => {
                // Not on a selection that is not marked in this list.
                if key == ListKey::GoUp || current.is_some() {
                    self.key(key, context);
                }
                return;
            }
            ListEvent::Toggle(_) | ListEvent::Sort(_) => None,
        };
        if let Some(action) = action {
            self.act(action, context);
        }
    }
}

#[cfg(test)]
mod tests {
    use hawk_model::artifacts::Artifact;

    use super::*;

    #[test]
    fn each_project_is_followed_by_its_artifacts() {
        let project = |root, artifacts: &[u32]| Project {
            root: NodeId(root),
            artifacts: artifacts
                .iter()
                .map(|&id| Artifact {
                    id: NodeId(id),
                    kind: ArtifactKind::RustTarget,
                })
                .collect(),
            allocated: 0,
            source_modified: 0,
        };
        let rows = list_builds(&[project(1, &[2, 3]), project(4, &[5])]);
        let rows: Vec<_> = rows
            .iter()
            .map(|row| (row.project, row.node.0, row.kind.is_some()))
            .collect();
        assert_eq!(
            rows,
            [
                (0, 1, false),
                (0, 2, true),
                (0, 3, true),
                (1, 4, false),
                (1, 5, true)
            ]
        );
    }
}
