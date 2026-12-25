//! The help of `hawk`. One table describes every command: the overview, `hawk help <command>`,
//! the shell completion and the check for unknown commands all use it, so a new command needs
//! a row in [`COMMANDS`] before `args::parse` accepts it.

use std::ffi::OsString;
use std::fmt::{self, Write};

use crate::args::Command;

/// Where the overview lists a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Everyday,
    Checks,
    Help,
    /// Only named in the overview.
    Development,
}

/// An option of a command.
#[derive(Debug, Clone, Copy)]
pub struct Opt {
    pub name: &'static str,
    /// The placeholder of its value; empty if it takes none.
    pub value: &'static str,
    pub text: &'static str,
}

/// A command.
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    /// As typed: one word, or two such as `bench treemap`.
    pub name: &'static str,
    pub group: Group,
    /// What follows the name, one string for each form of the command. What is not in
    /// brackets is required.
    pub syntax: &'static [&'static str],
    pub summary: &'static str,
    /// Lines of at most 95 characters; may be empty.
    pub details: &'static str,
    pub options: &'static [Opt],
}

const fn option(name: &'static str, value: &'static str, text: &'static str) -> Opt {
    Opt { name, value, text }
}

const MFT: Opt = option(
    "--mft",
    "",
    "Only read the MFT; fail if that is not possible",
);
const WALK: Opt = option("--walk", "", "Only walk the folders");
const REPORT: Opt = option("--report", "<path>", "Also write the output to this file");
const FORCE: Opt = option("--force", "", "Replace an existing file");
const TOP: Opt = option("--top", "<N>", "List at most N entries (default 20)");
const JSON: Opt = option("--json", "", "Print one JSON object instead of text");
const DIR: Opt = option(
    "--dir",
    "<dir>",
    "Folder for the test files (default: the temporary folder)",
);
const SEED: Opt = option("--seed", "<S>", "Seed of the generated files (default 1)");

