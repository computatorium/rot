use std::ffi::c_void;

use crate::geom::{Bounds, px};
use crate::widgets::PointerEvent;
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, PaintCx, Role, Widget};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeSurface {
    pub display: *mut c_void,

    pub surface: *mut c_void,
}

#[allow(
    unsafe_code,
    reason = "the one Send impl of an opaque libwayland handle"
)]
unsafe impl Send for NativeSurface {}

#[derive(Clone, Debug, Default)]
pub struct VideoSurface;

impl VideoSurface {
    pub fn new() -> VideoSurface {
        VideoSurface
    }
}

impl Widget for VideoSurface {
    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        cx.painter.clear(cx.px);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::Press {
                button: BUTTON_LEFT,
                count,
                ..
            } => {
                cx.request_focus();
                if *count == 2 {
                    cx.emit(Event::Activated(cx.id, 0));
                }
                true
            }
            Input::PointerMove { x, y } => {
                cx.emit(Event::Pointer(
                    cx.id,
                    0,
                    PointerEvent::Move { x: *x, y: *y },
                ));
                false
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn press_feedback(&self) -> bool {
        false
    }

    fn native_surface(&self) -> bool {
        true
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Image,
            label: Some("Video".into()),
            ..Access::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoPlace {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: f32,
}

impl VideoPlace {
    pub fn of(b: Bounds, scale: f32) -> Option<VideoPlace> {
        let (x0, y0) = (px(b.x0, 1.0), px(b.y0, 1.0));
        let (x1, y1) = (px(b.x1, 1.0), px(b.y1, 1.0));
        (x1 > x0 && y1 > y0).then_some(VideoPlace {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
            scale,
        })
    }

    pub fn pixels(&self) -> (u32, u32) {
        let px = |l: i32| (crate::geom::px(l, self.scale) as u32).max(1);
        (px(self.w), px(self.h))
    }
}
