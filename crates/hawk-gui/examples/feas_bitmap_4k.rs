#![forbid(unsafe_code)]

//! M0 feasibility check 2: a 3840x2160 bitmap that we render ourselves, shown through
//! `windows-canvas`, with pointer coordinates mapped back to bitmap pixels.
//!
//! `feas_bitmap_4k [--report PATH] [--auto-exit-ms N] [--require-pointer]`

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows_canvas::{
    Bitmap, Canvas, ColorF, DrawContext, GpuDevice, Invalidator, Rect, Result, Vector2,
};
use windows_reactor::{
    App, Border, Component, ComponentContext, ComponentTimer, PointerEventInfo, View, ViewContext,
    WindowVisuals,
};
use windows_text::TextFormat;

const BITMAP_WIDTH: u32 = 3840;
const BITMAP_HEIGHT: u32 = 2160;
const ROW_BYTES: usize = BITMAP_WIDTH as usize * 4;
const BUFFER_BYTES: usize = ROW_BYTES * BITMAP_HEIGHT as usize;
const CELL_WIDTH: u32 = 160;
const CELL_HEIGHT: u32 = 135;
const COLUMNS: u32 = BITMAP_WIDTH / CELL_WIDTH;
/// Frames that auto mode wants to time before it closes the window.
const AUTO_DRAWS: u32 = 20;
const TICK: Duration = Duration::from_millis(50);

const USAGE: &str = "usage: feas_bitmap_4k [--report PATH] [--auto-exit-ms N] [--require-pointer]";

#[derive(Clone, Default)]
struct Args {
    report: Option<PathBuf>,
    auto_exit: Option<Duration>,
    require_pointer: bool,
}

fn parse_args(mut args: impl Iterator<Item = OsString>) -> std::result::Result<Args, &'static str> {
    let mut parsed = Args::default();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--report") => {
                let path = args.next().ok_or("--report needs a path")?;
                parsed.report = Some(PathBuf::from(path));
            }
            Some("--auto-exit-ms") => {
                let millis = args
                    .next()
                    .and_then(|value| value.to_str()?.parse::<u64>().ok())
                    .ok_or("--auto-exit-ms needs a number of milliseconds")?;
                parsed.auto_exit = Some(Duration::from_millis(millis));
            }
            Some("--require-pointer") => parsed.require_pointer = true,
            _ => return Err("unknown argument"),
        }
    }
    Ok(parsed)
}

/// Everything the report needs. Shared with the watchdog thread, hence behind a mutex.
#[derive(Default)]
struct Stats {
    fill: Duration,
    first_create: Option<Duration>,
    bitmaps_created: u32,
    devices_created: u32,
    renderer: &'static str,
    draws: u32,
    presented: u32,
    draw_total: Duration,
    draw_max: Duration,
    /// Canvas width and height in DIPs, and physical pixels per DIP.
    canvas: Option<(f32, f32, f32)>,
    pointer_events: u64,
    /// Positions are in DIPs relative to the element that received the event.
    pointer_first: Option<(f64, f64)>,
    pointer_last: Option<(f64, f64)>,
    pointer_pixel: Option<(u32, u32)>,
    error: Option<String>,
    watchdog_fired: bool,
}

impl Stats {
    /// Keeps the first error: later ones are usually consequences of it.
    fn fail(&mut self, message: String) {
        self.error.get_or_insert(message);
    }

    fn record_pointer(&mut self, x: f64, y: f64) {
        self.pointer_events = self.pointer_events.saturating_add(1);
        self.pointer_first.get_or_insert((x, y));
        self.pointer_last = Some((x, y));
        self.map_pointer();
    }

    /// Maps the last pointer position with the current canvas size. Also called for every frame,
    /// because a resize moves the bitmap under a pointer that does not move.
    fn map_pointer(&mut self) {
        // Without a drawn frame there is no element size to map against.
        if let Some((x, y)) = self.pointer_last
            && let Some((width, height, _)) = self.canvas
            && width > 0.0
            && height > 0.0
        {
            self.pointer_pixel = Some((
                to_pixel(x, width, BITMAP_WIDTH),
                to_pixel(y, height, BITMAP_HEIGHT),
            ));
        }
    }

