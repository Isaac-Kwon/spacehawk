//! The extensions grouped into kinds of files, and what the treemap highlights.

use std::collections::BTreeSet;
use std::sync::Arc;

use hawk_model::ExtensionStat;
use hawk_model::category::{Category, CategoryStat};

use super::i18n::{Lang, Text, fill, t};
use super::state::{AppState, Effect};
use super::view::{ExtensionCells, extension_name, size_cells};

/// The files that the treemap shows in colour while the others are dimmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Highlight {
    /// An extension in lower case; empty for files without one.
    Extension(String),
    Kind(Category),
}

impl Highlight {
    /// Whether files with this extension, in the form of `ExtensionStat::extension`, are
    /// highlighted.
    pub(crate) fn contains(&self, extension: &str) -> bool {
        match self {
            Self::Extension(wanted) => wanted == extension,
            Self::Kind(kind) => Category::of(extension) == *kind,
        }
    }

    /// The name for buttons and menus.
    pub(crate) fn name(&self, lang: Lang) -> String {
        match self {
            Self::Extension(extension) => extension_name(lang, extension),
            Self::Kind(kind) => t(lang, kind_title(*kind)).to_string(),
        }
    }
}

pub(crate) fn kind_title(kind: Category) -> Text {
    match kind {
        Category::Videos => Text::KindVideos,
        Category::Pictures => Text::KindPictures,
        Category::Audio => Text::KindAudio,
        Category::Documents => Text::KindDocuments,
        Category::Archives => Text::KindArchives,
        Category::DiskImages => Text::KindDiskImages,
        Category::Programs => Text::KindPrograms,
        Category::Development => Text::KindDevelopment,
        Category::Data => Text::KindData,
        Category::Temporary => Text::KindTemporary,
        Category::Other => Text::KindOther,
        Category::NoExtension => Text::NoExtension,
    }
}

/// The texts of a kind. `whole` is the allocated size of the whole tree.
pub(crate) fn kind_cells(lang: Lang, stat: &CategoryStat, whole: u64) -> ExtensionCells {
    let name = t(lang, kind_title(stat.category)).to_string();
    let sizes = (stat.allocated, stat.logical, stat.files);
    size_cells(lang, Text::AccessibleKind, name, sizes, whole)
}

/// The kind with its largest extensions, because its name alone does not say what is in it.
pub(crate) fn kind_details(
    lang: Lang,
    stat: &CategoryStat,
    extensions: &[ExtensionStat],
) -> String {
    const NAMED: usize = 8;
    let title = t(lang, kind_title(stat.category));
    if stat.category == Category::NoExtension {
        return title.to_string();
    }
    let names: Vec<String> = stat
        .extensions
        .iter()
        .take(NAMED)
        .filter_map(|&position| extensions.get(position))
        .map(|extension| extension_name(lang, &extension.extension))
        .collect();
    let names = names.join(", ");
    match stat.extensions.len().saturating_sub(NAMED) {
        0 => format!("{title}\n{names}"),
        more => {
            let more = fill(lang, Text::KindMore, &[&more.to_string()]);
            format!("{title}\n{names}, {more}")
        }
    }
}

/// A row of the list of kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KindRow {
    /// A position in [`Types::kinds`].
    Kind(usize),
    /// A position in [`AppState::extensions`].
    Extension(usize),
}

/// The list of kinds.
#[derive(Debug, Clone, Default)]
pub(crate) struct Types {
    /// Totals per kind, largest first. The positions in it are those of
    /// [`AppState::extensions`].
    pub(crate) kinds: Arc<Vec<CategoryStat>>,
    /// The kinds, each open one followed by its extensions.
    pub(crate) rows: Arc<Vec<KindRow>>,
    /// The kinds whose extensions are shown. Kept when the tree changes.
    open: BTreeSet<Category>,
}

impl Types {
    pub(crate) fn is_open(&self, kind: Category) -> bool {
        self.open.contains(&kind)
    }

    fn renew_rows(&mut self) {
        let mut rows = Vec::new();
        for (position, stat) in self.kinds.iter().enumerate() {
            rows.push(KindRow::Kind(position));
            // Files without an extension have no parts to show.
            if self.open.contains(&stat.category) && can_open(stat.category) {
                rows.extend(stat.extensions.iter().copied().map(KindRow::Extension));
            }
        }
        self.rows = Arc::new(rows);
    }
}

pub(crate) fn can_open(kind: Category) -> bool {
    kind != Category::NoExtension
}

pub(crate) enum TypesAction {
    /// Shows kinds instead of extensions.
    ShowKinds(bool),
    /// Shows or hides the extensions of a kind.
    SetOpen(Category, bool),
    /// Highlights all files of a kind.
    Highlight(Category),
}

