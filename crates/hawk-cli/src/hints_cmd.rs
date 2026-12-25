//! `hawk hints`: scan a folder and explain what is often worth cleaning up. Deletes nothing.

use std::path::{MAIN_SEPARATOR, Path};
use std::process::ExitCode;

use hawk_model::Tree;
use hawk_model::hints::{HintKind, find_hints};
use hawk_model::json::Json;

use crate::args::Method;
use crate::json_out::{self, Fields};
use crate::report::{Report, Verdict, human_bytes};
use crate::scan_cmd::{self, printable};

/// Entries listed for each group.
const LISTED: usize = 20;

/// Runs `hawk hints` and returns the exit code.
pub fn run(path: &Path, json: bool) -> ExitCode {
    if json {
        return json_out::run_scan("hints", path, Method::Best, None, |result| {
            Ok(json_fields(&result.tree))
        });
    }
    let mut report = Report::new("hints");
    let verdict = match scan_cmd::scan(path, Method::Best, None) {
        Ok(result) => {
            report.add("target", result.root_path.display());
            if result.estimated {
                report.add("notice", "sizes are estimated");
            }
            report.add("skipped_folders", result.skipped.len());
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
    let groups = find_hints(tree).into_iter().map(|group| {
        Json::object([
            ("kind", kind_name(group.kind).into()),
            ("title", group.kind.to_string().into()),
            ("explanation", group.kind.explanation().into()),
            ("allocated", group.allocated.into()),
            ("entries", json_out::entries(tree, &group.nodes)),
        ])
    });
    json_out::fields([("hints", Json::array(groups))])
}

/// The name of a kind in JSON. It stays when the displayed text changes.
fn kind_name(kind: HintKind) -> &'static str {
    match kind {
        HintKind::VirtualDisk => "virtual_disk",
        HintKind::NodeModules => "node_modules",
        HintKind::RustTarget => "rust_target",
        HintKind::PackageCache => "package_cache",
        HintKind::RecycleBin => "recycle_bin",
        HintKind::InstallerLeftover => "installer_leftover",
        HintKind::OldWindows => "old_windows",
        HintKind::MemoryDump => "memory_dump",
        HintKind::BrowserCache => "browser_cache",
        HintKind::ShaderCache => "shader_cache",
        HintKind::PhoneBackup => "phone_backup",
        HintKind::Hibernation => "hibernation",
    }
}

fn describe(tree: &Tree, report: &mut Report) {
    let groups = find_hints(tree);
    report.add("hints", groups.len());
    for (number, group) in (1usize..).zip(&groups) {
        report.add(&format!("hint_{number}"), group.kind);
        report.add(
            &format!("hint_{number}_explanation"),
            group.kind.explanation(),
        );
        report.add_bytes(&format!("hint_{number}_allocated"), group.allocated);
        report.add(&format!("hint_{number}_items"), group.nodes.len());
        for &id in group.nodes.iter().take(LISTED) {
            report.raw(&format!(
                "{:>12}  {}",
                human_bytes(tree.total_allocated(id)),
                printable(&tree.path_lossy(id, MAIN_SEPARATOR))
            ));
        }
        if group.nodes.len() > LISTED {
            report.raw(&format!("{:>12}  ...", ""));
        }
    }
}

#[cfg(test)]
mod tests {
    use hawk_model::{NewNode, NodeFlags, NodeKind, names};

    use super::*;

    #[test]
    fn lists_groups_with_their_explanation() {
        let mut tree = Tree::new(&names::wide("root"));
        let mut parent = tree.root();
        for (name, kind, size) in [
            ("node_modules", NodeKind::Dir, 0),
            ("a\u{1B}.js", NodeKind::File, 2048),
        ] {
            let node = NewNode {
                name: &names::wide(name),
                kind,
                flags: NodeFlags::default(),
                logical: size,
                allocated: size,
                modified: 0,
                created: 0,
                attributes: 0,
            };
            parent = tree.add_child(parent, &node).expect("add");
        }
        let mut report = Report::new("hints");
        describe(&tree, &mut report);
        let text = report.render(&Verdict::Pass);
        assert!(
            text.contains("hints: 1\nhint_1: node_modules folders\n"),
            "{text}"
        );
        assert!(text.contains("hint_1_allocated_bytes: 2048\n"), "{text}");
        assert!(
            text.contains(&format!("2.0 KiB  root{MAIN_SEPARATOR}node_modules\n")),
            "{text}"
        );
    }

    #[test]
    fn json_has_every_entry_of_a_group() {
        let mut tree = Tree::new(&names::wide("root"));
        for number in 0..=LISTED {
            let mut parent = tree.root();
            for name in [format!("p{number}"), "node_modules".to_string()] {
                let node = NewNode {
                    name: &names::wide(&name),
                    kind: NodeKind::Dir,
                    flags: NodeFlags::default(),
                    logical: 0,
                    allocated: 4096,
                    modified: 0,
                    created: 0,
                    attributes: 0,
                };
                parent = tree.add_child(parent, &node).expect("add");
            }
        }
        let nodes = find_hints(&tree).remove(0).nodes;
        assert_eq!(nodes.len(), LISTED + 1);
        let group = Json::object([
            ("kind", "node_modules".into()),
            ("title", "node_modules folders".into()),
            ("explanation", HintKind::NodeModules.explanation().into()),
            ("allocated", (nodes.len() * 4096).into()),
            ("entries", json_out::entries(&tree, &nodes)),
        ]);
        assert_eq!(
            Json::Object(json_fields(&tree)),
            Json::object([("hints", Json::array([group]))])
        );
        let empty = Json::Object(json_fields(&Tree::new(&names::wide("root"))));
        assert_eq!(empty.to_string(), r#"{"hints":[]}"#);
    }
}