    fn verdict(&self, require_pointer: bool) -> std::result::Result<(), String> {
        if let Some(error) = &self.error {
            Err(error.clone())
        } else if self.bitmaps_created == 0 {
            Err("the bitmap was never created (no frame was drawn)".to_string())
        } else if self.presented == 0 {
            Err("no frame was presented".to_string())
        } else if require_pointer && self.pointer_events == 0 {
            Err("no pointer events received".to_string())
        } else {
            Ok(())
        }
    }
}

/// Maps a DIP coordinate inside an element of size `extent` to a pixel of the stretched bitmap.
fn to_pixel(position: f64, extent: f32, pixels: u32) -> u32 {
    let scaled = position / f64::from(extent) * f64::from(pixels);
    scaled.clamp(0.0, f64::from(pixels - 1)) as u32
}

fn lock(stats: &Mutex<Stats>) -> MutexGuard<'_, Stats> {
    stats.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A distinct opaque colour per grid cell, in BGRA order.
fn cell_color(column: u32, row: u32) -> [u8; 4] {
    // The multipliers are coprime to the grid dimensions, so (red, green) never repeats and
    // neighbouring cells differ clearly.
    let red = 40 + ((column * 7) % 24) * 9;
    let green = 40 + ((row * 5) % 16) * 13;
    let blue = if (column + row).is_multiple_of(2) {
        200
    } else {
        80
    };
    [blue, green as u8, red as u8, 255]
}

/// The treemap stand-in: premultiplied BGRA, tightly packed, as `create_bitmap` expects.
fn render_pattern() -> Vec<u8> {
    const BORDER: [u8; 4] = [16, 16, 16, 255];
    let mut pixels = vec![0_u8; BUFFER_BYTES];
    let (rows, _) = pixels.as_chunks_mut::<ROW_BYTES>();
    for (y, row) in (0..BITMAP_HEIGHT).zip(rows) {
        let (row_pixels, _) = row.as_chunks_mut::<4>();
        for (x, pixel) in (0..BITMAP_WIDTH).zip(row_pixels) {
            *pixel = if x.is_multiple_of(CELL_WIDTH) || y.is_multiple_of(CELL_HEIGHT) {
                BORDER
            } else {
                cell_color(x / CELL_WIDTH, y / CELL_HEIGHT)
            };
        }
    }
    pixels
}

/// The cached bitmap together with the device generation that owns it.
type BitmapCache = RefCell<Option<(u32, Bitmap)>>;