/// Every command, in the order of the overview.
pub const COMMANDS: &[Entry] = &[
    Entry {
        name: "scan",
        group: Group::Everyday,
        syntax: &[
            "<PATH> [--mft | --walk] [--top <N>] [--threads <N>] [--files] [--json] [--report <path>]",
        ],
        summary: "The largest items directly in a folder, or the largest files",
        details: "\
Lists the largest direct children of PATH, or with --files the largest files in it.
The root of an NTFS drive is read through its MFT if that is possible (administrator rights)
and walked otherwise; --mft and --walk allow only one of the two. Walked sizes are estimates.
--report saves the text output and cannot be combined with --json.",
        options: &[
            option(
                "--files",
                "",
                "List the largest files instead of the children",
            ),
            TOP,
            MFT,
            WALK,
            option(
                "--threads",
                "<N>",
                "Threads that walk the folders, 1 to 256",
            ),
            JSON,
            REPORT,
        ],
    },
    Entry {
        name: "tree",
        group: Group::Everyday,
        syntax: &[
            "<PATH> [--depth <N>] [--top <N>] [--min <SIZE>] [--files] [--mft | --walk] [--json]",
        ],
        summary: "The folders as an indented tree, the largest first",
        details: "\
What the limits hide is summed for each folder.
SIZE is a number with a unit, such as 500M or 2G; units are multiples of 1024.",
        options: &[
            option("--depth", "<N>", "Levels to show, 1 to 64 (default 3)"),
            option(
                "--top",
                "<N>",
                "Show at most N entries of each folder (default 10)",
            ),
            option("--min", "<SIZE>", "Hide what is smaller than SIZE"),
            option("--files", "", "Also show files"),
            MFT,
            WALK,
            JSON,
        ],
    },
    Entry {
        name: "find",
        group: Group::Everyday,
        syntax: &["<PATH> <QUERY> [--files | --folders] [--top <N>] [--mft | --walk] [--json]"],
        summary: "The largest files and folders whose name or path matches",
        details: "\
Lists the largest files and folders that match all words of QUERY, ignoring case. A word
matches a part of the name, with * or ? the whole name, and with \\ or / the path below PATH
(* also stands for \\). Quote QUERY for the shell; \"quotes\" in it keep spaces in a word.

  hawk find C:\\ *.iso                    files and folders with this ending
  hawk find C:\\ \"backup 2024\"            names with both words
  hawk find C:\\ \\node_modules\\ --top 5   what is in folders of this name",
        options: &[
            option("--files", "", "Only files"),
            option("--folders", "", "Only folders"),
            TOP,
            MFT,
            WALK,
            JSON,
        ],
    },
    Entry {
        name: "types",
        group: Group::Everyday,
        syntax: &["<PATH> [--mft | --walk] [--json]"],
        summary: "Sizes by kind of file, such as videos or documents",
        details: "Adds up the sizes by kind of file and names the largest extensions of each kind.",
        options: &[MFT, WALK, JSON],
    },
    Entry {
        name: "drives",
        group: Group::Everyday,
        syntax: &["[--json]"],
        summary: "The drives with their capacity and free space",
        details: "",
        options: &[JSON],
    },
    Entry {
        name: "info",
        group: Group::Everyday,
        syntax: &["<PATH> [--json]"],
        summary: "Details of one folder",
        details: "Describes a folder: its sizes, dates, attributes, largest files and extensions.",
        options: &[JSON],
    },
    Entry {
        name: "hints",
        group: Group::Everyday,
        syntax: &["<PATH> [--json]"],
        summary: "Data that is often worth cleaning up, with explanations",
        details: "It never deletes anything.",
        options: &[JSON],
    },
    Entry {
        name: "old",
        group: Group::Everyday,
        syntax: &["<PATH> [--days <N>] [--top <N>] [--json]"],
        summary: "Files and folders not modified for a long time",
        details: "Lists files and folders in which nothing was modified for N days.",
        options: &[
            option("--days", "<N>", "Age in days, 1 to 36500 (default 365)"),
            TOP,
            JSON,
        ],
    },
    Entry {
        name: "builds",
        group: Group::Everyday,
        syntax: &["<PATH> [--top <N>] [--json]"],
        summary: "Build output by project, such as target or node_modules",
        details: "It never deletes anything.",
        options: &[
            option("--top", "<N>", "List at most N projects (default 20)"),
            JSON,
        ],
    },
    Entry {
        name: "empty",
        group: Group::Everyday,
        syntax: &["<PATH> [--top <N>] [--mft | --walk] [--json]"],
        summary: "Folders without any files",
        details: "It never deletes anything. Some programs expect their empty folders.",
        options: &[TOP, MFT, WALK, JSON],
    },
    Entry {
        name: "mcp",
        group: Group::Everyday,
        syntax: &["[--allow <PATH>]..."],
        summary: "Let an AI client such as Claude look at your drives (MCP server)",
        details: "\
The client starts this itself and talks to it over standard input and output (Model Context
Protocol); nothing listens on a network. It can scan and list, and nothing else: there is no
tool that deletes, moves or writes. The names and sizes that it finds go to the AI service that
the client uses. --allow may be given several times.",
        options: &[option(
            "--allow",
            "<PATH>",
            "Only scan this folder and what is in it (default: every local folder)",
        )],
    },
    Entry {
        name: "snapshot",
        group: Group::Everyday,
        syntax: &["<PATH> --out <file> [--force]"],
        summary: "Save a scan, to compare it later with diff",
        details: "An existing file is replaced only with --force.",
        options: &[
            option("--out", "<file>", "The file to write, usually *.hawksnap"),
            FORCE,
        ],
    },
    Entry {
        name: "diff",
        group: Group::Everyday,
        syntax: &["<OLD> <NEW> [--depth <N>] [--top <N>] [--json]"],
        summary: "What has grown or shrunk since a snapshot",
        details: "\
Compares two snapshots, or a snapshot with a folder: OLD is a snapshot, NEW a snapshot or a
folder to scan now.",
        options: &[
            option("--depth", "<N>", "Levels to show, 1 to 64 (default 3)"),
            option(
                "--top",
                "<N>",
                "Show at most N entries of each folder (default 10)",
            ),
            JSON,
        ],
    },
    Entry {
        name: "export",
        group: Group::Everyday,
        syntax: &[
            "<PATH> --csv <file> [--folders-only] [--force]",
            "<PATH> --json <file> [--folders-only] [--force]",
        ],
        summary: "Write all files and folders to a CSV or JSON file",
        details: "An existing file is replaced only with --force.",
        options: &[
            option("--csv", "<file>", "Write CSV to this file"),
            option("--json", "<file>", "Write JSON to this file"),
            option("--folders-only", "", "Leave out the files"),
            FORCE,
        ],
    },
    Entry {
        name: "reconcile",
        group: Group::Checks,
        syntax: &["<DRIVE> [--report <path>]"],
        summary: "Compare a scan with the used space that Windows reports",
        details: "DRIVE is written like C:",
        options: &[REPORT],
    },
    Entry {
        name: "compare",
        group: Group::Checks,
        syntax: &["<DRIVE> [--top <N>] [--report <path>]"],
        summary: "Scan a drive in both ways and explain the differences",
        details: "\
Reads the MFT, walks the folders and compares the two. It needs administrator rights.
DRIVE is written like C:",
        options: &[
            option(
                "--top",
                "<N>",
                "List at most N folders with differences (default 20)",
            ),
            REPORT,
        ],
    },
    Entry {
        name: "check-sizes",
        group: Group::Checks,
        syntax: &["<PATH> [--sample <N>] [--report <path>]"],
        summary: "Compare estimated sizes with those that Windows reports",
        details: "Walks PATH and asks Windows for the allocated size of a sample of its files.",
        options: &[
            option("--sample", "<N>", "Files to compare (default 2000)"),
            REPORT,
        ],
    },
    Entry {
        name: "help",
        group: Group::Help,
        syntax: &["[<command>]"],
        summary: "This overview, or the options of a command",
        details: "\
\"hawk <command> --help\" and \"hawk <command> -h\" show the same as \"hawk help <command>\";
\"hawk\", \"hawk --help\" and \"hawk -h\" show the overview.",
        options: &[],
    },
    Entry {
        name: "completions",
        group: Group::Help,
        syntax: &["powershell"],
        summary: "Print a script that lets the Tab key complete commands",
        details: "\
The script completes the commands and options of hawk in Windows PowerShell 5.1 and in
PowerShell 7. To load it in every new window, add this line to your PowerShell profile:

  hawk completions powershell | Out-String | Invoke-Expression

$PROFILE holds the path of that file, which may not exist yet; the two versions of PowerShell
have one each. PowerShell reads it only if its execution policy allows scripts. hawk must be
in a folder of PATH. hawk itself never changes the profile. Windows PowerShell 5.1 completes an
option only after its first letter, as in --j.",
        options: &[],
    },
    Entry {
        name: "version",
        group: Group::Help,
        syntax: &[""],
        summary: "Print the version; also --version and -V",
        details: "",
        options: &[],
    },
    Entry {
        name: "bench synthetic",
        group: Group::Development,
        syntax: &["[--files <N>] [--seed <S>]"],
        summary: "Time the file tree with generated files",
        details: "It does not read the disk.",
        options: &[
            option(
                "--files",
                "<N>",
                "Files to generate, 0 to 20000000 (default 1000000)",
            ),
            SEED,
        ],
    },
    Entry {
        name: "bench treemap",
        group: Group::Development,
        syntax: &["[--files <N>] [--seed <S>] [--width <PX>] [--height <PX>]"],
        summary: "Time the treemap with generated files",
        details: "It does not read the disk.",
        options: &[
            option(
                "--files",
                "<N>",
                "Files to generate, 1 to 20000000 (default 2000000)",
            ),
            SEED,
            option(
                "--width",
                "<PX>",
                "Width of the picture, 1 to 16384 (default 3840)",
            ),
            option(
                "--height",
                "<PX>",
                "Height of the picture, 1 to 16384 (default 2160)",
            ),
        ],
    },
    Entry {
        name: "feasibility boot-sector",
        group: Group::Development,
        syntax: &["<DRIVE> [--report <path>]"],
        summary: "Read the boot sector of a drive",
        details: "It needs administrator rights. DRIVE is written like C:",
        options: &[REPORT],
    },
    Entry {
        name: "feasibility volume-props",
        group: Group::Development,
        syntax: &["<DRIVE> [--report <path>]"],
        summary: "Ask Windows for the capacity and free space of a drive",
        details: "DRIVE is written like C:",
        options: &[REPORT],
    },
    Entry {
        name: "feasibility recycle",
        group: Group::Development,
        syntax: &["[--dir <dir>] [--report <path>]"],
        summary: "Check that a deleted test file arrives in the Recycle Bin",
        details: "",
        options: &[DIR, REPORT],
    },
    Entry {
        name: "feasibility alloc-size",
        group: Group::Development,
        syntax: &["[--dir <dir>] [--report <path>]"],
        summary: "Check the allocated size of a sparse test file",
        details: "",
        options: &[DIR, REPORT],
    },
];

