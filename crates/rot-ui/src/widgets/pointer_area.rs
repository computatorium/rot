use crate::widget::{BUTTON_LEFT, Cx, Event, Input, PaintCx, Widget};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerEvent {
    Press {
        button: u32,
        x: f32,
        y: f32,
        count: u8,
    },

    Release {
        button: u32,
        x: f32,
        y: f32,
    },

    Click {
        button: u32,
        x: f32,
        y: f32,
    },

    Scroll {
        dx: f32,
        dy: f32,
        steps120_x: i32,
        steps120_y: i32,
    },
    Move {
        x: f32,
        y: f32,
    },
    Enter,
    Leave,
}

pub struct PointerArea {
    tag: u64,
    claim_left: bool,
}

impl PointerArea {
    pub fn new(tag: u64) -> PointerArea {
        PointerArea {
            tag,
            claim_left: false,
        }
    }

    pub fn claim_left(mut self, claim: bool) -> PointerArea {
        self.claim_left = claim;
        self
    }

    pub fn tag(&self) -> u64 {
        self.tag
    }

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
            Input::Press {
                button,
                x,
                y,
                count,
                ..
            } => (
                PointerEvent::Press {
                    button,
                    x,
                    y,
                    count,
                },
                true,
            ),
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
            Input::PointerMove { x, y } => (PointerEvent::Move { x, y }, false),
            Input::PointerEnter => (PointerEvent::Enter, false),
            Input::PointerLeave => (PointerEvent::Leave, false),
            _ => return false,
        };
        cx.emit(Event::Pointer(cx.id, self.tag, e));
        used
    }
}
