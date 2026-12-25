//! The settings and their file: one `key=value` per line in
//! `%APPDATA%\spacehawk\settings.txt`.
//!
//! Reading never fails. Unknown keys and values that make no sense are skipped, so that
//! files of older and newer versions both work.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};

use super::i18n::Lang;
use super::input::ScanTarget;
use super::rows::{Sort, SortKey};

/// Most bytes read from the file. Ours is far smaller.
const MAX_FILE: u64 = 64 * 1024;
/// Most remembered targets.
const MAX_TARGETS: usize = 8;
/// Smallest and largest column width.
const COLUMN_RANGE: std::ops::RangeInclusive<u16> = 40..=2000;
/// Smallest and largest share of a panel.
const SHARE_RANGE: std::ops::RangeInclusive<u16> = 100..=900;

/// Light or dark colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Theme {
    /// As Windows is set.
    #[default]
    System,
    /// Always light.
    Light,
    /// Always dark.
    Dark,
}

impl Theme {
    /// Every choice, in the order of the menu.
    pub(crate) const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// A column of the folder tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Column {
    /// Name with icon and indentation.
    Name,
    /// Bar and percentage of the parent folder.
    Percent,
    /// Size on disk.
    Allocated,
    /// Logical size.
    Logical,
    /// Number of files.
    Files,
    /// Modification time.
    Modified,
}

impl Column {
    /// Every column from left to right.
    pub(crate) const ALL: [Self; 6] = [
        Self::Name,
        Self::Percent,
        Self::Allocated,
        Self::Logical,
        Self::Files,
        Self::Modified,
    ];

    /// What a click on the header sorts by.
    pub(crate) fn sort_key(self) -> SortKey {
        match self {
            Self::Name => SortKey::Name,
            // The share of the parent has the same order as the size.
            Self::Percent | Self::Allocated => SortKey::Allocated,
            Self::Logical => SortKey::Logical,
            Self::Files => SortKey::Files,
            Self::Modified => SortKey::Modified,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Name => "column.name",
            Self::Percent => "column.percent",
            Self::Allocated => "column.allocated",
            Self::Logical => "column.logical",
            Self::Files => "column.files",
            Self::Modified => "column.modified",
        }
    }

    fn default_width(self) -> u16 {
        match self {
            Self::Name => 320,
            Self::Percent => 140,
            Self::Allocated | Self::Logical => 110,
            Self::Files => 80,
            Self::Modified => 140,
        }
    }
}

/// The widths of the tree's columns in device independent pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ColumnWidths([u16; Column::ALL.len()]);

impl ColumnWidths {
    /// The width of a column.
    pub(crate) fn get(self, column: Column) -> u16 {
        self.0
            .get(column as usize)
            .copied()
            .unwrap_or(column.default_width())
    }

    /// Changes a width; unusable widths are moved into range.
    pub(crate) fn set(&mut self, column: Column, width: u16) {
        if let Some(slot) = self.0.get_mut(column as usize) {
            *slot = width.clamp(*COLUMN_RANGE.start(), *COLUMN_RANGE.end());
        }
    }
}

impl Default for ColumnWidths {
    fn default() -> Self {
        Self(Column::ALL.map(Column::default_width))
    }
}

/// How the window is divided, in thousandths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Panels {
    /// Share of the width that the folder tree has, next to the lists.
    pub(crate) tree_width: u16,
    /// Share of the height that tree and lists have, above the treemap.
    pub(crate) top_height: u16,
}

impl Panels {
    /// The same division with every panel large enough to be used.
    #[must_use]
    pub(crate) fn clamped(self) -> Self {
        let clamp = |share: u16| share.clamp(*SHARE_RANGE.start(), *SHARE_RANGE.end());
        Self {
            tree_width: clamp(self.tree_width),
            top_height: clamp(self.top_height),
        }
    }
}

impl Default for Panels {
    fn default() -> Self {
        Self {
            tree_width: 620,
            top_height: 550,
        }
    }
}