const EXIT_CODES: &str = "exit codes: 0 = PASS, 1 = FAIL, 2 = usage error, 3 = SKIP";

const JSON_NOTES: &str = "\
--json prints one object in one line of ASCII. It starts with version, command and ok; if ok
is false, error says why. Sizes are in bytes, times in UTC (ISO 8601), and what is unknown is
null. The exit codes stay the same.";

impl Entry {
    /// The first word, which is all of the name except in a group such as `bench`.
    pub fn first_word(&self) -> &'static str {
        self.name
            .split_once(' ')
            .map_or(self.name, |(word, _)| word)
    }

    /// The second word, if the command belongs to a group.
    pub fn second_word(&self) -> Option<&'static str> {
        self.name.split_once(' ').map(|(_, word)| word)
    }

    /// Whether this is the command `topic` or belongs to the group `topic`.
    fn belongs_to(&self, topic: &str) -> bool {
        self.name == topic || (self.first_word() == topic && self.second_word().is_some())
    }

    fn describe(&self, out: &mut impl Write) -> fmt::Result {
        writeln!(out, "{}", self.summary)?;
        for syntax in self.syntax {
            writeln!(
                out,
                "{}",
                format!("  hawk {} {syntax}", self.name).trim_end()
            )?;
        }
        if !self.options.is_empty() {
            writeln!(out, "\noptions:")?;
        }
        let label = |option: &Opt| {
            let label = format!("{} {}", option.name, option.value);
            label.trim_end().to_string()
        };
        let width = self.options.iter().map(|o| label(o).len()).max();
        for option in self.options {
            let width = width.unwrap_or(0);
            writeln!(out, "  {:<width$}  {}", label(option), option.text)?;
        }
        if !self.details.is_empty() {
            writeln!(out, "\n{}", self.details)?;
        }
        Ok(())
    }
}