fn paint(
    context: &DrawContext<'_>,
    pixels: &[u8],
    cache: &BitmapCache,
    generation: u32,
    stats: &Mutex<Stats>,
) -> Result<()> {
    let (pointer, pixel) = {
        let mut stats = lock(stats);
        stats.canvas = Some((context.width, context.height, context.scale()));
        stats.map_pointer();
        (stats.pointer_last, stats.pointer_pixel)
    };

    context.clear(ColorF::BLACK);

    let mut cache = cache.borrow_mut();
    // A bitmap belongs to its device. `device_changed` is also true after a plain resize, so
    // the generation counted by the device factory decides whether to upload again.
    if cache.as_ref().is_none_or(|(owner, _)| *owner != generation) {
        let started = Instant::now();
        let bitmap = context.create_bitmap(pixels, BITMAP_WIDTH, BITMAP_HEIGHT)?;
        let elapsed = started.elapsed();
        let mut stats = lock(stats);
        stats.first_create.get_or_insert(elapsed);
        stats.bitmaps_created = stats.bitmaps_created.saturating_add(1);
        *cache = Some((generation, bitmap));
    }
    if let Some((_, bitmap)) = cache.as_ref() {
        let whole = Rect::new(0.0, 0.0, context.width, context.height);
        context.draw_bitmap(bitmap, &whole, 1.0);
    }

    let (Some((x, y)), Some((pixel_x, pixel_y))) = (pointer, pixel) else {
        return Ok(());
    };
    let column = pixel_x / CELL_WIDTH;
    let row = pixel_y / CELL_HEIGHT;
    let scale_x = context.width / BITMAP_WIDTH as f32;
    let scale_y = context.height / BITMAP_HEIGHT as f32;
    let cell = Rect::from_xywh(
        (column * CELL_WIDTH) as f32 * scale_x,
        (row * CELL_HEIGHT) as f32 * scale_y,
        CELL_WIDTH as f32 * scale_x,
        CELL_HEIGHT as f32 * scale_y,
    );
    let white = context.create_solid_brush(ColorF::WHITE)?;
    let black = context.create_solid_brush(ColorF::BLACK)?;
    context.draw_rect(&cell, &white, 3.0);
    // The crosshair uses the raw pointer position and the rectangle uses the mapped pixel, so a
    // mapping error shows as a crosshair outside the highlighted cell.
    let (x, y) = (x as f32, y as f32);
    context.draw_line(
        Vector2::new(x - 12.0, y),
        Vector2::new(x + 12.0, y),
        &white,
        1.0,
    );
    context.draw_line(
        Vector2::new(x, y - 12.0),
        Vector2::new(x, y + 12.0),
        &white,
        1.0,
    );
    let label = Rect::from_xywh(8.0, 8.0, 320.0, 24.0);
    context.fill_rect(&label, &black);
    context.draw_text(
        &format!("cell {column},{row}  bitmap pixel {pixel_x},{pixel_y}"),
        &TextFormat::new("Segoe UI", 14.0),
        &label,
        &white,
    );
    Ok(())
}

#[derive(Clone)]
struct Setup {
    args: Args,
    started: Instant,
    pixels: Arc<Vec<u8>>,
    stats: Arc<Mutex<Stats>>,
}

impl PartialEq for Setup {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.stats, &other.stats)
    }
}

enum Message {
    Pointer(PointerEventInfo),
    Tick,
}

struct Check {
    setup: Setup,
    cache: Rc<BitmapCache>,
    generation: Rc<Cell<u32>>,
    invalidator: Invalidator,
    /// Dropping the timer cancels it, so it has to live here. `None` outside auto mode.
    timer: Option<ComponentTimer>,
}

impl Check {
    /// True once auto mode has what it needs or has run out of time.
    fn auto_finished(&self, limit: Duration) -> bool {
        // Close somewhat before the limit so that teardown and the report still fit inside it.
        let margin = (limit / 4).min(Duration::from_secs(1));
        if self.setup.started.elapsed() >= limit.saturating_sub(margin) {
            return true;
        }
        let stats = lock(&self.setup.stats);
        stats.error.is_some()
            || (stats.draws >= AUTO_DRAWS && stats.verdict(self.setup.args.require_pointer).is_ok())
    }
}

impl Component for Check {
    type Input = Setup;
    type Message = Message;

    fn create(input: &Setup, context: &ComponentContext<Self>) -> Self {
        let timer = input.args.auto_exit.map(|_| {
            // The harness moves the real cursor, so the window should be in front.
            _ = context.activate_window();
            context.set_timeout(TICK, Message::Tick)
        });
        Self {
            setup: input.clone(),
            cache: Rc::default(),
            generation: Rc::default(),
            invalidator: Invalidator::new(),
            timer,
        }
    }

    fn update(&mut self, message: Message, context: &ComponentContext<Self>) {
        match message {
            Message::Pointer(info) => lock(&self.setup.stats).record_pointer(info.x, info.y),
            Message::Tick => {
                if let Some(limit) = self.setup.args.auto_exit {
                    if self.auto_finished(limit) {
                        _ = context.close_window();
                        return;
                    }
                    self.timer = Some(context.set_timeout(TICK, Message::Tick));
                }
            }
        }
        self.invalidator.invalidate();
    }

