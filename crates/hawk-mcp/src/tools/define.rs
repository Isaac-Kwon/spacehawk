//! The definitions of the tools. The schemas for the client and the check of the arguments
//! ([`super::args`]) both come from them.

use hawk_model::json::Json;

/// The most entries of a list.
pub(super) const MAX_LIMIT: u64 = 500;
const MAX_WAIT_SECONDS: u64 = 50;
const MAX_DAYS: u64 = 36_500;
/// JSON numbers are exact up to here in every client.
const MAX_SIZE: u64 = 1 << 53;
/// The longest path of Windows.
const MAX_PATH: usize = 32_767;

/// What values an argument has.
#[derive(Debug, Clone, Copy)]
pub(super) enum Kind {
    /// A text of so many characters.
    Text { min: usize, max: usize },
    Number {
        min: u64,
        max: u64,
        default: Option<u64>,
    },
    /// A date with or without a time, in UTC.
    Time,
    /// One of these words; the first is the default.
    Choice(&'static [&'static str]),
}

pub(super) struct Param {
    pub(super) name: &'static str,
    pub(super) kind: Kind,
    pub(super) required: bool,
    description: &'static str,
}

pub(super) struct Tool {
    pub(super) name: &'static str,
    title: &'static str,
    description: &'static str,
    pub(super) params: &'static [Param],
    /// Whether calling it again with the same arguments does nothing more.
    idempotent: bool,
}

const fn optional(name: &'static str, kind: Kind, description: &'static str) -> Param {
    Param {
        name,
        kind,
        required: false,
        description,
    }
}

const fn required(name: &'static str, kind: Kind, description: &'static str) -> Param {
    Param {
        name,
        kind,
        required: true,
        description,
    }
}

const SCAN_ID: Param = required(
    "scan_id",
    Kind::Text { min: 1, max: 100 },
    "The scan_id that the tool scan returned.",
);

const WAIT: Param = optional(
    "wait_seconds",
    Kind::Number {
        min: 0,
        max: MAX_WAIT_SECONDS,
        default: Some(20),
    },
    "How long to wait for the end of the scan. The scan goes on afterwards.",
);

const FOLDER: Param = optional(
    "path",
    Kind::Text {
        min: 0,
        max: MAX_PATH,
    },
    "A folder in the scan, as a full path or relative to the scanned one. Default: the scanned \
     folder itself.",
);

const fn limit(default: u64, description: &'static str) -> Param {
    optional(
        "limit",
        Kind::Number {
            min: 1,
            max: MAX_LIMIT,
            default: Some(default),
        },
        description,
    )
}

const LIMIT: Param = limit(30, "The most entries to list.");

const SIZE: Kind = Kind::Number {
    min: 0,
    max: MAX_SIZE,
    default: None,
};