/// The text of `hawk help`, or of `hawk help <topic>` for a topic from [`parse`].
pub fn text(topic: Option<&str>) -> String {
    let mut out = String::new();
    // Writing to a string cannot fail.
    let _ = match topic {
        Some(topic) => describe(topic, &mut out),
        None => overview(&mut out),
    };
    out
}

pub fn version() -> String {
    format!("hawk {}\n", env!("CARGO_PKG_VERSION"))
}

fn overview(out: &mut impl Write) -> fmt::Result {
    write!(out, "{}", version())?;
    writeln!(
        out,
        "Shows what fills a Windows drive. It never deletes your files."
    )?;
    writeln!(out, "\nusage: hawk <command> [arguments]")?;
    let groups = [
        (Group::Everyday, "everyday commands"),
        (Group::Checks, "checks"),
        (Group::Help, "help"),
    ];
    let listed = |entry: &&Entry| entry.group != Group::Development;
    let names = COMMANDS.iter().filter(listed).map(|entry| entry.name.len());
    let width = names.max().unwrap_or(0);
    for (group, title) in groups {
        writeln!(out, "\n{title}:")?;
        for entry in COMMANDS.iter().filter(|entry| entry.group == group) {
            writeln!(out, "  {:<width$}  {}", entry.name, entry.summary)?;
        }
    }
    let development = first_words(|entry| entry.group == Group::Development);
    writeln!(out, "\ndevelopment: {}", development.join(", "))?;
    writeln!(
        out,
        "\n\"hawk help <command>\" shows the options of a command."
    )?;
    writeln!(out, "{EXIT_CODES}")
}

fn describe(topic: &str, out: &mut impl Write) -> fmt::Result {
    let entries = || COMMANDS.iter().filter(|entry| entry.belongs_to(topic));
    for (number, entry) in entries().enumerate() {
        if number > 0 {
            writeln!(out)?;
        }
        entry.describe(out)?;
    }
    let is_json = |option: &Opt| option.name == "--json" && option.value.is_empty();
    if entries().any(|entry| entry.options.iter().any(is_json)) {
        writeln!(out, "\n{JSON_NOTES}")?;
    }
    writeln!(out, "\n{EXIT_CODES}")
}