    fn view(&self, _input: &Setup, context: &mut ViewContext<Self>) -> View {
        context.window_title("spacehawk feasibility: 4K bitmap");
        context.window_visuals(
            WindowVisuals::new()
                .client_size(1280.0, 720.0)
                .always_on_top(self.timer.is_some()),
        );

        let pixels = Arc::clone(&self.setup.pixels);
        let cache = Rc::clone(&self.cache);
        let generation = Rc::clone(&self.generation);
        let stats = Arc::clone(&self.setup.stats);
        let draw = move |frame: &DrawContext<'_>| {
            let started = Instant::now();
            let result = paint(frame, &pixels, &cache, generation.get(), &stats);
            let elapsed = started.elapsed();
            let mut stats = lock(&stats);
            stats.draws = stats.draws.saturating_add(1);
            stats.draw_total = stats.draw_total.saturating_add(elapsed);
            stats.draw_max = stats.draw_max.max(elapsed);
            if let Err(error) = &result {
                stats.fail(format!("drawing failed: {error}"));
            }
            result
        };

        let generation = Rc::clone(&self.generation);
        let device_stats = Arc::clone(&self.setup.stats);
        let submitted_stats = Arc::clone(&self.setup.stats);
        let error_stats = Arc::clone(&self.setup.stats);
        let canvas = Canvas::invalidated(&self.invalidator, draw)
            .device_factory(move || {
                let (device, renderer) = match GpuDevice::new() {
                    Ok(device) => (device, "hardware"),
                    Err(_) => (GpuDevice::new_warp()?, "warp (software)"),
                };
                generation.set(generation.get().saturating_add(1));
                let mut stats = lock(&device_stats);
                stats.devices_created = generation.get();
                stats.renderer = renderer;
                Ok(device)
            })
            .on_submitted(move || {
                let mut stats = lock(&submitted_stats);
                stats.presented = stats.presented.saturating_add(1);
            })
            // The default handler panics; the error belongs in the report instead.
            .on_error(move |error| lock(&error_stats).fail(format!("canvas error: {error:?}")));

        Border::new()
            .on_pointer_moved(context.callback(Message::Pointer))
            .on_pointer_pressed(context.callback(Message::Pointer))
            .content(canvas)
            .into()
    }
}

fn millis(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64() * 1000.0)
}

fn position(point: Option<(f64, f64)>) -> String {
    point.map_or_else(|| "none".to_string(), |(x, y)| format!("{x:.1},{y:.1}"))
}

fn report_lines(stats: &Stats) -> Vec<String> {
    let average = stats
        .draw_total
        .as_micros()
        .checked_div(u128::from(stats.draws))
        .unwrap_or(0);
    let max = stats.draw_max.as_micros();
    let create = stats
        .first_create
        .map_or_else(|| "none".to_string(), millis);
    let (width, height, scale) = stats.canvas.unwrap_or_default();
    let pixel = stats
        .pointer_pixel
        .map_or_else(|| "none".to_string(), |(x, y)| format!("{x},{y}"));
    let cell = stats.pointer_pixel.map_or_else(
        || "none".to_string(),
        |(x, y)| {
            let column = x / CELL_WIDTH;
            let row = y / CELL_HEIGHT;
            format!("{column},{row} (index {})", row * COLUMNS + column)
        },
    );
    let renderer = if stats.renderer.is_empty() {
        "no device created"
    } else {
        stats.renderer
    };

    let mut lines = vec![
        "check: feas_bitmap_4k".to_string(),
        format!("bitmap_width: {BITMAP_WIDTH}"),
        format!("bitmap_height: {BITMAP_HEIGHT}"),
        format!("buffer_bytes: {BUFFER_BYTES}"),
        format!("ms_fill_buffer: {}", millis(stats.fill)),
        format!("ms_create_bitmap: {create}"),
        format!("draws: {}", stats.draws),
        format!("frames_presented: {}", stats.presented),
        format!("us_draw_avg: {average}"),
        format!("us_draw_max: {max}"),
        format!(
            "device_recreations: {}",
            stats.devices_created.saturating_sub(1)
        ),
        format!("canvas_width: {width:.1}"),
        format!("canvas_height: {height:.1}"),
        format!("canvas_scale: {scale:.2}"),
        format!("pointer_events: {}", stats.pointer_events),
        format!("pointer_first: {}", position(stats.pointer_first)),
        format!("pointer_last: {}", position(stats.pointer_last)),
        format!("pointer_last_bitmap_px: {pixel}"),
        format!("pointer_last_cell: {cell}"),
        format!("note_renderer: {renderer}"),
        format!(
            "note_bitmap_reuse: created {} time(s) for {} draw(s); kept across frames and \
             resizes, uploaded again only for a new device",
            stats.bitmaps_created, stats.draws
        ),
        "note_device_changed: DrawContext::device_changed is also true after a resize, so it \
         does not by itself mean that the device was lost"
            .to_string(),
        "note_pixel_format: create_bitmap takes tightly packed premultiplied BGRA".to_string(),
        "note_max_bitmap_size: windows-canvas has no query for it; only the size above was tried"
            .to_string(),
        "note_scaling: draw_bitmap interpolates linearly, so 1 pixel lines fade when shrunk; \
         render the treemap at canvas size times canvas_scale to get 1:1 pixels"
            .to_string(),
        "note_draw_time: us_draw_* is CPU time inside the draw callback, without GPU work or \
         present; the first frame includes the bitmap upload"
            .to_string(),
        "note_pointer: positions are DIPs relative to the element, bitmap pixel = position / \
         canvas size * bitmap size"
            .to_string(),
    ];
    if stats.watchdog_fired {
        lines.push("note_watchdog: the window did not close in time, process ended".to_string());
    }
    lines
}