/// Everything remembered between runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    /// The language; `None` follows Windows.
    pub(crate) language: Option<Lang>,
    /// Light or dark.
    pub(crate) theme: Theme,
    /// Whether the treemap shows free space.
    pub(crate) show_free: bool,
    /// Whether the treemap shows unexplained space.
    pub(crate) show_unexplained: bool,
    /// Whether to explain administrator rights before scanning a drive without them.
    pub(crate) admin_notice: bool,
    /// How the window is divided.
    pub(crate) panels: Panels,
    /// Widths of the tree's columns.
    pub(crate) columns: ColumnWidths,
    /// Order of the tree.
    pub(crate) sort: Sort,
    /// What was scanned last, newest first.
    pub(crate) targets: Vec<ScanTarget>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            theme: Theme::default(),
            show_free: false,
            show_unexplained: false,
            admin_notice: true,
            panels: Panels::default(),
            columns: ColumnWidths::default(),
            sort: Sort::default(),
            targets: Vec::new(),
        }
    }
}

const SORT_KEYS: [(SortKey, &str); 5] = [
    (SortKey::Allocated, "allocated"),
    (SortKey::Logical, "logical"),
    (SortKey::Files, "files"),
    (SortKey::Name, "name"),
    (SortKey::Modified, "modified"),
];

impl Settings {
    /// Reads the text of a settings file.
    pub(crate) fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.trim_start_matches('\u{feff}').lines() {
            if let Some((key, value)) = line.split_once('=') {
                settings.apply(key.trim(), value.trim());
            }
        }
        settings
    }

    fn apply(&mut self, key: &str, value: &str) {
        let flag = |old: bool| match value {
            "yes" => true,
            "no" => false,
            _ => old,
        };
        let share = |old: u16| value.parse().unwrap_or(old);
        match key {
            "language" => self.language = Lang::from_tag(value),
            "theme" => {
                self.theme = Theme::ALL
                    .into_iter()
                    .find(|theme| theme.key() == value)
                    .unwrap_or(self.theme);
            }
            "show_free" => self.show_free = flag(self.show_free),
            "show_unexplained" => self.show_unexplained = flag(self.show_unexplained),
            "admin_notice" => self.admin_notice = flag(self.admin_notice),
            "panel.tree_width" => self.panels.tree_width = share(self.panels.tree_width),
            "panel.top_height" => self.panels.top_height = share(self.panels.top_height),
            "sort" => {
                let (name, direction) = value.split_once(' ').unwrap_or((value, ""));
                if let Some(&(key, _)) = SORT_KEYS.iter().find(|(_, known)| *known == name) {
                    self.sort = match direction {
                        "ascending" => Sort {
                            key,
                            descending: false,
                        },
                        "descending" => Sort {
                            key,
                            descending: true,
                        },
                        _ => Sort::by(key),
                    };
                }
            }
            "target" => {
                if let Some(target) = ScanTarget::parse(value)
                    && self.targets.len() < MAX_TARGETS
                    && !self.targets.contains(&target)
                {
                    self.targets.push(target);
                }
            }
            _ => {
                let column = Column::ALL.into_iter().find(|column| column.key() == key);
                if let (Some(column), Ok(width)) = (column, value.parse()) {
                    self.columns.set(column, width);
                }
            }
        }
        self.panels = self.panels.clamped();
    }

    /// The text of the settings file.
    pub(crate) fn to_text(&self) -> String {
        let yes = |flag| if flag { "yes" } else { "no" };
        let mut lines = vec![
            (
                "language",
                self.language.map_or("system", Lang::tag).to_string(),
            ),
            ("theme", self.theme.key().to_string()),
            ("show_free", yes(self.show_free).to_string()),
            ("show_unexplained", yes(self.show_unexplained).to_string()),
            ("admin_notice", yes(self.admin_notice).to_string()),
            ("panel.tree_width", self.panels.tree_width.to_string()),
            ("panel.top_height", self.panels.top_height.to_string()),
        ];
        for column in Column::ALL {
            lines.push((column.key(), self.columns.get(column).to_string()));
        }
        if let Some((_, name)) = SORT_KEYS.iter().find(|(key, _)| *key == self.sort.key) {
            let direction = if self.sort.descending {
                "descending"
            } else {
                "ascending"
            };
            lines.push(("sort", format!("{name} {direction}")));
        }
        for target in &self.targets {
            let text = target.text();
            // Leaves out a path that the text form cannot represent.
            if ScanTarget::parse(&text).as_ref() == Some(target) && !text.contains(['\r', '\n']) {
                lines.push(("target", text));
            }
        }
        let mut out = String::new();
        for (key, value) in lines {
            // Writing to a string cannot fail.
            let _ = writeln!(out, "{key}={value}");
        }
        out
    }

    /// Puts a target at the front of the remembered ones.
    pub(crate) fn remember_target(&mut self, target: &ScanTarget) {
        self.targets.retain(|known| known != target);
        self.targets.insert(0, target.clone());
        self.targets.truncate(MAX_TARGETS);
    }

    /// Reads the settings file. A missing or unreadable file gives the defaults.
    pub(crate) fn load(path: &Path) -> Self {
        let mut bytes = Vec::new();
        let read = File::open(path).and_then(|file| file.take(MAX_FILE).read_to_end(&mut bytes));
        match read {
            Ok(_) => Self::parse(&String::from_utf8_lossy(&bytes)),
            Err(_) => Self::default(),
        }
    }

    /// Writes the settings file, creating its folder if needed. The file is replaced as a
    /// whole, so an interruption leaves the old or the new one.
    pub(crate) fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let temporary = path.with_extension("tmp");
        let mut file = File::create(&temporary)?;
        file.write_all(self.to_text().as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    }
}