/// The first words of the commands that `wanted` accepts, each once.
pub fn first_words(wanted: impl Fn(&Entry) -> bool) -> Vec<&'static str> {
    let entries = COMMANDS.iter().filter(|entry| wanted(entry));
    let mut words: Vec<_> = entries.map(Entry::first_word).collect();
    // The commands of a group follow one another.
    words.dedup();
    words
}

/// The second words of the commands of a group; empty for a command without a group.
pub fn second_words(group: &str) -> Vec<&'static str> {
    let entries = COMMANDS.iter().filter(|entry| entry.first_word() == group);
    entries.filter_map(Entry::second_word).collect()
}

/// Parses what the table alone decides: every form of help, the version, the completions, and
/// unknown commands. `None` leaves the arguments to `args::parse`.
pub fn parse(arguments: &[OsString]) -> Result<Option<Command>, String> {
    if arguments.is_empty() {
        return Ok(Some(Command::Help(None)));
    }
    let (topic, rest) = find_topic(arguments)?;
    // `-h` further on may be a word to find, and a folder of that name is written `.\-h`.
    if rest.first().is_some_and(|first| first == "-h") || rest.iter().any(|text| text == "--help") {
        return Ok(Some(Command::Help(Some(topic))));
    }
    let command = match topic {
        "help" if rest.is_empty() => Command::Help(None),
        "help" => {
            let (topic, rest) = find_topic(rest)?;
            no_more(rest)?;
            Command::Help(Some(topic))
        }
        "version" => {
            no_more(rest)?;
            Command::Version
        }
        "completions" => {
            let (shell, rest) = rest.split_first().ok_or("missing the shell: powershell")?;
            if shell != "powershell" {
                return Err(format!("only powershell is supported: {}", shell.display()));
            }
            no_more(rest)?;
            Command::Completions
        }
        _ => {
            let words = second_words(topic);
            if !words.is_empty() {
                return Err(match rest.first() {
                    Some(argument) => format!("unexpected argument: {}", argument.display()),
                    None => format!("missing command after {topic}: {}", words.join(" or ")),
                });
            }
            return Ok(None);
        }
    };
    Ok(Some(command))
}

/// Takes the name of a command or group from the front of the arguments.
fn find_topic(arguments: &[OsString]) -> Result<(&'static str, &[OsString]), String> {
    let (typed, rest) = arguments.split_first().ok_or("missing command")?;
    let typed = typed.to_string_lossy();
    let name = match typed.as_ref() {
        "-h" | "--help" => "help",
        "-V" | "--version" => "version",
        other => other,
    };
    let words = first_words(|_| true);
    let first = words.iter().find(|word| **word == name);
    let first = *first.ok_or_else(|| unknown("command", &typed, &words))?;

    let words = second_words(first);
    let Some((typed, after)) = rest.split_first().filter(|_| !words.is_empty()) else {
        return Ok((first, rest));
    };
    let typed = typed.to_string_lossy();
    if typed.starts_with('-') {
        return Ok((first, rest));
    }
    let entry = COMMANDS
        .iter()
        .find(|entry| entry.first_word() == first && entry.second_word() == Some(&*typed))
        .ok_or_else(|| unknown(&format!("{first} command"), &typed, &words))?;
    Ok((entry.name, after))
}

fn no_more(rest: &[OsString]) -> Result<(), String> {
    rest.first().map_or(Ok(()), |argument| {
        Err(format!("unexpected argument: {}", argument.display()))
    })
}

fn unknown(what: &str, typed: &str, names: &[&str]) -> String {
    let guess = closest(typed, names).map(|name| format!(" (did you mean {name}?)"));
    format!("unknown {what}: {typed}{}", guess.unwrap_or_default())
}

/// Where to read more after a usage error.
pub fn pointer(arguments: &[OsString]) -> String {
    let topic = find_topic(arguments).map_or("", |(topic, _)| topic);
    let topic = if topic == "help" { "" } else { topic };
    let text = format!("See: hawk help {topic}");
    text.trim_end().to_string()
}

/// The name most like what was typed, unless more than half of that would have to change.
fn closest<'a>(typed: &str, names: &[&'a str]) -> Option<&'a str> {
    let typed: Vec<char> = typed.to_lowercase().chars().collect();
    let distances = names.iter().map(|name| (distance(&typed, name), *name));
    let (edits, name) = distances.min_by_key(|(edits, _)| *edits)?;
    (edits <= 2 && edits * 2 <= typed.len()).then_some(name)
}