impl AppState {
    pub(crate) fn types_action(&mut self, action: TypesAction) -> Vec<Effect> {
        match action {
            TypesAction::ShowKinds(show) => {
                self.settings.extensions_by_kind = show;
                return self.save_settings();
            }
            TypesAction::SetOpen(kind, open) => {
                let changed = if open {
                    can_open(kind) && self.types.open.insert(kind)
                } else {
                    self.types.open.remove(&kind)
                };
                if changed {
                    self.types.renew_rows();
                }
                // Its row is going away, and the mark in the list would no longer say what
                // is highlighted. The folder tree also moves up when a folder is closed.
                if !open
                    && let Some(Highlight::Extension(extension)) = &self.highlight
                    && Category::of(extension) == kind
                {
                    self.highlight = Some(Highlight::Kind(kind));
                }
            }
            TypesAction::Highlight(kind) => self.highlight = Some(Highlight::Kind(kind)),
        }
        Vec::new()
    }

    /// Called with the totals of a new tree, after `extensions` was replaced.
    pub(crate) fn types_tree_changed(&mut self, kinds: Arc<Vec<CategoryStat>>) {
        self.types.kinds = kinds;
        self.types.renew_rows();
    }

    /// What a row of the kinds highlights.
    pub(crate) fn kind_row_highlight(&self, index: usize) -> Option<Highlight> {
        Some(match *self.types.rows.get(index)? {
            KindRow::Kind(kind) => Highlight::Kind(self.types.kinds.get(kind)?.category),
            KindRow::Extension(position) => {
                Highlight::Extension(self.extensions.get(position)?.extension.clone())
            }
        })
    }

    /// The row of the kinds to mark: what is highlighted, or else the extension of the
    /// selected file. An extension whose kind is closed is marked by the row of the kind.
    pub(crate) fn marked_kind_row(&self) -> Option<usize> {
        let marked = self
            .highlight
            .clone()
            .or_else(|| self.selected_extension().map(Highlight::Extension))?;
        let kind = match &marked {
            Highlight::Kind(kind) => *kind,
            Highlight::Extension(extension) => Category::of(extension),
        };
        let row_of = |wanted: &Highlight| {
            let mut rows = self.types.rows.iter();
            rows.position(|&row| match (row, wanted) {
                (KindRow::Kind(at), Highlight::Kind(kind)) => {
                    let stat = self.types.kinds.get(at);
                    stat.is_some_and(|stat| stat.category == *kind)
                }
                (KindRow::Extension(at), Highlight::Extension(extension)) => {
                    let stat = self.extensions.get(at);
                    stat.is_some_and(|stat| stat.extension == *extension)
                }
                _ => false,
            })
        };
        row_of(&marked).or_else(|| row_of(&Highlight::Kind(kind)))
    }
}

#[cfg(test)]
mod tests {
    use hawk_model::category::category_stats;

    use super::*;

    fn stat(extension: &str, allocated: u64) -> ExtensionStat {
        ExtensionStat {
            extension: extension.to_string(),
            files: 2,
            logical: allocated,
            allocated,
        }
    }

    #[test]
    fn a_highlight_covers_one_extension_or_a_whole_kind() {
        let one = Highlight::Extension("mp4".into());
        assert!(one.contains("mp4") && !one.contains("mkv"));
        let kind = Highlight::Kind(Category::Videos);
        assert!(kind.contains("mp4") && kind.contains("mkv") && !kind.contains("jpg"));
        assert!(Highlight::Kind(Category::Other).contains("quux"));
        assert!(Highlight::Kind(Category::NoExtension).contains(""));
        assert_eq!(one.name(Lang::Ko), ".mp4");
        assert_eq!(kind.name(Lang::Ko), "동영상");
    }

    #[test]
    fn describes_kinds() {
        let mut extensions = vec![stat("mp4", 300), stat("mkv", 200), stat("", 12)];
        let kinds = category_stats(&extensions);
        let cells = kind_cells(Lang::En, &kinds[0], 1000);
        assert_eq!(cells.accessible, "Videos, 500 B on disk, 50.0%, 4 files");
        let details = |kind: &CategoryStat, extensions: &[ExtensionStat]| {
            kind_details(Lang::En, kind, extensions)
        };
        assert_eq!(details(&kinds[0], &extensions), "Videos\n.mp4, .mkv");
        assert_eq!(details(&kinds[1], &extensions), "(no extension)");
        extensions.extend((0..9).map(|number| stat(&format!("x{number}"), 1)));
        let kinds = category_stats(&extensions);
        let other = kinds.last().expect("other");
        assert!(details(other, &extensions).ends_with(".x7, 1 more"));
    }

    #[test]
    fn every_kind_has_its_own_name() {
        for lang in [Lang::Ko, Lang::En] {
            let names: BTreeSet<_> = Category::ALL.map(|kind| t(lang, kind_title(kind))).into();
            assert_eq!(names.len(), Category::ALL.len());
        }
    }
}
