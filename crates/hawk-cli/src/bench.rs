//! `hawk bench synthetic`: build a generated tree and time the model operations.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use hawk_model::{Filter, hints, synth};

use crate::report::{Report, Verdict};

/// Files asked of `largest_files`.
const LARGEST: usize = 100;

/// Runs `hawk bench synthetic` and returns the exit code.
pub fn run(files: u32, seed: u64) -> ExitCode {
    let mut report = Report::new("bench-synthetic");
    report.add("files", files);
    report.add("seed", seed);

    let (tree, elapsed) = timed(|| synth::generate(seed, files));
    let nodes = tree.len();
    let memory = tree.memory_bytes();
    report.add("nodes", nodes);
    report.add("build_ms", millis(elapsed));
    report.add_bytes("memory", u64::try_from(memory).unwrap_or(u64::MAX));
    if nodes > 0 {
        report.add(
            "bytes_per_node",
            format_args!("{:.1}", memory as f64 / nodes as f64),
        );
    }

    let (invariants, elapsed) = timed(|| tree.check_invariants());
    report.add("check_invariants_ms", millis(elapsed));
    let (extensions, elapsed) = timed(|| tree.extension_stats());
    report.add("extension_stats_ms", millis(elapsed));
    report.add("extensions", extensions.len());
    let (largest, elapsed) = timed(|| tree.largest_files(LARGEST, &Filter::default()));
    report.add("largest_files_ms", millis(elapsed));
    report.add("largest_files_found", largest.len());
    let (groups, elapsed) = timed(|| hints::find_hints(&tree));
    report.add("find_hints_ms", millis(elapsed));
    report.add("hint_groups", groups.len());

    let verdict = match invariants {
        Ok(()) => Verdict::Pass,
        Err(reason) => Verdict::Fail(reason),
    };
    crate::finish(&report, &verdict, None)
}

fn timed<T>(work: impl FnOnce() -> T) -> (T, Duration) {
    let started = Instant::now();
    let value = work();
    (value, started.elapsed())
}

fn millis(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64() * 1000.0)
}
