//! `hawk bench treemap`: time the treemap of a generated tree.
//!
//! Layout, picture and highlight are computed in the background and cached; what runs for
//! every mouse move or selection is a hit test and looking up the place of a node. Only
//! that has to fit into a frame (KICKOFF section 9: 60 fps).

use std::hint::black_box;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use hawk_model::{NodeId, synth};
use hawk_treemap::{MapOptions, Treemap};

use crate::args::TreemapArgs;
use crate::report::{Report, Verdict};

/// Simulated mouse positions.
const INTERACTIONS: usize = 100_000;
/// One frame at 60 fps.
const FRAME: Duration = Duration::from_nanos(16_666_667);
/// The extension that is highlighted; the generated trees contain it.
const EXTENSION: &str = "mp4";

/// Runs `hawk bench treemap` and returns the exit code.
pub fn run(arguments: &TreemapArgs) -> ExitCode {
    let mut report = Report::new("bench-treemap");
    let verdict = match measure(arguments, &mut report) {
        Ok(()) => Verdict::Pass,
        Err(reason) => Verdict::Fail(reason),
    };
    crate::finish(&report, &verdict, None)
}

fn measure(arguments: &TreemapArgs, report: &mut Report) -> Result<(), String> {
    let &TreemapArgs {
        files,
        seed,
        width,
        height,
    } = arguments;
    report.add("files", files);
    report.add("seed", seed);
    report.add("width", width);
    report.add("height", height);

    let tree = synth::generate(seed, files);
    report.add("nodes", tree.len());
    let total = tree.total_allocated(tree.root());
    let options = MapOptions {
        zoom: tree.root(),
        width,
        height,
        free: total / 10,
        unexplained: total / 100,
        dark: true,
        color: Default::default(),
        blocks: None,
    };

    let started = Instant::now();
    let map = Treemap::build(&tree, options, &|| false).ok_or("the layout was cancelled")?;
    let layout = started.elapsed();
    report.add("layout_ms", millis(layout));
    report.add("cells", map.items().len());

    let started = Instant::now();
    let picture = map
        .render(&tree, &|| false)
        .ok_or("the bitmap would be too large")?;
    let render = started.elapsed();
    report.add("render_ms", millis(render));
    report.add("layout_and_render_ms", millis(layout + render));
    report.add_bytes("bitmap", u64::try_from(picture.len()).unwrap_or(u64::MAX));

    let started = Instant::now();
    let overlay = map
        .highlight(&tree, EXTENSION, &|| false)
        .ok_or("the highlight would be too large")?;
    report.add("highlight_ms", millis(started.elapsed()));
    black_box(&overlay);
    report.add(
        "note_background",
        "layout, render and highlight run on a worker thread and are cached",
    );

    let mut rng = synth::Rng::new(seed);
    let nodes = u32::try_from(tree.len()).unwrap_or(u32::MAX);
    let mut hits = 0usize;
    let mut times = Vec::with_capacity(INTERACTIONS);
    for _ in 0..INTERACTIONS {
        let x = rng.below(u64::from(width)) as f32 + 0.5;
        let y = rng.below(u64::from(height)) as f32 + 0.5;
        // Any node can be selected in the lists, also one without a cell.
        let selected = NodeId(rng.below(u64::from(nodes)) as u32);
        let started = Instant::now();
        let hit = map.hit(black_box(x), black_box(y));
        let place = map.locate(&tree, black_box(selected));
        times.push(started.elapsed());
        hits += usize::from(black_box(hit).is_some());
        black_box(place);
    }
    times.sort_unstable();
    let total: Duration = times.iter().sum();
    let at = |percent: usize| {
        let index = times.len().saturating_sub(1) * percent / 100;
        times.get(index).copied().unwrap_or_default()
    };
    report.add("interactions", times.len());
    report.add("hits", hits);
    report.add("interaction_us_avg", micros(total / INTERACTIONS as u32));
    report.add("interaction_us_p99", micros(at(99)));
    report.add("interaction_us_max", micros(at(100)));
    report.add("frame_budget_us", micros(FRAME));
    report.add(
        "note_interaction",
        "hit test plus place of the selected node; the 99th percentile is compared with the \
         budget because the maximum includes interruptions by other programs. Drawing the \
         cached bitmaps on the GPU is not measured here",
    );

    if hits == 0 {
        return Err("no position hit a cell".to_string());
    }
    if at(99) > FRAME {
        return Err(format!(
            "an interaction takes {} us, more than one frame at 60 fps",
            micros(at(99))
        ));
    }
    Ok(())
}

fn millis(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64() * 1e3)
}

fn micros(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64() * 1e6)
}
