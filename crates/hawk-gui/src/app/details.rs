//! The details of one file or folder. Everything comes from the tree of the scan, so that
//! looking at an online-only file never downloads it.

use std::sync::Arc;

use hawk_model::details::{Attribute, FolderFacts, decode_attributes, folder_facts};
use hawk_model::{NodeFlags, NodeId, NodeKind, Tree};

use super::i18n::{self, Lang, Text, fill, t};
use super::rows::share_of_parent;
use super::state::{Accuracy, Action, AppState, Dialog, Effect, Latest};
use super::view::extension_name;

/// Most files, and most extensions, listed for a folder.
const LISTED: usize = 10;

/// The entry in the open dialog.
#[derive(Debug, Clone)]
pub(crate) struct Details {
    pub(crate) id: NodeId,
    /// Finds the entry again in the next tree, where it has another id.
    path: Vec<u16>,
    /// Different each time the dialog is opened, but the same for the next tree.
    pub(crate) number: u64,
    /// What is in the folder, once it is known.
    pub(crate) facts: Option<Arc<FolderFacts>>,
    pub(crate) searching: bool,
}

#[derive(Debug, Default)]
pub(crate) struct DetailsRequests {
    latest: Latest,
    opened: u64,
}

pub(crate) enum DetailsAction {
    /// Opens the dialog for the selected entry.
    Open,
    Found {
        latest: Latest,
        tree_revision: u64,
        facts: Arc<FolderFacts>,
    },
}

pub(crate) enum DetailsEffect {
    /// Looks through one folder of the tree.
    Examine {
        latest: Latest,
        tree_revision: u64,
        tree: Arc<Tree>,
        folder: NodeId,
    },
}

impl AppState {
    pub(crate) fn details_action(&mut self, action: DetailsAction) -> Vec<Effect> {
        match action {
            DetailsAction::Open => self.open_details(),
            DetailsAction::Found {
                latest,
                tree_revision,
                facts,
            } => {
                if latest.is_current()
                    && tree_revision == self.tree_revision
                    && let Some(Dialog::Details(details)) = &mut self.dialog
                {
                    details.facts = Some(facts);
                    details.searching = false;
                }
                Vec::new()
            }
        }
    }

    fn open_details(&mut self) -> Vec<Effect> {
        let (Some(tree), Some(id)) = (&self.tree, self.selected) else {
            return Vec::new();
        };
        if self.dialog.is_some() {
            return Vec::new();
        }
        let path = tree.path_wide(id);
        self.details.opened += 1;
        let number = self.details.opened;
        self.show_details(id, path, number)
    }

    fn show_details(&mut self, id: NodeId, path: Vec<u16>, number: u64) -> Vec<Effect> {
        // Also makes an answer about the entry shown before out of date.
        let latest = self.details.latest.next();
        let folder = self
            .tree
            .clone()
            .filter(|tree| tree.kind(id) == NodeKind::Dir);
        self.dialog = Some(Dialog::Details(Details {
            id,
            path,
            number,
            facts: None,
            searching: folder.is_some(),
        }));
        folder
            .map(|tree| {
                Effect::Details(DetailsEffect::Examine {
                    latest,
                    tree_revision: self.tree_revision,
                    tree,
                    folder: id,
                })
            })
            .into_iter()
            .collect()
    }

    /// Called when `tree` and `selected` were replaced. The dialog goes on with the same
    /// entry of the new tree, or closes if there is none.
    pub(crate) fn details_tree_changed(&mut self) -> Vec<Effect> {
        let details = match self.dialog.take() {
            Some(Dialog::Details(details)) => details,
            other => {
                self.dialog = other;
                return Vec::new();
            }
        };
        // The selection moved to the new tree on a worker, but to a folder above the entry if
        // that is gone.
        let same = self.tree.as_ref().zip(self.selected);
        let same = same.filter(|(tree, id)| tree.path_wide(*id) == details.path);
        match same.map(|(_, id)| id) {
            Some(id) => self.show_details(id, details.path, details.number),
            None => Vec::new(),
        }
    }

    /// Called when a worker failed, perhaps the one for the dialog.
    pub(crate) fn details_failed(&mut self) {
        if let Some(Dialog::Details(details)) = &mut self.dialog {
            details.searching = false;
        }
    }
}

