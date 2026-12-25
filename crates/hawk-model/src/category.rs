//! Kinds of files, such as videos or documents, told by their extension.
//!
//! The name is all that is known: the contents of files are never read. An extension belongs
//! to one kind, the one that its large files usually are, because the totals are about size.

use std::collections::HashMap;
use std::fmt;
use std::sync::LazyLock;

use crate::ExtensionStat;

/// A kind of file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Videos,
    Pictures,
    Audio,
    Documents,
    Archives,
    /// Images of disks and the disks and saved memory of virtual machines.
    DiskImages,
    /// Programs, libraries, drivers and installers.
    Programs,
    /// Source code, settings and what compilers make for themselves.
    Development,
    /// Databases, mail stores, logs and crash dumps.
    Data,
    /// Temporary files, unfinished downloads and backups.
    Temporary,
    /// An extension that is not in the table.
    Other,
    NoExtension,
}

impl Category {
    pub const ALL: [Self; 12] = [
        Self::Videos,
        Self::Pictures,
        Self::Audio,
        Self::Documents,
        Self::Archives,
        Self::DiskImages,
        Self::Programs,
        Self::Development,
        Self::Data,
        Self::Temporary,
        Self::Other,
        Self::NoExtension,
    ];

    /// The kind of an extension in the form of [`ExtensionStat::extension`].
    pub fn of(extension: &str) -> Self {
        static KINDS: LazyLock<HashMap<&str, Category>> = LazyLock::new(|| {
            let pairs = EXTENSIONS
                .iter()
                .flat_map(|&(kind, extensions)| extensions.iter().map(move |&e| (e, kind)));
            pairs.collect()
        });
        if extension.is_empty() {
            return Self::NoExtension;
        }
        KINDS.get(extension).copied().unwrap_or(Self::Other)
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Videos => "videos",
            Self::Pictures => "pictures",
            Self::Audio => "music and audio",
            Self::Documents => "documents",
            Self::Archives => "archives",
            Self::DiskImages => "disk images and virtual disks",
            Self::Programs => "programs and libraries",
            Self::Development => "source code and developer data",
            Self::Data => "databases and logs",
            Self::Temporary => "temporary and backup files",
            Self::Other => "other",
            Self::NoExtension => "no extension",
        })
    }
}

