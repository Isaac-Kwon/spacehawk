#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

//! The spacehawk application. M0 has only an empty shell; the real interface starts in M2.

use windows_reactor::*;

// Not used until the views are connected to it.
#[allow(dead_code)]
mod app;

struct Shell;

impl Component for Shell {
    type Input = ();
    type Message = ();

    fn create(_input: &(), _context: &ComponentContext<Self>) -> Self {
        Self
    }

    fn view(&self, _input: &(), context: &mut ViewContext<Self>) -> View {
        let content = StackPanel::new()
            .margin(Thickness::uniform(16.0))
            .spacing(8.0)
            .children((
                "spacehawk",
                concat!("Version ", env!("CARGO_PKG_VERSION")),
                "Milestone M0 contains only the skeleton.",
            ));
        context.window_frame("spacehawk", content)
    }
}

fn main() {
    // There is no console to print to; the exit code is the only channel for a failure.
    if App::run_component::<Shell>(()).is_err() {
        std::process::exit(1);
    }
}