/// Carries out an effect on a worker thread.
pub(crate) fn perform(effect: DetailsEffect, send: &dyn Fn(Action)) {
    let DetailsEffect::Examine {
        latest,
        tree_revision,
        tree,
        folder,
    } = effect;
    if !latest.is_current() {
        return;
    }
    let facts = Arc::new(folder_facts(&tree, folder, LISTED));
    send(Action::Details(DetailsAction::Found {
        latest,
        tree_revision,
        facts,
    }));
}

/// A line of one of the lists about a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) name: String,
    /// Number of files; empty for a file.
    pub(crate) files: String,
    pub(crate) allocated: String,
}

/// The texts of the dialog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Sheet {
    pub(crate) rows: Vec<(Text, String)>,
    /// Explanations of what is special about the entry or its sizes.
    pub(crate) notes: Vec<Text>,
    pub(crate) largest: Vec<Listed>,
    pub(crate) extensions: Vec<Listed>,
}

/// The texts about the entry in the dialog. Takes time in proportion to what it returns.
pub(crate) fn sheet(state: &AppState, details: &Details) -> Sheet {
    let Some(tree) = &state.tree else {
        return Sheet::default();
    };
    let (lang, id) = (state.lang, details.id);
    let flags = tree.flags(id);
    let is_folder = tree.kind(id) == NodeKind::Dir;
    let is_computer = tree.is_joined() && id == tree.root();

    let mut rows = Vec::new();
    let mut row = |title: Text, value: String| rows.push((title, value));
    let (name, kind) = if is_computer {
        (t(lang, Text::Computer).to_string(), Text::Computer)
    } else if flags.contains(NodeFlags::LINK) {
        (tree.name_lossy(id), Text::MarkLink)
    } else if is_folder {
        (tree.name_lossy(id), Text::KindFolder)
    } else {
        (tree.name_lossy(id), Text::KindFile)
    };
    row(Text::ColumnName, name);
    if !is_computer {
        row(Text::ColumnPath, String::from_utf16_lossy(&details.path));
    }
    row(Text::DetailsKind, t(lang, kind).to_string());

    let certainty = certainty(state, flags);
    let mut allocated = exact_size(lang, tree.total_allocated(id));
    if let Some(certainty) = certainty {
        let certainty = t(lang, certainty).to_lowercase();
        allocated = format!("{allocated}, {certainty}");
    }
    row(Text::ColumnAllocated, allocated);
    row(
        Text::ColumnLogical,
        exact_size(lang, tree.total_logical(id)),
    );
    if tree.parent(id).is_some() {
        row(
            Text::ShareOfParent,
            i18n::percent(share_of_parent(tree, id)),
        );
        let (part, whole) = (tree.total_allocated(id), tree.total_allocated(tree.root()));
        let share = if whole == 0 {
            0.0
        } else {
            (part as f64 / whole as f64).min(1.0)
        };
        row(Text::ShareOfScan, i18n::percent(share));
    }
    if is_folder {
        row(Text::FilesInside, i18n::count(tree.file_count(id)));
        row(Text::FoldersInside, i18n::count(tree.dir_count(id)));
    }
    if !is_computer {
        row(Text::ColumnModified, date_text(lang, tree.modified(id)));
        row(Text::DetailsCreated, titled_date(lang, tree.created(id)));
    }
    let facts = details.facts.as_deref();
    let newest = facts.and_then(|facts| facts.newest);
    if details.searching {
        row(Text::NewestInside, t(lang, Text::Searching).to_string());
    } else if let Some(newest) = newest {
        let date = titled_date(lang, tree.modified(newest));
        let path = path_below(tree, id, newest);
        row(Text::NewestInside, format!("{date}, {path}"));
    }
    if !is_computer {
        row(
            Text::DetailsAttributes,
            attributes_text(lang, tree.attributes(id)),
        );
    }

    let mut notes = Vec::new();
    if state.is_partial() {
        notes.push(Text::NotePartial);
    }
    notes.extend(flag_notes(flags));
    if certainty == Some(Text::EstimatedValue) {
        notes.push(Text::EstimatedHelp);
    }

    let largest = facts.map_or(&[][..], |facts| &facts.largest).iter();
    let extensions = facts.map_or(&[][..], |facts| &facts.extensions).iter();
    Sheet {
        rows,
        notes,
        largest: largest
            .map(|&file| Listed {
                name: path_below(tree, id, file),
                files: String::new(),
                allocated: i18n::size(tree.own_allocated(file)),
            })
            .collect(),
        extensions: extensions
            .map(|stat| Listed {
                name: extension_name(lang, &stat.extension),
                files: format!(
                    "{}: {}",
                    t(lang, Text::ColumnFiles),
                    i18n::count(stat.files)
                ),
                allocated: i18n::size(stat.allocated),
            })
            .collect(),
    }
}