/// The extensions of every kind, in lower case.
///
/// Some mean several things. Decided by what takes the space:
/// - `ts` is TypeScript here, not a recorded broadcast: it is in every `node_modules`. `mts`
///   and `m2ts` are videos of cameras; the TypeScript files of that name are tiny.
/// - `vhd` is a virtual disk, not VHDL (`vhdl`).
/// - `mdf` is a database of SQL Server, not a disc image.
/// - `jar` is a program, though it is a ZIP file inside.
/// - `egg` is an archive of ALZip or a Python package, which is an archive too.
/// - `dmp` is a crash dump.
///
/// Left out, and so [`Category::Other`], is what says nothing by itself: `bin`, `dat`, `data`,
/// `raw` (photo, sound or disk), `mod`, `key`, `pak`, `cache`.
const EXTENSIONS: [(Category, &[&str]); 10] = [
    (
        Category::Videos,
        &[
            "3g2", "3gp", "asf", "avi", "braw", "divx", "f4v", "flv", "insv", "lrv", "m2ts", "m2v",
            "m4v", "mkv", "mov", "mp4", "mpeg", "mpg", "mts", "mxf", "ogv", "r3d", "rm", "rmvb",
            "vob", "webm", "wmv",
        ],
    ),
    (
        Category::Pictures,
        &[
            "ai", "apng", "arw", "avif", "bmp", "cr2", "cr3", "cur", "dds", "dng", "emf", "eps",
            "exr", "gif", "hdr", "heic", "heif", "ico", "indd", "jfif", "jp2", "jpe", "jpeg",
            "jpg", "jxl", "kra", "nef", "orf", "pef", "png", "psb", "psd", "raf", "rw2", "srw",
            "svg", "tga", "tif", "tiff", "webp", "wmf", "xcf",
        ],
    ),
    (
        Category::Audio,
        &[
            "aac", "ac3", "aif", "aiff", "alac", "amr", "ape", "caf", "dff", "dsf", "dts", "flac",
            "m4a", "m4b", "m4r", "mid", "midi", "mka", "mp2", "mp3", "oga", "ogg", "opus", "wav",
            "wma", "wv",
        ],
    ),
    (
        Category::Documents,
        &[
            "azw3", "bib", "chm", "csv", "djvu", "doc", "docm", "docx", "dot", "dotx", "eml",
            "epub", "hwp", "hwpx", "hwt", "md", "mobi", "msg", "odp", "ods", "odt", "one", "oxps",
            "pdf", "potx", "pps", "ppsx", "ppt", "pptm", "pptx", "pub", "rtf", "tex", "tsv", "txt",
            "vsd", "vsdx", "xls", "xlsb", "xlsm", "xlsx", "xltx", "xps",
        ],
    ),
    (
        Category::Archives,
        &[
            "7z", "ace", "alz", "arj", "br", "bz2", "cab", "cpio", "crate", "deb", "egg", "gz",
            "lha", "lz", "lz4", "lzh", "lzma", "nupkg", "rar", "rpm", "tar", "tbz2", "tgz", "txz",
            "vsix", "whl", "xz", "z", "zip", "zipx", "zst",
        ],
    ),
    (
        Category::DiskImages,
        &[
            "avhd", "avhdx", "dmg", "esd", "gho", "img", "iso", "nrg", "nvram", "ova", "qcow",
            "qcow2", "swm", "vdi", "vhd", "vhds", "vhdx", "vmdk", "vmem", "vmrs", "vmsn", "vmss",
            "vsv", "wim",
        ],
    ),
    (
        Category::Programs,
        &[
            "aab",
            "apk",
            "appx",
            "appxbundle",
            "ax",
            "cpl",
            "dll",
            "drv",
            "dylib",
            "efi",
            "exe",
            "ipa",
            "jar",
            "msi",
            "msix",
            "msixbundle",
            "msp",
            "msu",
            "mui",
            "node",
            "ocx",
            "pyd",
            "scr",
            "so",
            "sys",
            "wasm",
            "winmd",
        ],
    ),
    (
        Category::Development,
        &[
            "a",
            "asm",
            "astro",
            "bat",
            "bc",
            "c",
            "cc",
            "cfg",
            "cjs",
            "class",
            "cmake",
            "cmd",
            "conf",
            "config",
            "cpp",
            "cs",
            "csproj",
            "css",
            "cts",
            "cxx",
            "d",
            "dart",
            "def",
            "env",
            "exp",
            "go",
            "gradle",
            "h",
            "hh",
            "hpp",
            "htm",
            "html",
            "hxx",
            "idb",
            "idl",
            "ilk",
            "inc",
            "ini",
            "inl",
            "ipch",
            "ipynb",
            "java",
            "js",
            "json",
            "json5",
            "jsonc",
            "jsonl",
            "jsx",
            "kt",
            "kts",
            "less",
            "lib",
            "ll",
            "lock",
            "lua",
            "m",
            "map",
            "mjs",
            "mk",
            "mm",
            "ndjson",
            "o",
            "obj",
            "pack",
            "patch",
            "pch",
            "pdb",
            "php",
            "pl",
            "pm",
            "po",
            "properties",
            "proto",
            "ps1",
            "psd1",
            "psm1",
            "py",
            "pyc",
            "pyi",
            "pyo",
            "pyx",
            "r",
            "rb",
            "rc",
            "resx",
            "rlib",
            "rmeta",
            "rs",
            "s",
            "sass",
            "scala",
            "scss",
            "sh",
            "sln",
            "sql",
            "svelte",
            "sv",
            "svh",
            "swift",
            "tcl",
            "toml",
            "ts",
            "tsx",
            "v",
            "vb",
            "vbs",
            "vcxproj",
            "vhdl",
            "vue",
            "xaml",
            "xhtml",
            "xml",
            "xsd",
            "xsl",
            "xslt",
            "yaml",
            "yml",
            "zig",
        ],
    ),
    (
        Category::Data,
        &[
            "accdb",
            "blf",
            "db",
            "db-shm",
            "db-wal",
            "db3",
            "dbf",
            "dmp",
            "edb",
            "etl",
            "evt",
            "evtx",
            "fdb",
            "frm",
            "hdmp",
            "ibd",
            "ldb",
            "ldf",
            "log",
            "mdb",
            "mdf",
            "mdmp",
            "myd",
            "myi",
            "ndf",
            "ost",
            "pst",
            "rdb",
            "sdb",
            "sqlite",
            "sqlite-shm",
            "sqlite-wal",
            "sqlite3",
            "wal",
        ],
    ),
    (
        Category::Temporary,
        &[
            "aria2",
            "backup",
            "bak",
            "bkf",
            "bkp",
            "chk",
            "crdownload",
            "mrimg",
            "old",
            "orig",
            "part",
            "partial",
            "swo",
            "swp",
            "temp",
            "tib",
            "tibx",
            "tmp",
            "vbk",
        ],
    ),
];

