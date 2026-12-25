//! `--json`: the result of a command as one JSON object in one line on stdout.
//!
//! Every object starts with `version`, `command` and `ok`. If `ok` is false, `error` says why.
//! The exit codes are those of the text output. Sizes are bytes, times are UTC in ISO 8601,
//! and what is unknown is `null`. The text is ASCII, see [`Json::to_ascii`].

use std::io::{self, Write};
use std::path::{MAIN_SEPARATOR, Path};
use std::process::ExitCode;

use hawk_model::export::flag_names;
use hawk_model::format::filetime_iso8601;
use hawk_model::json::Json;
use hawk_model::{NodeId, NodeKind, Tree};
use hawk_scan::ScanResult;

use crate::args::Method;
use crate::scan_cmd;

/// Raised when a field changes its meaning or goes away, not when one is added.
const VERSION: u32 = 1;

/// Fields of an object in their order.
pub type Fields = Vec<(String, Json)>;

/// Fields with these names and values.
pub fn fields<const N: usize>(fields: [(&str, Json); N]) -> Fields {
    fields
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect()
}

/// Scans `path` and prints what `describe` makes of the result, after the fields that every
/// scan has.
pub fn run_scan(
    command: &str,
    path: &Path,
    method: Method,
    threads: Option<usize>,
    describe: impl FnOnce(&ScanResult) -> Result<Fields, String>,
) -> ExitCode {
    let result = scan_cmd::scan(path, method, threads).and_then(|result| {
        let mut all = scan_fields(&result);
        all.extend(describe(&result)?);
        Ok(all)
    });
    finish(command, result)
}

/// Prints the object of a command and gives its exit code. A closed output pipe is not an
/// error.
pub fn finish(command: &str, result: Result<Fields, String>) -> ExitCode {
    let code = if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    };
    let mut text = envelope(command, result).to_ascii();
    text.push('\n');
    match io::stdout().write_all(text.as_bytes()) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
            let _ = writeln!(io::stderr(), "hawk: cannot write the result: {error}");
            ExitCode::FAILURE
        }
        _ => code,
    }
}

fn envelope(command: &str, result: Result<Fields, String>) -> Json {
    let mut all = fields([
        ("version", VERSION.into()),
        ("command", command.into()),
        ("ok", result.is_ok().into()),
    ]);
    match result {
        Ok(fields) => all.extend(fields),
        Err(reason) => all.push(("error".to_string(), reason.into())),
    }
    Json::Object(all)
}

/// The target of a scan and what limits its numbers.
fn scan_fields(result: &ScanResult) -> Fields {
    let scanner = if result.ntfs.is_some() { "mft" } else { "walk" };
    fields([
        ("target", result.root_path.to_string_lossy().as_ref().into()),
        ("scanner", scanner.into()),
        ("estimated", result.estimated.into()),
        ("skipped_folders", result.skipped.len().into()),
    ])
}

/// A file or folder. The totals of a folder include everything in it. `files` and `folders`
/// count what is in a folder and are `null` for a file.
pub fn entry(tree: &Tree, id: NodeId) -> Fields {
    let is_folder = tree.kind(id) == NodeKind::Dir;
    let mut entry = fields([("path", tree.path_lossy(id, MAIN_SEPARATOR).into())]);
    // As in an export: the exact path if it cannot be written as text.
    let wide = tree.path_wide(id);
    if String::from_utf16(&wide).is_err() {
        let units = wide.into_iter().map(|unit| u32::from(unit).into());
        entry.push(("path_utf16".to_string(), Json::array(units)));
    }
    entry.extend(fields([
        ("kind", if is_folder { "folder" } else { "file" }.into()),
        ("allocated", tree.total_allocated(id).into()),
        ("logical", tree.total_logical(id).into()),
        ("files", is_folder.then(|| tree.file_count(id)).into()),
        ("folders", is_folder.then(|| tree.dir_count(id)).into()),
        ("modified", time(tree.modified(id))),
        ("created", time(tree.created(id))),
        (
            "flags",
            Json::array(flag_names(tree.flags(id)).map(Json::from)),
        ),
    ]));
    entry
}

/// The [`entry`] of every node.
pub fn entries(tree: &Tree, ids: &[NodeId]) -> Json {
    Json::array(ids.iter().map(|&id| Json::Object(entry(tree, id))))
}

/// A time in FILETIME ticks; `null` if it is unknown.
pub fn time(ticks: u64) -> Json {
    filetime_iso8601(ticks).into()
}

#[cfg(test)]
mod tests {
    use hawk_model::{NewNode, NodeFlags, names};

    use super::*;

    #[test]
    fn success_and_failure_have_the_same_start() {
        assert_eq!(
            envelope("x", Ok(fields([("n", 1_u32.into())]))).to_string(),
            r#"{"version":1,"command":"x","ok":true,"n":1}"#
        );
        assert_eq!(
            envelope("x", Err("no \"disk\"".to_string())).to_string(),
            r#"{"version":1,"command":"x","ok":false,"error":"no \"disk\""}"#
        );
    }

    #[test]
    fn describes_files_and_folders() {
        let mut tree = Tree::new(&names::wide("root"));
        let root = tree.root();
        let (file_name, folder_name) = ([u16::from(b'a'), 0xD800], [u16::from(b'd')]);
        let mut node = NewNode {
            name: &file_name,
            kind: NodeKind::File,
            flags: NodeFlags::LINK,
            logical: 5,
            allocated: 4096,
            modified: 0,
            created: 0,
            attributes: 0,
        };
        let file = tree.add_child(root, &node).expect("add");
        node.name = &folder_name;
        node.kind = NodeKind::Dir;
        node.flags = NodeFlags::default();
        (node.logical, node.allocated) = (0, 0);
        tree.add_child(root, &node).expect("add");

        let text = entries(&tree, &[root, file]).to_string();
        let sep = if MAIN_SEPARATOR == '\\' { "\\\\" } else { "/" };
        assert_eq!(
            text,
            format!(
                "[{{\"path\":\"root\",\"kind\":\"folder\",\"allocated\":4096,\"logical\":5,\
                 \"files\":1,\"folders\":1,\"modified\":null,\"created\":null,\"flags\":[]}},\
                 {{\"path\":\"root{sep}a\u{FFFD}\",\
                 \"path_utf16\":[114,111,111,116,92,97,55296],\"kind\":\"file\",\
                 \"allocated\":4096,\"logical\":5,\"files\":null,\"folders\":null,\
                 \"modified\":null,\"created\":null,\"flags\":[\"link\"]}}]"
            )
        );
    }
}
