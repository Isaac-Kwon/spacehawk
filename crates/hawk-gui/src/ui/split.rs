//! The draggable borders between the panels.
//!
//! `windows-reactor` has no splitter control. This one is a border that captures the pointer
//! and also takes the arrow keys. The panels have proportional sizes, so only a drag needs
//! the size of the window.

use windows_reactor::*;

use super::root::{Message, Root};
use crate::app::i18n::{Lang, Text, t};
use crate::app::settings::Panels;

const THICKNESS: f64 = 8.0;
/// Change by one press of an arrow key, in thousandths.
const STEP: i32 = 20;

/// Which border.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    /// Between the folder tree and the tabs.
    TreeAndTabs,
    /// Between those and the treemap.
    AboveMap,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DragStep {
    /// Pressed at this position in the window, along the direction of movement.
    Start(f64),
    Move(f64),
    End,
    /// An arrow key, in thousandths.
    Nudge(i32),
}

struct Drag {
    edge: Edge,
    origin: f64,
    share: u16,
}

/// The sizes of the panels while the user changes them. The state, and with it the settings
/// file, gets them only at the end of a drag.
pub(crate) struct Split {
    pub(crate) panels: Panels,
    pub(crate) window: WindowSize,
    drag: Option<Drag>,
}

impl Split {
    pub(crate) fn new(panels: Panels, window: WindowSize) -> Self {
        Self {
            panels,
            window,
            drag: None,
        }
    }

    fn share(&mut self, edge: Edge) -> &mut u16 {
        match edge {
            Edge::TreeAndTabs => &mut self.panels.tree_width,
            Edge::AboveMap => &mut self.panels.top_height,
        }
    }

    fn set(&mut self, edge: Edge, thousandths: f64) {
        // The conversion saturates; `clamped` sets the real limits.
        *self.share(edge) = thousandths.round() as u16;
        self.panels = self.panels.clamped();
    }

    /// Returns the sizes when they are final.
    pub(crate) fn step(&mut self, edge: Edge, step: DragStep) -> Option<Panels> {
        match step {
            DragStep::Start(origin) => {
                let share = *self.share(edge);
                self.drag = Some(Drag {
                    edge,
                    origin,
                    share,
                });
                None
            }
            DragStep::Move(position) => {
                let drag = self.drag.as_ref().filter(|drag| drag.edge == edge)?;
                let whole = match edge {
                    Edge::TreeAndTabs => self.window.width,
                    Edge::AboveMap => self.window.height,
                };
                let moved = (position - drag.origin) / whole.max(1.0) * 1000.0;
                let share = f64::from(drag.share) + moved;
                self.set(edge, share);
                None
            }
            // The release and the loss of the capture both arrive.
            DragStep::End => self.drag.take().map(|_| self.panels),
            DragStep::Nudge(by) => {
                let share = f64::from(*self.share(edge)) + f64::from(by);
                self.set(edge, share);
                Some(self.panels)
            }
        }
    }
}

pub(crate) fn splitter(lang: Lang, edge: Edge, context: &ViewContext<Root>) -> Border {
    let across = edge == Edge::TreeAndTabs;
    let position = move |info: &PointerEventInfo| {
        if across { info.window_x } else { info.window_y }
    };
    let sender = context.sender();
    let pressed = RoutedCallback::new(move |info: PointerEventInfo| {
        info.is_left_button_pressed
            && sender.send(Message::Split(edge, DragStep::Start(position(&info))))
    });
    let sender = context.sender();
    let moved = RoutedCallback::new(move |info: PointerEventInfo| {
        info.is_captured
            && info.is_left_button_pressed
            && sender.send(Message::Split(edge, DragStep::Move(position(&info))))
    });
    let sender = context.sender();
    let keys = RoutedCallback::new(move |info: KeyEventInfo| {
        let by = match (info.key, across) {
            (VirtualKey::LEFT, true) | (VirtualKey::UP, false) => -STEP,
            (VirtualKey::RIGHT, true) | (VirtualKey::DOWN, false) => STEP,
            _ => return false,
        };
        sender.send(Message::Split(edge, DragStep::Nudge(by)))
    });
    let grip = Border::new()
        .background(Color::argb(128, 128, 128, 128))
        .corner_radius(1.0);
    let (grip, border) = if across {
        let border = Border::new()
            .width(THICKNESS)
            .pointer_cursor(InputSystemCursorShape::SizeWestEast);
        (grip.width(2.0).height(40.0), border)
    } else {
        let border = Border::new()
            .height(THICKNESS)
            .pointer_cursor(InputSystemCursorShape::SizeNorthSouth);
        (grip.width(40.0).height(2.0), border)
    };
    border
        // Without a background it would get no pointer events.
        .background(Color::transparent())
        .is_tab_stop(true)
        .automation_name(t(lang, Text::AccessibleSplitter))
        .capture_pointer_on_press(true)
        .on_pointer_pressed(pressed)
        .on_pointer_moved(moved)
        .on_pointer_released(
            context.callback(move |_: PointerEventInfo| Message::Split(edge, DragStep::End)),
        )
        .on_pointer_capture_lost(context.callback(move |()| Message::Split(edge, DragStep::End)))
        .on_preview_key_down(keys)
        .content(
            grip.horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split() -> Split {
        let panels = Panels {
            tree_width: 500,
            top_height: 500,
        };
        let window = WindowSize {
            width: 1000.0,
            height: 500.0,
        };
        Split::new(panels, window)
    }

    #[test]
    fn a_drag_ends_once_with_the_new_sizes() {
        let mut split = split();
        assert_eq!(split.step(Edge::AboveMap, DragStep::Move(9.0)), None);
        assert_eq!(split.step(Edge::AboveMap, DragStep::Start(250.0)), None);
        assert_eq!(split.step(Edge::TreeAndTabs, DragStep::Move(9.0)), None);
        assert_eq!(split.step(Edge::AboveMap, DragStep::Move(300.0)), None);
        assert_eq!(split.panels.top_height, 600);
        assert_eq!(split.panels.tree_width, 500);
        let panels = split.step(Edge::AboveMap, DragStep::End);
        assert_eq!(panels.map(|panels| panels.top_height), Some(600));
        assert_eq!(split.step(Edge::AboveMap, DragStep::End), None);
    }

    #[test]
    fn sizes_stay_in_range() {
        let mut split = split();
        split.step(Edge::TreeAndTabs, DragStep::Start(500.0));
        split.step(Edge::TreeAndTabs, DragStep::Move(-9000.0));
        assert_eq!(split.panels, split.panels.clamped());
        split.window.width = 0.0;
        split.step(Edge::TreeAndTabs, DragStep::Move(9000.0));
        assert_eq!(split.panels, split.panels.clamped());
    }
}
