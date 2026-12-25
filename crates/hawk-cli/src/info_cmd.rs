//! `hawk info`: scan a folder and describe it. Only the scan reads the disk.

use std::path::{MAIN_SEPARATOR, Path};
use std::process::ExitCode;

use hawk_model::Tree;
use hawk_model::details::{Attribute, decode_attributes, folder_facts};
use hawk_model::format::filetime_utc;

use crate::args::Method;
use crate::json_out;
use crate::old_cmd::describe_scan;
use crate::report::{Report, Verdict, human_bytes};
use crate::scan_cmd::{self, printable};

/// Files and extensions listed.
const LISTED: usize = 10;

/// Runs `hawk info` and returns the exit code.
pub fn run(path: &Path, json: bool) -> ExitCode {
    if json {
        return json_out::finish("info", Err("--json is not written yet".to_string()));
    }
    let mut report = Report::new("info");
    let verdict = match scan_cmd::scan(path, Method::Best, None) {
        Ok(result) => {
            describe_scan(&result, &mut report);
            describe(&result.tree, &mut report);
            Verdict::Pass
        }
        Err(reason) => {
            report.add("target", path.display());
            Verdict::Fail(reason)
        }
    };
    crate::finish(&report, &verdict, None)
}

/// Describes the root of `tree` and what is in it.
fn describe(tree: &Tree, report: &mut Report) {
    let root = tree.root();
    report.add_bytes("allocated", tree.total_allocated(root));
    report.add_bytes("logical", tree.total_logical(root));
    report.add("files", tree.file_count(root));
    report.add("folders", tree.dir_count(root));
    report.add("created", filetime_utc(tree.created(root)));
    report.add("modified", filetime_utc(tree.modified(root)));
    report.add("attributes", attributes_text(tree.attributes(root)));

    let facts = folder_facts(tree, root, LISTED);
    let path = |id| printable(&tree.path_lossy(id, MAIN_SEPARATOR));
    if let Some(newest) = facts.newest {
        report.add("newest_modified", filetime_utc(tree.modified(newest)));
        report.add("newest_file", path(newest));
    }
    report.add("largest_files", facts.largest.len());
    for &id in &facts.largest {
        report.raw(&format!(
            "{:>12}  {}",
            human_bytes(tree.own_allocated(id)),
            path(id)
        ));
    }
    report.add("largest_extensions", facts.extensions.len());
    for stat in &facts.extensions {
        let name = if stat.extension.is_empty() {
            "(none)".to_string()
        } else {
            printable(&format!(".{}", stat.extension))
        };
        report.raw(&format!(
            "{:>12}  {:>9} files  {name}",
            human_bytes(stat.allocated),
            stat.files
        ));
    }
}

fn attributes_text(bits: u32) -> String {
    if bits == 0 {
        return "unknown".to_string();
    }
    let words: Vec<&str> = decode_attributes(bits).into_iter().map(word).collect();
    if words.is_empty() {
        "none".to_string()
    } else {
        words.join(", ")
    }
}

fn word(attribute: Attribute) -> &'static str {
    match attribute {
        Attribute::ReadOnly => "read-only",
        Attribute::Hidden => "hidden",
        Attribute::System => "system",
        Attribute::Archive => "archive",
        Attribute::Temporary => "temporary",
        Attribute::Sparse => "sparse",
        Attribute::Compressed => "compressed",
        Attribute::Encrypted => "encrypted",
        Attribute::OnlineOnly => "online-only",
        Attribute::Pinned => "always on this device",
        Attribute::Unpinned => "may become online-only",
        Attribute::ReparsePoint => "reparse point",
        Attribute::NotIndexed => "not indexed",
    }
}

#[cfg(test)]
mod tests {
    use hawk_model::{NewNode, NodeFlags, NodeKind, names};

    use super::*;

    #[test]
    fn describes_the_scanned_folder() {
        let mut tree = Tree::new(&names::wide("root"));
        let root = tree.root();
        // 2026-12-25 10:04 UTC.
        let ticks = 13_442_666_640 * 10_000_000;
        tree.set_info(root, ticks, 0, 0x12);
        for (name, size, modified) in [("a\u{1B}.log", 2048, ticks), ("b", 1024, 1)] {
            let node = NewNode {
                name: &names::wide(name),
                kind: NodeKind::File,
                flags: NodeFlags::default(),
                logical: 5,
                allocated: size,
                modified,
                created: 0,
                attributes: 0x20,
            };
            tree.add_child(root, &node).expect("add");
        }
        let mut report = Report::new("info");
        describe(&tree, &mut report);
        let sep = MAIN_SEPARATOR;
        assert_eq!(
            report.render(&Verdict::Pass),
            format!(
                "check: info\nallocated_bytes: 3072\nallocated_human: 3.0 KiB\n\
                 logical_bytes: 10\nlogical_human: 10 B\nfiles: 2\nfolders: 0\ncreated: -\n\
                 modified: 2026-12-25 10:04 UTC\nattributes: hidden\n\
                 newest_modified: 2026-12-25 10:04 UTC\nnewest_file: root{sep}a?.log\n\
                 largest_files: 2\n     2.0 KiB  root{sep}a?.log\n     1.0 KiB  root{sep}b\n\
                 largest_extensions: 2\n     2.0 KiB          1 files  .log\n     \
                 1.0 KiB          1 files  (none)\nRESULT: PASS\n"
            )
        );
    }

    #[test]
    fn says_when_attributes_are_unknown_or_none() {
        assert_eq!(attributes_text(0), "unknown");
        assert_eq!(attributes_text(0x80), "none");
        assert_eq!(attributes_text(0x4021), "read-only, archive, encrypted");
    }
}
