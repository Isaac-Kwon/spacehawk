//! What the four lists show: folder tree, extensions, large files and cleanup hints.
//!
//! The rows are texts made on demand from the shared tree, so a list costs no more than its
//! visible part. The sources are kept by the root component and renewed only when their data
//! changes, because a new revision makes the list ask for all keys.

use std::rc::Rc;
use std::sync::Arc;

use hawk_model::hints::HintGroup;
use hawk_model::{ExtensionStat, NodeId, Tree};
use hawk_treemap::extension_color;
use windows_reactor::{Callback, Color, Menu, ViewContext};

use super::chrome::{entry_menu, extension_menu};
use super::list::{CellContent, Column, ListEvent, ListInput, RowContent, Rows};
use super::root::{Message, Root};
use crate::app::i18n::{self, Lang, Text, t};
use crate::app::rows::Row;
use crate::app::settings;
use crate::app::state::AppState;
use crate::app::view::{
    EntryCells, accessible_header, column_title, entry_cells, extension_cells, hint_summary,
    hint_texts, marks_text, sorted_column, status_text,
};

/// Rows with a revision that moves only when the data behind them does.
struct Cached {
    stamp: Option<(u64, usize, Lang)>,
    revision: u64,
    rows: Rc<dyn Rows>,
}

impl Cached {
    fn new() -> Self {
        Self {
            stamp: None,
            revision: 0,
            rows: Rc::new(NoRows),
        }
    }

    /// The address of shared data in the stamp is safe to compare: the rows keep the data
    /// alive, so nothing else can have the same address meanwhile.
    fn renew(&mut self, stamp: (u64, usize, Lang), rows: impl FnOnce() -> Rc<dyn Rows>) -> bool {
        if self.stamp == Some(stamp) {
            return false;
        }
        self.rows = rows();
        self.stamp = Some(stamp);
        self.revision += 1;
        true
    }
}

fn address<T>(data: &Arc<Vec<T>>) -> usize {
    Arc::as_ptr(data).addr()
}

/// The rows of all lists.
pub(crate) struct Sources {
    tree: Cached,
    extensions: Cached,
    files: Cached,
    hints: Cached,
    hint_rows: Rc<Vec<HintRow>>,
    /// The selected row of the hints; the groups in it are no entries of the tree.
    hint_selected: Option<usize>,
}

impl Sources {
    pub(crate) fn new() -> Self {
        Self {
            tree: Cached::new(),
            extensions: Cached::new(),
            files: Cached::new(),
            hints: Cached::new(),
            hint_rows: Rc::default(),
            hint_selected: None,
        }
    }

    /// Brings the rows up to date. Takes time in proportion to the visible rows of the tree
    /// after a change of them, and none otherwise.
    pub(crate) fn refresh(&mut self, state: &AppState) {
        let lang = state.lang;
        let revision = state.tree_revision;
        let tree = state.tree.as_ref();
        self.tree
            .renew((state.rows.revision(), 0, lang), || match tree {
                Some(tree) => Rc::new(TreeSource {
                    lang,
                    tree: Arc::clone(tree),
                    rows: state.rows.rows.clone(),
                }),
                None => Rc::new(NoRows),
            });
        self.extensions
            .renew((revision, address(&state.extensions), lang), || {
                Rc::new(ExtensionSource {
                    lang,
                    whole: tree.map_or(0, |tree| tree.total_allocated(tree.root())),
                    stats: Arc::clone(&state.extensions),
                })
            });
        self.files.renew(
            (revision, address(&state.large_files), lang),
            || match tree {
                Some(tree) => Rc::new(FileSource {
                    lang,
                    tree: Arc::clone(tree),
                    files: Arc::clone(&state.large_files),
                }),
                None => Rc::new(NoRows),
            },
        );
        let mut hint_rows = Rc::default();
        let changed = self
            .hints
            .renew((revision, address(&state.hints), lang), || match tree {
                Some(tree) => {
                    hint_rows = Rc::new(list_hints(&state.hints));
                    Rc::new(HintSource {
                        lang,
                        tree: Arc::clone(tree),
                        groups: Arc::clone(&state.hints),
                        rows: Rc::clone(&hint_rows),
                    })
                }
                None => Rc::new(NoRows),
            });
        if changed {
            self.hint_rows = hint_rows;
            self.hint_selected = None;
        }
    }

    pub(crate) fn hint_selected(&self) -> Option<usize> {
        self.hint_selected
    }

    pub(crate) fn hint_count(&self) -> usize {
        self.hint_rows.len()
    }

    /// Selects a row of the hints and returns its entry, unless it is the title of a group.
    pub(crate) fn select_hint(&mut self, index: usize) -> Option<NodeId> {
        let row = *self.hint_rows.get(index)?;
        self.hint_selected = Some(index);
        row.node
    }

    fn on_hint_title(&self) -> bool {
        self.hint_selected
            .and_then(|index| self.hint_rows.get(index))
            .is_some_and(|row| row.node.is_none())
    }

    /// The group of the selected row.
    pub(crate) fn hint_group(&self) -> Option<usize> {
        Some(self.hint_rows.get(self.hint_selected?)?.group)
    }
}