/// Whether the size on disk is an estimate, as in the bottom bar; `None` while the scan is
/// running and nobody can say.
fn certainty(state: &AppState, flags: NodeFlags) -> Option<Text> {
    if flags.contains(NodeFlags::ESTIMATED) {
        return Some(Text::EstimatedValue);
    }
    Some(match state.accuracy()? {
        Accuracy::Exact => Text::Measured,
        Accuracy::Estimated | Accuracy::Mixed => Text::EstimatedValue,
    })
}

/// A size in both forms: `1.5 KiB (1,536 bytes)`.
fn exact_size(lang: Lang, bytes: u64) -> String {
    fill(
        lang,
        Text::SizeInBytes,
        &[&i18n::size(bytes), &i18n::count(bytes)],
    )
}

fn date_text(lang: Lang, ticks: u64) -> String {
    let date = i18n::date(ticks);
    if date.is_empty() {
        t(lang, Text::DetailsUnknown).to_string()
    } else {
        date
    }
}

/// [`date_text`] for a row whose title does not say so if the date is in UTC.
fn titled_date(lang: Lang, ticks: u64) -> String {
    if i18n::date(ticks).is_empty() {
        date_text(lang, ticks)
    } else {
        i18n::full_date(ticks)
    }
}

/// The path of `id` from the folder `above` down.
fn path_below(tree: &Tree, above: NodeId, id: NodeId) -> String {
    let path = tree.path_wide(id);
    let folder = tree.path_wide(above);
    let rest = path.strip_prefix(folder.as_slice()).unwrap_or(&path);
    let rest = String::from_utf16_lossy(rest);
    rest.trim_start_matches('\\').to_string()
}

fn attributes_text(lang: Lang, bits: u32) -> String {
    // Even a file without attributes has a bit that says so.
    if bits == 0 {
        return t(lang, Text::DetailsUnknown).to_string();
    }
    let words: Vec<&str> = decode_attributes(bits)
        .into_iter()
        .map(|attribute| t(lang, attribute_title(attribute)))
        .collect();
    if words.is_empty() {
        t(lang, Text::NoAttributes).to_string()
    } else {
        words.join(", ")
    }
}

fn attribute_title(attribute: Attribute) -> Text {
    match attribute {
        Attribute::ReadOnly => Text::AttributeReadOnly,
        Attribute::Hidden => Text::AttributeHidden,
        Attribute::System => Text::AttributeSystem,
        Attribute::Archive => Text::AttributeArchive,
        Attribute::Temporary => Text::AttributeTemporary,
        Attribute::Sparse => Text::MarkSparse,
        Attribute::Compressed => Text::MarkCompressed,
        Attribute::Encrypted => Text::AttributeEncrypted,
        Attribute::OnlineOnly => Text::MarkOnlineOnly,
        Attribute::Pinned => Text::AttributePinned,
        Attribute::Unpinned => Text::AttributeUnpinned,
        Attribute::ReparsePoint => Text::AttributeReparse,
        Attribute::NotIndexed => Text::AttributeNotIndexed,
    }
}

/// What the marks of an entry mean, most important first.
fn flag_notes(flags: NodeFlags) -> impl Iterator<Item = Text> {
    let incomplete = [
        NodeFlags::UNREADABLE,
        NodeFlags::ENTRIES_MISSING,
        NodeFlags::ENTRIES_LOST,
    ]
    .into_iter()
    .any(|flag| flags.contains(flag));
    let marks = [
        (NodeFlags::LINK, Text::NoteLink),
        (NodeFlags::HARD_LINK, Text::NoteHardLink),
        (NodeFlags::ONLINE_ONLY, Text::NoteOnlineOnly),
        (NodeFlags::SPARSE, Text::NoteSparse),
        (NodeFlags::COMPRESSED, Text::NoteCompressed),
        (NodeFlags::RESIDENT_GUESS, Text::NoteResident),
        (NodeFlags::REPARSE_OTHER, Text::NoteReparse),
    ]
    .into_iter()
    .filter(move |&(flag, _)| flags.contains(flag))
    .map(|(_, note)| note);
    incomplete
        .then_some(Text::NoteUnreadable)
        .into_iter()
        .chain(marks)
}

#[cfg(test)]
#[path = "details_tests.rs"]
mod tests;