/// `%APPDATA%\spacehawk\settings.txt`, if Windows says where that is.
pub(crate) fn default_path() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("APPDATA")?);
    folder
        .is_absolute()
        .then(|| folder.join("spacehawk").join("settings.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed() -> Settings {
        let mut settings = Settings {
            language: Some(Lang::Ko),
            theme: Theme::Dark,
            show_free: true,
            show_unexplained: true,
            admin_notice: false,
            panels: Panels {
                tree_width: 400,
                top_height: 700,
            },
            sort: Sort {
                key: SortKey::Name,
                descending: true,
            },
            ..Settings::default()
        };
        settings.columns.set(Column::Files, 123);
        for text in [r"C:\a=b", "C: D:"] {
            settings.remember_target(&ScanTarget::parse(text).expect(text));
        }
        settings
    }

    #[test]
    fn text_round_trips() {
        for settings in [Settings::default(), changed()] {
            assert_eq!(Settings::parse(&settings.to_text()), settings);
        }
    }

    #[test]
    fn nonsense_is_skipped() {
        let text = "\u{feff}language=tlh\r\ntheme=pink\nno equals sign\n=\nshow_free=maybe\n\
                    admin_notice = no \npanel.tree_width=9999\npanel.top_height=-3\n\
                    column.name=1\ncolumn.files=abc\ncolumn.other=100\nsort=color\n\
                    target=nowhere\ntarget=c:\ntarget=C:\\\nfuture.key=1\n";
        let settings = Settings::parse(text);
        let mut expected = Settings {
            admin_notice: false,
            panels: Panels {
                tree_width: 900,
                ..Panels::default()
            },
            targets: vec![ScanTarget::parse("C:").expect("a drive")],
            ..Settings::default()
        };
        expected.columns.set(Column::Name, 40);
        assert_eq!(settings, expected);
        assert_eq!(Settings::parse(""), Settings::default());
    }

    #[test]
    fn targets_are_unique_and_limited() {
        let mut settings = Settings::default();
        for number in 0..20 {
            let target = ScanTarget::parse(&format!(r"C:\{}", number % 10)).expect("a path");
            settings.remember_target(&target);
        }
        let texts: Vec<String> = settings.targets.iter().map(ScanTarget::text).collect();
        assert_eq!(texts.len(), MAX_TARGETS);
        assert_eq!(texts.first().map(String::as_str), Some(r"C:\9"));
        assert_eq!(texts.last().map(String::as_str), Some(r"C:\2"));
    }

    #[test]
    fn saves_and_replaces_the_file() {
        let folder =
            std::env::temp_dir().join(format!("spacehawk-settings-{}", std::process::id()));
        let path = folder.join("inner").join("settings.txt");
        assert_eq!(Settings::load(&path), Settings::default());
        Settings::default().save(&path).expect("save");
        changed().save(&path).expect("replace");
        assert_eq!(Settings::load(&path), changed());
        assert!(!path.with_extension("tmp").exists());
        fs::remove_dir_all(&folder).expect("clean up");
    }
}
