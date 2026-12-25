//! `hawk info`: scan a folder and describe it. Only the scan reads the disk.

use std::path::{MAIN_SEPARATOR, Path};
use std::process::ExitCode;

use hawk_model::Tree;
use hawk_model::details::{Attribute, decode_attributes, folder_facts};
use hawk_model::format::filetime_utc;
use hawk_model::json::Json;

use crate::args::Method;
use crate::json_out::{self, Fields};
use crate::old_cmd::describe_scan;
use crate::report::{Report, Verdict, human_bytes};
use crate::scan_cmd::{self, printable};
use crate::types_cmd::extension_json;

/// Files and extensions listed.
const LISTED: usize = 10;

/// Runs `hawk info` and returns the exit code.
pub fn run(path: &Path, json: bool) -> ExitCode {
    if json {
        return json_out::run_scan("info", path, Method::Best, None, |result| {
            Ok(json_fields(&result.tree))
        });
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

fn json_fields(tree: &Tree) -> Fields {
    let root = tree.root();
    let facts = folder_facts(tree, root, LISTED);
    let attributes = attribute_words(tree.attributes(root))
        .map(|words| Json::array(words.into_iter().map(Json::from)));
    let newest = facts
        .newest
        .map(|id| Json::Object(json_out::entry(tree, id)));
    let extensions = facts.extensions.iter().map(extension_json);
    let mut all = json_out::entry(tree, root);
    all.extend(json_out::fields([
        ("attributes", attributes.into()),
        ("newest_file", newest.into()),
        ("largest_files", json_out::entries(tree, &facts.largest)),
        ("largest_extensions", Json::array(extensions)),
    ]));
    all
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
    match attribute_words(bits) {
        None => "unknown".to_string(),
        Some(words) if words.is_empty() => "none".to_string(),
        Some(words) => words.join(", "),
    }
}

/// `None` if the attributes are unknown.
fn attribute_words(bits: u32) -> Option<Vec<&'static str>> {
    (bits != 0).then(|| decode_attributes(bits).into_iter().map(word).collect())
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

    // 2026-12-25 10:04 UTC.
    const TICKS: u64 = 13_442_666_640 * 10_000_000;

    fn sample() -> Tree {
        let mut tree = Tree::new(&names::wide("root"));
        let root = tree.root();
        tree.set_info(root, TICKS, 0, 0x12);
        for (name, size, modified) in [("a\u{1B}.log", 2048, TICKS), ("b", 1024, 1)] {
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
        tree
    }

    #[test]
    fn describes_the_scanned_folder() {
        let mut report = Report::new("info");
        describe(&sample(), &mut report);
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

    #[test]
    fn json_has_the_entry_of_the_root_and_what_is_in_it() {
        let tree = sample();
        let fields = json_fields(&tree);
        let entry = json_out::entry(&tree, tree.root());
        assert_eq!(fields.get(..entry.len()), Some(entry.as_slice()));
        let json = Json::Object(fields);
        let files = tree.children(tree.root());
        assert_eq!(json.get("attributes"), Some(&vec!["hidden".into()].into()));
        assert_eq!(
            json.get("newest_file"),
            Some(&Json::Object(json_out::entry(&tree, files[0])))
        );
        assert_eq!(
            json.get("largest_files"),
            Some(&json_out::entries(&tree, &files))
        );
        let extensions = folder_facts(&tree, tree.root(), LISTED).extensions;
        assert_eq!(
            json.get("largest_extensions"),
            Some(&Json::array(extensions.iter().map(extension_json)))
        );

        let json = Json::Object(json_fields(&Tree::new(&names::wide("root"))));
        assert_eq!(json.get("attributes"), Some(&Json::Null));
        assert_eq!(json.get("newest_file"), Some(&Json::Null));
        assert_eq!(json.get("largest_files"), Some(&Json::array([])));
    }
}
