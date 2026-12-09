//! The video surface: a hole in the window with a native Wayland surface
//! behind it.
//!
//! The widget paints itself fully transparent. The platform layer
//! (`wayland/video.rs`) puts a desynchronized `wl_subsurface` *below* the
//! window surface at the widget's bounds, with an empty input region, so
//! the picture shows through the hole while overlay widgets (controls,
//! subtitles) draw above it in the window's own buffer and the pointer and
//! keyboard keep reaching the window.
//!
//! rot-ui owns the surface and never draws into it. The application
//! receives [`NativeSurface`] (the `wl_display` and `wl_surface` pointers of
//! the process-wide libwayland connection) in [`Event::SurfaceReady`] and
//! renders with whatever it likes (libmpv's render API on an EGL window
//! surface). Nothing here runs per video frame: the application renders on
//! its own thread and its EGL swap is paced by Wayland frame callbacks
//! (Mesa keeps them on a private queue), so the UI thread only sees the
//! rare [`Event::SurfaceResized`].
//!
//! Contract with the application:
//! - `SurfaceReady` arrives once per widget, then `SurfaceResized` (physical
//!   pixels, scale) after every layout that changes the box or the window
//!   scale. The pixel size is the logical box times the scale, rounded; the
//!   surface is scaled to the logical box by `wp_viewport` (fractional
//!   scale) or `wl_surface.set_buffer_scale` (integer scale).
//! - Render at that size; resize the `wl_egl_window` on `SurfaceResized`.
//! - The pointers stay valid until the widget is removed from the
//!   [`crate::Ui`] or the window closes. Destroy the EGL surface and window
//!   *before* removing the widget; stop rendering while the widget is
//!   hidden (its box is empty and the window background covers the old
//!   picture).

use std::ffi::c_void;

use crate::geom::{Bounds, px};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, PaintCx, Role, Widget};

/// The libwayland objects of a video surface.
///
/// Both pointers belong to rot-ui and are valid until the widget is removed
/// or the window closes (see the module contract). They come from the
/// system libwayland (`wayland-backend` with `client_system`), so
/// `eglGetDisplay(display)` and `wl_egl_window_create(surface, ..)` work on
/// them directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeSurface {
    /// `struct wl_display *`.
    pub display: *mut c_void,
    /// `struct wl_surface *` of the video subsurface.
    pub surface: *mut c_void,
}

// SAFETY: the pointers are opaque handles of libwayland-client objects.
// libwayland's proxy and display functions are thread-safe (EGL and the
// application's render thread use them from their own thread, which is the
// point of this type); the lifetime rule is the documented contract.
#[allow(
    unsafe_code,
    reason = "the one Send impl of an opaque libwayland handle"
)]
unsafe impl Send for NativeSurface {}

/// A transparent widget that marks where the video shows.
#[derive(Clone, Debug, Default)]
pub struct VideoSurface;

impl VideoSurface {
    /// Focusable; a double click arrives as `Event::Activated(id, 0)`. Give
    /// it a growing [`crate::Layout`]: it has no size of its own.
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

/// Where a video surface sits: whole logical pixels (what a subsurface
/// position and a viewport destination can express) and the scale of the
/// window it is in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoPlace {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: f32,
}

impl VideoPlace {
    /// Round the box's edges (not its size) to logical pixels, so
    /// neighbours stay flush. `None` while the box is empty.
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

    /// The size of the buffer to render, in physical pixels.
    pub fn pixels(&self) -> (u32, u32) {
        let px = |l: i32| (crate::geom::px(l, self.scale) as u32).max(1);
        (px(self.w), px(self.h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::ui_with;
    use crate::widget::SurfaceRequest;
    use crate::{Layout, Ui};

    fn requests(ui: &mut Ui) -> Vec<SurfaceRequest> {
        ui.layout();
        ui.take_surface_requests()
    }

    #[test]
    fn places_round_edges_and_size_the_buffer_at_the_scale() {
        let p = VideoPlace::of(Bounds::new(10.4, 20.5, 330.6, 200.2), 1.5);
        assert_eq!(
            p,
            Some(VideoPlace {
                x: 10,
                y: 21,
                w: 321,
                h: 179,
                scale: 1.5
            })
        );
        assert_eq!(p.map(|p| p.pixels()), Some((482, 269)));
        assert_eq!(VideoPlace::of(Bounds::default(), 1.0), None);
    }

    #[test]
    fn layout_places_once_per_change_and_removal_releases() {
        let mut v = None;
        let mut ui = ui_with(400.0, 300.0, 1.0, |ui| {
            let r = ui.root();
            v = Some(ui.add(
                r,
                VideoSurface::new(),
                Layout::default().width(320.0).height(200.0),
            ));
        });
        let Some(v) = v else { return };
        let first = requests(&mut ui);
        assert!(
            matches!(
                first.as_slice(),
                [SurfaceRequest::PlaceVideo { id, place }]
                    if *id == v.id() && (place.w, place.h) == (320, 200)
            ),
            "one placement of the fixed box"
        );
        assert!(requests(&mut ui).is_empty(), "unchanged: silent");
        ui.resize(400.0, 300.0, 2.0);
        assert!(
            matches!(
                requests(&mut ui).as_slice(),
                [SurfaceRequest::PlaceVideo { place, .. }] if place.pixels() == (640, 400)
            ),
            "a scale change places again at the new pixel size"
        );
        ui.remove(v);
        assert!(matches!(
            ui.take_surface_requests().as_slice(),
            [SurfaceRequest::RemoveVideo(i)] if *i == v.id()
        ));
    }
}