fn write_report(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)
}

/// Writes the report and ends the process. The lock is held until exit, so the UI thread and
/// the watchdog cannot both report.
fn finish(setup: &Setup, watchdog_fired: bool) -> ! {
    let mut stats = lock(&setup.stats);
    stats.watchdog_fired = watchdog_fired;
    let mut lines = report_lines(&stats);
    let (result, mut code) = match stats.verdict(setup.args.require_pointer) {
        Ok(()) => ("RESULT: PASS".to_string(), 0),
        // Error texts from Windows can span lines; the report is one fact per line.
        Err(reason) => (
            format!("RESULT: FAIL {}", reason.trim().replace(['\r', '\n'], " ")),
            1,
        ),
    };
    lines.push(result);
    let mut text = lines.join("\n");
    text.push('\n');

    if let Some(path) = &setup.args.report
        && let Err(error) = write_report(path, &text)
    {
        lines.pop();
        lines.push(format!("RESULT: FAIL cannot write the report: {error}"));
        text = lines.join("\n");
        text.push('\n');
        code = 1;
    }
    // A closed stdout must not turn into a panic; the exit code still carries the result.
    _ = std::io::stdout().write_all(text.as_bytes());
    _ = std::io::stdout().flush();
    std::process::exit(code);
}

fn main() {
    let started = Instant::now();
    let args = match parse_args(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}\n{USAGE}");
            std::process::exit(2);
        }
    };

    let fill_started = Instant::now();
    let pixels = Arc::new(render_pattern());
    let stats = Stats {
        fill: fill_started.elapsed(),
        ..Stats::default()
    };
    let setup = Setup {
        args,
        started,
        pixels,
        stats: Arc::new(Mutex::new(stats)),
    };

    // The timer in the window cannot help if the UI thread hangs or never starts (for example
    // behind the "install the Windows App Runtime" dialog), so a thread enforces the limit.
    if let Some(limit) = setup.args.auto_exit {
        let setup = setup.clone();
        std::thread::spawn(move || {
            let margin = (limit / 10).min(Duration::from_millis(250));
            let deadline = limit.saturating_sub(margin);
            std::thread::sleep(deadline.saturating_sub(setup.started.elapsed()));
            finish(&setup, true);
        });
    }

    if let Err(error) = App::run_component::<Check>(setup.clone()) {
        lock(&setup.stats).fail(format!("the application could not run: {error}"));
    }
    finish(&setup, false);
}