/// All tools, in the order in which they are listed.
pub(super) const TOOLS: &[Tool] = &[
    Tool {
        name: "list_drives",
        title: "List drives",
        description: "Lists the drives with capacity, free and used space and file system, and \
                      whether each may be scanned. If the user has limited access to some \
                      folders, lists these too.",
        params: &[],
        idempotent: true,
    },
    Tool {
        name: "scan",
        title: "Scan a drive or folder",
        description: "Reads the names and sizes of everything in a drive or folder, never the \
                      contents of files, and keeps the result in memory. Returns a scan_id for \
                      the other tools, and the summary if the scan ends within wait_seconds. \
                      Otherwise the scan goes on: call scan_status. Scan once and use the \
                      scan_id again and again.",
        params: &[
            required(
                "path",
                Kind::Text {
                    min: 1,
                    max: MAX_PATH,
                },
                "The full path of a local drive or folder, such as C:\\ or C:\\Users.",
            ),
            WAIT,
        ],
        idempotent: false,
    },
    Tool {
        name: "scan_status",
        title: "State of a scan",
        description: "Waits for a scan and returns its progress, or the summary once it is done: \
                      totals, what could not be read, and the largest entries at the top.",
        params: &[SCAN_ID, WAIT],
        idempotent: true,
    },
    Tool {
        name: "close_scan",
        title: "Close a scan",
        description: "Stops a running scan, or drops the result of a finished one from memory. \
                      Nothing on the disk changes. Use it when a scan is no longer needed.",
        params: &[SCAN_ID],
        idempotent: true,
    },
    Tool {
        name: "list_folder",
        title: "List a folder",
        description: "Lists what is directly in a folder of a scan, largest allocated size \
                      first, with the share of the folder. \"flags\" is only there for special \
                      entries, such as link (never followed), online_only (takes little or no \
                      space here), hard_link (counted at another name) or unreadable. \
                      \"files\" also counts links, unlike the summary of the scan.",
        params: &[SCAN_ID, FOLDER, LIMIT],
        idempotent: true,
    },
    Tool {
        name: "largest_files",
        title: "Largest files",
        description: "Lists the largest files at any depth by allocated size. Conditions can be \
                      combined; all must hold.",
        params: &[
            SCAN_ID,
            FOLDER,
            optional(
                "name_contains",
                Kind::Text { min: 1, max: 255 },
                "Part of the file name, ignoring case.",
            ),
            optional(
                "extension",
                Kind::Text { min: 0, max: 255 },
                "The extension, such as mp4, ignoring case. An empty text means files without one.",
            ),
            optional("min_size", SIZE, "Smallest allocated size in bytes."),
            optional("max_size", SIZE, "Largest allocated size in bytes."),
            optional(
                "modified_after",
                Kind::Time,
                "Only files modified at this moment or later, in UTC: YYYY-MM-DD (the start of \
                 that day) or YYYY-MM-DDTHH:MM:SSZ.",
            ),
            optional(
                "modified_before",
                Kind::Time,
                "Only files modified at this moment or earlier, written as for modified_after.",
            ),
            LIMIT,
        ],
        idempotent: true,
    },
    Tool {
        name: "search",
        title: "Search names",
        description: "Finds files and folders by name or path, largest first. Words are \
                      separated by spaces and must all match, ignoring case; use double quotes \
                      for a word with spaces. A word matches any part of the name. With * (any \
                      characters) or ? (one character) it must match the whole name: *.log. A \
                      word with \\ or / is compared with the path below the scanned folder, seen \
                      as \\folder\\name: \\temp\\ finds what is in folders named temp, and \
                      *\\src\\*.rs all .rs files below any src. A word may also begin with the \
                      full path of the scanned folder.",
        params: &[
            SCAN_ID,
            required(
                "query",
                Kind::Text { min: 1, max: 1000 },
                "What to look for.",
            ),
            optional(
                "kind",
                Kind::Choice(&["both", "files", "folders"]),
                "Which entries to look for.",
            ),
            LIMIT,
        ],
        idempotent: true,
    },
    Tool {
        name: "file_types",
        title: "File types",
        description: "Shows how much space each kind of file (such as videos or archives) and \
                      each extension takes in the whole scan. An empty extension stands for \
                      files without one.",
        params: &[SCAN_ID, limit(30, "The most extensions to list.")],
        idempotent: true,
    },
    Tool {
        name: "cleanup_hints",
        title: "Cleanup hints",
        description: "Finds well-known data that often can be freed (caches, installer \
                      leftovers, crash dumps, virtual disks and so on), with an explanation for \
                      each group of what it is and how to free it safely. Pass the explanation \
                      on to the user, who decides; some of it must not be deleted by hand.",
        params: &[
            SCAN_ID,
            limit(20, "The most entries to list in each group."),
        ],
        idempotent: true,
    },
    Tool {
        name: "old_files",
        title: "Old files",
        description: "Lists the largest files and folders in which nothing was modified for a \
                      long time. This is not the time of the last use: programs, photos and \
                      archives are old and still needed.",
        params: &[
            SCAN_ID,
            optional(
                "days",
                Kind::Number {
                    min: 1,
                    max: MAX_DAYS,
                    default: Some(365),
                },
                "Days without a modification.",
            ),
            LIMIT,
        ],
        idempotent: true,
    },
    Tool {
        name: "build_output",
        title: "Build output",
        description: "Finds build output and installed packages of software projects that can be \
                      made again (Rust target, node_modules, .NET bin and obj, CMake, Gradle, \
                      Python environments), by project, with advice for each kind.",
        params: &[SCAN_ID, limit(30, "The most projects to list.")],
        idempotent: true,
    },
    Tool {
        name: "empty_folders",
        title: "Empty folders",
        description: "Finds folders that hold no file at any depth. Places of Windows and of \
                      programs are left out. Deleting them frees almost no space.",
        params: &[SCAN_ID, LIMIT],
        idempotent: true,
    },
    Tool {
        name: "list_snapshots",
        title: "List snapshots",
        description: "Lists the snapshots of earlier scans that the user has saved with \
                      spacehawk. Only the user can save one, in the spacehawk app.",
        params: &[],
        idempotent: true,
    },
    Tool {
        name: "compare_snapshot",
        title: "Compare with a snapshot",
        description: "Shows what has grown or shrunk between a saved snapshot and a finished \
                      scan of the same place, for one folder, largest change first. Go deeper by \
                      calling it again with the path of an entry.",
        params: &[
            SCAN_ID,
            required(
                "snapshot",
                Kind::Text { min: 1, max: 1000 },
                "The name of the snapshot, exactly as list_snapshots gives it.",
            ),
            FOLDER,
            LIMIT,
        ],
        idempotent: true,
    },
];