/// The files of one kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryStat {
    pub category: Category,
    pub files: u64,
    pub logical: u64,
    pub allocated: u64,
    /// Positions in the list the totals were made from, in the order of that list.
    pub extensions: Vec<usize>,
}

/// Totals per kind over the extensions of a tree, largest allocated size first. Kinds without
/// files are left out.
pub fn category_stats(extensions: &[ExtensionStat]) -> Vec<CategoryStat> {
    let mut stats = Category::ALL.map(|category| CategoryStat {
        category,
        files: 0,
        logical: 0,
        allocated: 0,
        extensions: Vec::new(),
    });
    for (position, extension) in extensions.iter().enumerate() {
        let category = Category::of(&extension.extension);
        if let Some(stat) = stats.iter_mut().find(|stat| stat.category == category) {
            stat.files = stat.files.saturating_add(extension.files);
            stat.logical = stat.logical.saturating_add(extension.logical);
            stat.allocated = stat.allocated.saturating_add(extension.allocated);
            stat.extensions.push(position);
        }
    }
    let mut stats: Vec<CategoryStat> = stats
        .into_iter()
        .filter(|stat| !stat.extensions.is_empty())
        .collect();
    // Stable, so equal sizes stay in the order of the kinds.
    stats.sort_by_key(|stat| std::cmp::Reverse((stat.allocated, stat.logical)));
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::generate;

    #[test]
    fn every_extension_is_listed_once_as_the_statistics_write_it() {
        let mut seen = HashMap::new();
        for (kind, extensions) in EXTENSIONS {
            assert!(!matches!(kind, Category::Other | Category::NoExtension));
            for &extension in extensions {
                assert_eq!(seen.insert(extension, kind), None, "{extension} twice");
                assert_eq!(extension.to_lowercase(), extension);
                assert!(!extension.is_empty() && !extension.contains('.'));
                assert_eq!(Category::of(extension), kind);
            }
        }
    }

    #[test]
    fn unknown_and_missing_extensions_have_kinds_of_their_own() {
        for extension in ["bin", "dat", "raw", "quux", "한글"] {
            assert_eq!(Category::of(extension), Category::Other, "{extension}");
        }
        assert_eq!(Category::of(""), Category::NoExtension);
    }

    #[test]
    fn groups_extensions_largest_kind_first() {
        let stat = |extension: &str, files, logical, allocated| ExtensionStat {
            extension: extension.to_string(),
            files,
            logical,
            allocated,
        };
        let extensions = [
            stat("mp4", 1, 90, 100),
            stat("jpg", 5, 70, 80),
            stat("png", 2, 50, 60),
            stat("", 1, 3, 4),
            stat("mkv", 1, 1, 2),
        ];
        let found = category_stats(&extensions);
        let found: Vec<_> = found
            .iter()
            .map(|s| {
                (
                    s.category,
                    s.files,
                    s.logical,
                    s.allocated,
                    &s.extensions[..],
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                (Category::Pictures, 7, 120, 140, &[1, 2][..]),
                (Category::Videos, 2, 91, 102, &[0, 4][..]),
                (Category::NoExtension, 1, 3, 4, &[3][..]),
            ]
        );
        assert_eq!(category_stats(&[]), []);
    }

    #[test]
    fn nothing_is_lost_between_extensions_and_kinds() {
        for seed in 1..=20 {
            let extensions = generate(seed, 3000).extension_stats();
            let kinds = category_stats(&extensions);
            let sum = |of: fn(&ExtensionStat) -> u64| extensions.iter().map(of).sum::<u64>();
            let total = |of: fn(&CategoryStat) -> u64| kinds.iter().map(of).sum::<u64>();
            assert_eq!(total(|s| s.files), sum(|s| s.files), "seed {seed}");
            assert_eq!(total(|s| s.logical), sum(|s| s.logical), "seed {seed}");
            assert_eq!(total(|s| s.allocated), sum(|s| s.allocated), "seed {seed}");
            let mut positions: Vec<usize> =
                kinds.iter().flat_map(|s| s.extensions.clone()).collect();
            positions.sort_unstable();
            assert!(positions.into_iter().eq(0..extensions.len()), "seed {seed}");
        }
    }
}
