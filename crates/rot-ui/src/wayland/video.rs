//! Native surfaces of video widgets: one desynchronized `wl_subsurface`
//! below the window surface per [`crate::VideoSurface`] (see
//! `crate::video` for the contract with the application).
//!
//! rot-ui only places the surface: position (applied by the parent's
//! commit), size (`wp_viewport` destination under fractional scale,
//! `set_buffer_scale` otherwise; applied by the video surface's own
//! commit) and an empty input region. Its buffers belong to the
//! application's EGL window, so rot-ui never attaches to it.

use std::ffi::c_void;

use sctk::compositor::Region;
use sctk::reexports::client::Proxy;
use sctk::reexports::client::protocol::{wl_subsurface::WlSubsurface, wl_surface::WlSurface};
use sctk::reexports::protocols::wp::viewporter::client::wp_viewport::WpViewport;
use sctk::subcompositor::SubcompositorState;
use smithay_client_toolkit as sctk;

use crate::video::{NativeSurface, VideoPlace};
use crate::widget::WidgetId;

use super::State;
use super::win::WinId;

/// A live video subsurface.
pub(super) struct VideoSub {
    win: WinId,
    widget: WidgetId,
    subsurface: WlSubsurface,
    surface: WlSurface,
    viewport: Option<WpViewport>,
    /// What the application was last told: pixels and scale.
    told: Option<((u32, u32), f32)>,
}

impl VideoSub {
    fn destroy(self) {
        if let Some(v) = self.viewport {
            v.destroy();
        }
        self.subsurface.destroy();
        self.surface.destroy();
    }
}

impl State {
    /// Create (first time) or move the native surface of video widget
    /// `widget` of window `win`, and tell the application what it needs.
    pub(super) fn place_video(&mut self, win: WinId, widget: WidgetId, place: VideoPlace) {
        let Some(wi) = self.idx(win) else { return };
        let k = match self
            .videos
            .iter()
            .position(|v| v.win == win && v.widget == widget)
        {
            Some(k) => k,
            None => match self.create_video(wi, win, widget) {
                Some(v) => {
                    self.videos.push(v);
                    self.videos.len() - 1
                }
                None => return,
            },
        };
        let Some((parent, fractional, int_scale)) = self
            .win(wi)
            .map(|w| (w.surf.wl().clone(), w.fractional.is_some(), w.int_scale))
        else {
            return;
        };
        let Some(v) = self.videos.get_mut(k) else {
            return;
        };
        v.subsurface.set_position(place.x, place.y);
        match (&v.viewport, fractional) {
            (Some(vp), true) => vp.set_destination(place.w, place.h),
            _ => v.surface.set_buffer_scale(int_scale),
        }
        // The size takes effect with the video surface's own commit (it
        // keeps its current buffer), the position and stacking with the
        // parent's.
        v.surface.commit();
        parent.commit();
        let told = (place.pixels(), place.scale);
        let fresh = v.told.is_none();
        let changed = v.told != Some(told);
        v.told = Some(told);
        let native = NativeSurface {
            display: v
                .surface
                .backend()
                .upgrade()
                .map_or(std::ptr::null_mut(), |b| b.display_ptr().cast::<c_void>()),
            surface: v.surface.id().as_ptr().cast::<c_void>(),
        };
        let Some(win) = self.wins.get_mut(wi) else {
            return;
        };
        let ui = &mut win.ui;
        if fresh {
            ui.native_ready(widget, native);
        }
        if changed {
            ui.native_resized(widget, told.0, told.1);
        }
    }

    /// The video widget was removed from its Ui.
    pub(super) fn remove_video(&mut self, win: WinId, widget: WidgetId) {
        if let Some(k) = self
            .videos
            .iter()
            .position(|v| v.win == win && v.widget == widget)
        {
            self.videos.swap_remove(k).destroy();
        }
    }

    /// Window `win` went away: so do its video surfaces.
    pub(super) fn drop_videos_of(&mut self, win: WinId) {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.videos)
            .into_iter()
            .partition(|v| v.win == win);
        self.videos = kept;
        for v in gone {
            v.destroy();
        }
    }

    fn create_video(&self, wi: usize, win: WinId, widget: WidgetId) -> Option<VideoSub> {
        let Some(sub) = &self.subcompositor else {
            eprintln!("rot-ui: the compositor offers no wl_subcompositor: no video surface");
            return None;
        };
        let parent = self.win(wi)?.surf.wl().clone();
        let (subsurface, surface) = sub.create_subsurface(parent.clone(), &self.qh);
        // Desynchronized: the application commits video frames on its own
        // schedule, never waiting for (or blocking) the window's commits.
        subsurface.set_desync();
        subsurface.place_below(&parent);
        // The window keeps the pointer, keyboard and touch.
        match Region::new(&self.compositor) {
            Ok(empty) => surface.set_input_region(Some(empty.wl_region())),
            Err(e) => eprintln!("rot-ui: video input region: {e}"),
        }
        let viewport = self
            .viewporter
            .as_ref()
            .map(|vp| vp.get_viewport(&surface, &self.qh, super::protocols::Proto));
        Some(VideoSub {
            win,
            widget,
            subsurface,
            surface,
            viewport,
            told: None,
        })
    }
}

/// Bind `wl_subcompositor` if the compositor offers it.
pub(super) fn bind(
    compositor: &sctk::compositor::CompositorState,
    globals: &sctk::reexports::client::globals::GlobalList,
    qh: &sctk::reexports::client::QueueHandle<State>,
) -> Option<SubcompositorState> {
    SubcompositorState::bind(compositor.wl_compositor().clone(), globals, qh).ok()
}