impl Param {
    fn schema(&self) -> Json {
        let mut entries = match self.kind {
            Kind::Text { min, max } => vec![
                ("type", "string".into()),
                ("minLength", min.into()),
                ("maxLength", max.into()),
            ],
            Kind::Number { min, max, default } => {
                let mut entries = vec![
                    ("type", "integer".into()),
                    ("minimum", min.into()),
                    ("maximum", max.into()),
                ];
                entries.extend(default.map(|default| ("default", default.into())));
                entries
            }
            Kind::Time => vec![
                ("type", "string".into()),
                (
                    "pattern",
                    r"^\d{4}-\d{2}-\d{2}(T\d{2}:\d{2}:\d{2}Z)?$".into(),
                ),
            ],
            Kind::Choice(options) => {
                let words: Vec<Json> = options.iter().map(|&word| word.into()).collect();
                let mut entries = vec![("type", "string".into()), ("enum", words.into())];
                entries.extend(options.first().map(|&first| ("default", first.into())));
                entries
            }
        };
        entries.push(("description", self.description.into()));
        entries_to_json(entries)
    }
}

fn entries_to_json(entries: Vec<(&str, Json)>) -> Json {
    Json::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

impl Tool {
    /// The definition for `tools/list`.
    pub(super) fn to_json(&self) -> Json {
        let properties = self.params.iter().map(|p| (p.name, p.schema())).collect();
        let required: Vec<Json> = self
            .params
            .iter()
            .filter(|param| param.required)
            .map(|param| param.name.into())
            .collect();
        Json::object([
            ("name", self.name.into()),
            ("title", self.title.into()),
            ("description", self.description.into()),
            (
                "inputSchema",
                Json::object([
                    ("type", "object".into()),
                    ("properties", entries_to_json(properties)),
                    ("required", required.into()),
                    ("additionalProperties", false.into()),
                ]),
            ),
            (
                "annotations",
                Json::object([
                    ("readOnlyHint", true.into()),
                    ("destructiveHint", false.into()),
                    ("idempotentHint", self.idempotent.into()),
                    ("openWorldHint", false.into()),
                ]),
            ),
        ])
    }
}