/// How many characters to insert, delete or replace to turn `from` into `to` (Levenshtein).
fn distance(from: &[char], to: &str) -> usize {
    let to: Vec<char> = to.chars().collect();
    // The distances from what was read of `from` to every beginning of `to`.
    let mut row: Vec<usize> = (0..=to.len()).collect();
    for (read, a) in (1..).zip(from) {
        let mut next = vec![read];
        let mut left = read;
        for (b, above) in to.iter().zip(row.windows(2)) {
            let &[diagonal, above] = above else { continue };
            left = (diagonal + usize::from(a != b))
                .min(above + 1)
                .min(left + 1);
            next.push(left);
        }
        row = next;
    }
    row.last().copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args;

    /// The commands of the table that `args::parse` handles.
    fn parsed() -> impl Iterator<Item = &'static Entry> {
        COMMANDS.iter()
    }

    fn os(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    fn accepts(words: &[&str]) -> bool {
        let (_, rest) = args::take_json(os(words));
        args::parse(&rest).is_ok()
    }

    /// A value for a placeholder; any other word stands for itself.
    fn sample(word: &'static str) -> &'static str {
        match word {
            "<PATH>" | "<OLD>" | "<NEW>" | "<path>" | "<file>" | "<dir>" => "d",
            "<QUERY>" => "word",
            "<DRIVE>" => "C:",
            "<N>" | "<S>" | "<PX>" => "1",
            "<SIZE>" => "500M",
            word => {
                assert!(!word.starts_with('<'), "no sample for {word}");
                word
            }
        }
    }

    /// The name and what the syntax requires after it.
    fn shortest(entry: &Entry, syntax: &'static str) -> Vec<&'static str> {
        let required = syntax.split('[').next().unwrap_or("");
        let words = required.split_whitespace().map(sample);
        entry.name.split(' ').chain(words).collect()
    }

    #[test]
    fn the_parser_accepts_every_command_and_option_of_the_table() {
        for entry in parsed() {
            for syntax in entry.syntax {
                let line = shortest(entry, syntax);
                assert!(accepts(&line), "{line:?}");
            }
            for option in entry.options {
                let accepted = entry.syntax.iter().any(|syntax| {
                    let mut line = shortest(entry, syntax);
                    if !line.contains(&option.name) {
                        line.push(option.name);
                        line.extend(Some(option.value).filter(|v| !v.is_empty()).map(sample));
                    }
                    accepts(&line)
                });
                assert!(accepted, "{} {}", entry.name, option.name);
            }
        }
    }

    #[test]
    fn the_syntax_names_exactly_the_options_of_the_table() {
        for entry in COMMANDS {
            let syntax = entry.syntax.join(" | ");
            let tokens: Vec<&str> = syntax
                .split([' ', '[', ']'])
                .filter(|token| !token.is_empty())
                .collect();
            for token in tokens.iter().filter(|token| token.starts_with("--")) {
                assert!(
                    entry.options.iter().any(|option| option.name == *token),
                    "{} {token}",
                    entry.name
                );
            }
            for option in entry.options {
                let position = tokens.iter().position(|token| *token == option.name);
                let next = position.map(|position| tokens.get(position + 1).copied());
                let next = next.unwrap_or_else(|| panic!("{} {}", entry.name, option.name));
                let value = next.filter(|next| next.starts_with('<')).unwrap_or("");
                assert_eq!(value, option.value, "{} {}", entry.name, option.name);
            }
        }
    }

    #[test]
    fn json_is_in_the_table_where_the_parser_takes_it() {
        for entry in parsed() {
            let in_table = entry
                .options
                .iter()
                .any(|option| option.name == "--json" && option.value.is_empty());
            let taken = args::take_json(os(&[entry.name, "--json"])).0;
            assert_eq!(in_table, taken, "{}", entry.name);
        }
    }

    #[test]
    fn every_form_of_help_is_understood() {
        let topic = |words: &[&str]| match parse(&os(words)) {
            Ok(Some(Command::Help(topic))) => topic,
            other => panic!("{words:?}: {other:?}"),
        };
        for words in [&[][..], &["help"], &["--help"], &["-h"]] {
            assert_eq!(topic(words), None);
        }
        for words in [
            &["help", "find"][..],
            &["--help", "find"],
            &["find", "--help"],
            &["find", "-h"],
            &["find", "d", "x", "--top", "--help"],
        ] {
            assert_eq!(topic(words), Some("find"));
        }
        assert_eq!(topic(&["help", "help"]), Some("help"));
        assert_eq!(topic(&["help", "bench"]), Some("bench"));
        assert_eq!(topic(&["bench", "-h"]), Some("bench"));
        assert_eq!(topic(&["bench", "treemap", "-h"]), Some("bench treemap"));
        assert_eq!(topic(&["help", "bench", "treemap"]), Some("bench treemap"));
        // Here it is what to find.
        assert_eq!(parse(&os(&["find", "d", "-h"])), Ok(None));
    }

    #[test]
    fn parses_version_and_completions() {
        for words in [["version"], ["--version"], ["-V"]] {
            assert_eq!(parse(&os(&words)), Ok(Some(Command::Version)));
        }
        assert_eq!(
            parse(&os(&["completions", "powershell"])),
            Ok(Some(Command::Completions))
        );
        for words in [
            &["version", "x"][..],
            &["completions"],
            &["completions", "bash"],
            &["completions", "powershell", "x"],
            &["help", "find", "x"],
            &["help", "me"],
        ] {
            assert!(parse(&os(words)).is_err(), "{words:?}");
        }
    }

    #[test]
    fn usage_errors_name_the_closest_command_and_where_to_read_more() {
        let error = |words: &[&str]| {
            let words = os(words);
            let message = args::parse(&words).expect_err("usage error");
            (message, pointer(&words))
        };
        for (words, message, more) in [
            (
                &["fnid", "d"][..],
                "unknown command: fnid (did you mean find?)",
                "See: hawk help",
            ),
            (&["xyzzy"], "unknown command: xyzzy", "See: hawk help"),
            (&["help", "me"], "unknown command: me", "See: hawk help"),
            (&["find", "d"], "missing <QUERY>", "See: hawk help find"),
            (
                &["bench"],
                "missing command after bench: synthetic or treemap",
                "See: hawk help bench",
            ),
            (
                &["bench", "treemp"],
                "unknown bench command: treemp (did you mean treemap?)",
                "See: hawk help",
            ),
            (
                &["bench", "treemap", "x"],
                "unexpected argument: x",
                "See: hawk help bench treemap",
            ),
        ] {
            assert_eq!(error(words), (message.to_string(), more.to_string()));
        }
    }

    #[test]
    fn measures_the_distance_between_words() {
        let distance = |from: &str, to| distance(&from.chars().collect::<Vec<_>>(), to);
        assert_eq!(distance("", ""), 0);
        assert_eq!(distance("", "abc"), 3);
        assert_eq!(distance("abc", ""), 3);
        assert_eq!(distance("scan", "scan"), 0);
        assert_eq!(distance("kitten", "sitting"), 3);
        assert_eq!(closest("SCAN", &["types", "scan"]), Some("scan"));
        assert_eq!(closest("exprt", &["empty", "export"]), Some("export"));
        assert_eq!(closest("x", &["old"]), None);
        assert_eq!(closest("", &["old"]), None);
    }

    #[test]
    fn the_overview_has_one_line_per_command_and_only_names_development() {
        let overview = text(None);
        for entry in COMMANDS {
            let shown = overview.contains(&format!("  {}", entry.summary));
            assert_eq!(shown, entry.group != Group::Development, "{}", entry.name);
        }
        assert!(overview.contains("\ndevelopment: bench, feasibility\n"));
    }

    #[test]
    fn the_help_fits_into_a_window() {
        let mut texts = vec![text(None)];
        texts.extend(COMMANDS.iter().map(|entry| text(Some(entry.name))));
        let group = text(Some("bench"));
        assert!(group.contains("hawk bench synthetic") && group.contains("hawk bench treemap"));
        texts.push(group);
        for text in &texts {
            assert!(text.is_ascii() && text.ends_with(EXIT_CODES_LINE), "{text}");
            for line in text.lines() {
                assert!(line.len() <= 105 && line.trim_end() == line, "{line}");
            }
        }
    }

    const EXIT_CODES_LINE: &str = "3 = SKIP\n";
}
