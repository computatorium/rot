//! A container that reports the pointer to the application: presses and
//! releases of any button, clicks, scrolling and the pointer entering or
//! leaving its content.
//!
//! Pointer input reaches the widget under the pointer first and bubbles up
//! through its ancestors until one uses it (`Ui::pointer_button`,
//! `Ui::scroll`). A pointer area uses what reaches it, so it sees the
//! presses its content ignores (labels, icons, right and middle buttons)
//! and all scrolling. With [`PointerArea::claim_left`] it takes left
//! presses before its content does, which makes the whole area one target.
//! Entering and leaving describe the area's subtree: moving between two
//! widgets inside it is neither.

use crate::widget::{BUTTON_LEFT, Cx, Event, Input, PaintCx, Widget};

/// One thing the pointer did to a [`PointerArea`]; positions are logical
/// window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerEvent {
    Press {
        button: u32,
        x: f32,
        y: f32,
    },
    /// The button went up, over the area or not.
    Release {
        button: u32,
        x: f32,
        y: f32,
    },
    /// A press and its release both inside the area.
    Click {
        button: u32,
        x: f32,
        y: f32,
    },
    /// Scroll in logical px, and wheel detents × 120 (0 for touchpads).
    Scroll {
        dx: f32,
        dy: f32,
        steps120_x: i32,
        steps120_y: i32,
    },
    Enter,
    Leave,
}

/// See the module notes. Its events are
/// [`Event::Pointer`]`(id, tag, event)`.
pub struct PointerArea {
    tag: u64,
    claim_left: bool,
}

impl PointerArea {
    /// An area whose events carry `tag` (what the app needs to tell areas
    /// apart without keeping ids: a tray item's index, a notification id).
    pub fn new(tag: u64) -> PointerArea {
        PointerArea {
            tag,
            claim_left: false,
        }
    }

    /// Take left presses before the content (the area is one button).
    pub fn claim_left(mut self, claim: bool) -> PointerArea {
        self.claim_left = claim;
        self
    }

    pub fn tag(&self) -> u64 {
        self.tag
    }

    /// Change the tag; true if it changed.
    pub fn set_tag(&mut self, tag: u64) -> bool {
        let changed = self.tag != tag;
        self.tag = tag;
        changed
    }
}

impl Widget for PointerArea {
    fn paint(&mut self, _cx: &mut PaintCx<'_, '_>) {}

    fn claims_press(&self, button: u32) -> bool {
        self.claim_left && button == BUTTON_LEFT
    }

    fn press_feedback(&self) -> bool {
        false
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let (e, used) = match *ev {
            Input::Press { button, x, y, .. } => (PointerEvent::Press { button, x, y }, true),
            Input::Release {
                button,
                x,
                y,
                inside,
            } => {
                if inside {
                    cx.emit(Event::Pointer(
                        cx.id,
                        self.tag,
                        PointerEvent::Click { button, x, y },
                    ));
                }
                (PointerEvent::Release { button, x, y }, true)
            }
            Input::Scroll {
                dx,
                dy,
                steps120_x,
                steps120_y,
            } => (
                PointerEvent::Scroll {
                    dx,
                    dy,
                    steps120_x,
                    steps120_y,
                },
                true,
            ),
            Input::PointerEnter => (PointerEvent::Enter, false),
            Input::PointerLeave => (PointerEvent::Leave, false),
            _ => return false,
        };
        cx.emit(Event::Pointer(cx.id, self.tag, e));
        used
    }
}
