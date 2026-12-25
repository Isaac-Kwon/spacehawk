//! `hawk hints`: scan a folder and explain what is often worth cleaning up. Deletes nothing.

use std::path::{MAIN_SEPARATOR, Path};
use std::process::ExitCode;

use hawk_model::Tree;
use hawk_model::hints::find_hints;

use crate::args::Method;
use crate::json_out;
use crate::report::{Report, Verdict, human_bytes};
use crate::scan_cmd::{self, printable};

/// Entries listed for each group.
const LISTED: usize = 20;

/// Runs `hawk hints` and returns the exit code.
pub fn run(path: &Path, json: bool) -> ExitCode {
    if json {
        return json_out::finish("hints", Err("--json is not written yet".to_string()));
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
}