struct NoRows;

impl Rows for NoRows {
    fn count(&self) -> usize {
        0
    }

    fn key(&self, _index: usize) -> u32 {
        0
    }

    fn content(&self, _index: usize) -> RowContent {
        blank()
    }
}

/// Stands in for a row that does not exist, which the list never asks for.
fn blank() -> RowContent {
    RowContent {
        depth: 0,
        expanded: None,
        swatch: None,
        text: String::new(),
        note: None,
        cells: Vec::new(),
        description: String::new(),
    }
}

fn index_key(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// The colour that the treemap gives an extension.
fn swatch(extension: &str) -> Color {
    let [red, green, blue] = extension_color(extension);
    Color::rgb(red, green, blue)
}

struct TreeSource {
    lang: Lang,
    tree: Arc<Tree>,
    rows: Vec<Row>,
}

impl Rows for TreeSource {
    fn count(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, index: usize) -> u32 {
        self.rows.get(index).map_or(u32::MAX, |row| row.id.0)
    }

    fn content(&self, index: usize) -> RowContent {
        let Some(row) = self.rows.get(index) else {
            return blank();
        };
        let cells = entry_cells(self.lang, &self.tree, row.id);
        RowContent {
            depth: row.depth,
            expanded: row.has_children.then_some(row.expanded),
            swatch: None,
            note: marks_text(self.lang, self.tree.flags(row.id)),
            text: if cells.is_folder {
                format!("\u{1F4C1} {}", cells.name)
            } else {
                cells.name.clone()
            },
            description: cells.accessible.clone(),
            cells: entry_columns(cells),
        }
    }
}

fn entry_columns(cells: EntryCells) -> Vec<CellContent> {
    vec![
        CellContent::Share(cells.share, cells.percent),
        CellContent::Text(cells.allocated),
        CellContent::Text(cells.logical),
        CellContent::Text(cells.files),
        CellContent::Text(cells.modified),
    ]
}

struct ExtensionSource {
    lang: Lang,
    whole: u64,
    stats: Arc<Vec<ExtensionStat>>,
}

impl Rows for ExtensionSource {
    fn count(&self) -> usize {
        self.stats.len()
    }

    fn key(&self, index: usize) -> u32 {
        index_key(index)
    }

    fn content(&self, index: usize) -> RowContent {
        let Some(stat) = self.stats.get(index) else {
            return blank();
        };
        let cells = extension_cells(self.lang, stat, self.whole);
        RowContent {
            swatch: Some(swatch(&stat.extension)),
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
}

struct FileSource {
    lang: Lang,
    tree: Arc<Tree>,
    files: Arc<Vec<NodeId>>,
}

impl Rows for FileSource {
    fn count(&self) -> usize {
        self.files.len()
    }

    fn key(&self, index: usize) -> u32 {
        self.files.get(index).map_or(u32::MAX, |id| id.0)
    }

    fn content(&self, index: usize) -> RowContent {
        let Some(&id) = self.files.get(index) else {
            return blank();
        };
        let cells = entry_cells(self.lang, &self.tree, id);
        let folder = self
            .tree
            .parent(id)
            .map(|parent| String::from_utf16_lossy(&self.tree.path_wide(parent)))
            .unwrap_or_default();
        RowContent {
            swatch: Some(swatch(&hawk_treemap::extension_of(&cells.name))),
            text: cells.name,
            note: marks_text(self.lang, self.tree.flags(id)),
            description: format!("{}, {folder}", cells.accessible),
            cells: vec![
                CellContent::Text(cells.allocated),
                CellContent::Text(cells.logical),
                CellContent::Text(cells.modified),
                CellContent::Text(folder),
            ],
            ..blank()
        }
    }
}

/// A row of the hints: the title of a group, or an entry of it.
#[derive(Clone, Copy)]
struct HintRow {
    group: usize,
    node: Option<NodeId>,
}

fn list_hints(groups: &[HintGroup]) -> Vec<HintRow> {
    let mut rows = Vec::new();
    for (group, hints) in groups.iter().enumerate() {
        rows.push(HintRow { group, node: None });
        rows.extend(hints.nodes.iter().map(|&id| HintRow {
            group,
            node: Some(id),
        }));
    }
    rows
}

struct HintSource {
    lang: Lang,
    tree: Arc<Tree>,
    groups: Arc<Vec<HintGroup>>,
    rows: Rc<Vec<HintRow>>,
}

impl Rows for HintSource {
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
        let Some(id) = row.node else {
            let Some(group) = self.groups.get(row.group) else {
                return blank();
            };
            let (title, _) = hint_texts(group.kind);
            let title = t(self.lang, title);
            let summary = hint_summary(self.lang, group);
            return RowContent {
                text: title.to_string(),
                description: format!("{title}, {summary}"),
                note: Some(summary),
                cells: vec![CellContent::Text(i18n::size(group.allocated))],
                ..blank()
            };
        };
        let path = String::from_utf16_lossy(&self.tree.path_wide(id));
        let allocated = i18n::size(self.tree.total_allocated(id));
        RowContent {
            depth: 1,
            description: format!("{path}, {allocated}"),
            text: path,
            note: marks_text(self.lang, self.tree.flags(id)),
            cells: vec![CellContent::Text(allocated)],
            ..blank()
        }
    }
}

fn plain(lang: Lang, title: Text, width: Option<f64>) -> Column {
    let title = t(lang, title);
    Column {
        title: title.to_string(),
        width,
        sortable: false,
        descending: None,
        description: title.to_string(),
    }
}

fn tree_columns(state: &AppState) -> Vec<Column> {
    let sort = state.rows.sort();
    settings::Column::ALL
        .into_iter()
        .map(|column| Column {
            title: column_title(state.lang, column).to_string(),
            width: (column != settings::Column::Name)
                .then(|| f64::from(state.settings.columns.get(column))),
            sortable: true,
            descending: (sorted_column(sort) == column).then_some(sort.descending),
            description: accessible_header(state.lang, column, sort),
        })
        .collect()
}

/// The parts of a list that differ between the four.
struct Parts {
    name: Text,
    empty: String,
    columns: Vec<Column>,
    selected: Option<usize>,
    reveal: u64,
    menu: Menu,
    on_event: Callback<ListEvent>,
}

fn input(lang: Lang, source: &Cached, epoch: u64, parts: Parts) -> ListInput {
    ListInput {
        name: t(lang, parts.name).to_string(),
        empty_text: parts.empty,
        columns: Rc::new(parts.columns),
        rows: Rc::clone(&source.rows),
        revision: source.revision,
        epoch,
        selected: parts.selected,
        reveal: parts.reveal,
        menu: Some(parts.menu),
        on_event: parts.on_event,
    }
}

impl Sources {
    pub(crate) fn tree(&self, state: &AppState, context: &ViewContext<Root>) -> ListInput {
        let parts = Parts {
            name: Text::FolderTree,
            // Only while it is shown, because it changes many times a second during a scan.
            empty: if state.rows.is_empty() {
                status_text(state)
            } else {
                String::new()
            },
            columns: tree_columns(state),
            selected: state.rows.cursor(),
            reveal: state.scroll_to.map_or(0, |scroll| scroll.serial),
            menu: entry_menu(state, true, context),
            on_event: context.callback(Message::Tree),
        };
        input(state.lang, &self.tree, state.tree_revision, parts)
    }

    pub(crate) fn extensions(&self, state: &AppState, context: &ViewContext<Root>) -> ListInput {
        let lang = state.lang;
        let marked = state
            .extension_highlight
            .clone()
            .or_else(|| state.selected_extension());
        let parts = Parts {
            name: Text::Extensions,
            empty: String::new(),
            columns: vec![
                plain(lang, Text::ColumnExtension, None),
                plain(lang, Text::ColumnPercent, Some(110.0)),
                plain(lang, Text::ColumnAllocated, Some(100.0)),
                plain(lang, Text::ColumnLogical, Some(90.0)),
                plain(lang, Text::ColumnFiles, Some(70.0)),
            ],
            selected: marked.and_then(|marked| {
                let mut stats = state.extensions.iter();
                stats.position(|stat| stat.extension == marked)
            }),
            reveal: 0,
            menu: extension_menu(state, context),
            on_event: context.callback(Message::Extensions),
        };
        input(lang, &self.extensions, self.extensions.revision, parts)
    }

    pub(crate) fn files(&self, state: &AppState, context: &ViewContext<Root>) -> ListInput {
        let lang = state.lang;
        let empty = if state.tree.is_some() {
            t(lang, Text::NoMatches).to_string()
        } else {
            String::new()
        };
        let parts = Parts {
            name: Text::LargeFiles,
            empty,
            columns: vec![
                plain(lang, Text::ColumnName, None),
                plain(lang, Text::ColumnAllocated, Some(100.0)),
                plain(lang, Text::ColumnLogical, Some(90.0)),
                plain(lang, Text::ColumnModified, Some(120.0)),
                plain(lang, Text::ColumnPath, Some(200.0)),
            ],
            selected: selected_file(state),
            reveal: 0,
            menu: entry_menu(state, true, context),
            on_event: context.callback(Message::Files),
        };
        input(lang, &self.files, self.files.revision, parts)
    }

    pub(crate) fn hints(&self, state: &AppState, context: &ViewContext<Root>) -> ListInput {
        let lang = state.lang;
        let parts = Parts {
            name: Text::Hints,
            empty: t(lang, Text::NoHints).to_string(),
            columns: vec![
                plain(lang, Text::ColumnPath, None),
                plain(lang, Text::ColumnAllocated, Some(100.0)),
            ],
            selected: self.hint_selected,
            reveal: 0,
            menu: entry_menu(state, !self.on_hint_title(), context),
            on_event: context.callback(Message::Hints),
        };
        input(lang, &self.hints, self.hints.revision, parts)
    }
}

/// The row of the selected entry in the list of large files.
pub(crate) fn selected_file(state: &AppState) -> Option<usize> {
    let selected = state.selected?;
    state.large_files.iter().position(|&id| id == selected)
}
