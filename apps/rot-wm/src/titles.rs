//! Window titles on tab/stack headers, drawn with rot-text into small
//! memory buffers (one per header, re-drawn only when the title, size,
//! state, scale or theme changes). The text system — fonts, shaping,
//! glyph cache — is created with the first header, so sessions without
//! tabbed or stacked layouts never load fonts.

use std::collections::HashMap;

use rot_layout::WindowId;
use rot_text::{Canvas, PixelOrder, TextStyle, TextSystem};
use rot_theme::{Rgba, TextRole, Typography};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::Transform;

use crate::theme::Color;

/// Glyph cache budget: headers show a handful of short strings.
const CACHE_BYTES: usize = 512 << 10;

/// What a title image is drawn from.
#[derive(Clone, Copy, Debug)]
pub struct Spec<'a> {
    pub title: &'a str,
    /// The header's inner area, physical px.
    pub size: (i32, i32),
    pub color: Color,
    pub scale: f64,
    pub typography: &'a Typography,
    /// Logical px between the header edge and the text.
    pub inset: f32,
}

impl Spec<'_> {
    /// The UI size, shrunk to fit short headers.
    fn px(&self) -> f32 {
        let s = self.scale as f32;
        let body = self.typography.size(TextRole::Body);
        body.min(0.75 * self.size.1 as f32 / s).max(1.0)
    }
}

/// Everything a title image depends on.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    title: String,
    size: (i32, i32),
    color: [u8; 4],
    scale_bits: u64,
    style_size_bits: u32,
    inset_bits: u32,
}

impl Key {
    /// Whether `spec` would draw the same image: compared in place, so a
    /// frame that changes nothing allocates nothing.
    fn matches(&self, spec: &Spec) -> bool {
        self.title == spec.title
            && self.size == spec.size
            && self.color == rgba(spec.color)
            && self.scale_bits == spec.scale.to_bits()
            && self.style_size_bits == spec.px().to_bits()
            && self.inset_bits == spec.inset.to_bits()
    }

    fn new(spec: &Spec) -> Key {
        Key {
            title: spec.title.to_string(),
            size: spec.size,
            color: rgba(spec.color),
            scale_bits: spec.scale.to_bits(),
            style_size_bits: spec.px().to_bits(),
            inset_bits: spec.inset.to_bits(),
        }
    }
}

#[derive(Default)]
pub struct Titles {
    text: Option<TextSystem>,
    cache: HashMap<WindowId, (Key, MemoryRenderBuffer)>,
}

fn rgba(c: Color) -> [u8; 4] {
    c.map(|v| rot_base::round_step(f64::from(v.clamp(0.0, 1.0)) * 255.0, 1.0) as u8)
}

impl Titles {
    /// The title image for window `id`'s header, or `None` when there is
    /// no room for text.
    pub fn get(&mut self, id: WindowId, spec: &Spec) -> Option<MemoryRenderBuffer> {
        let s = spec.scale as f32;
        let (w, h) = spec.size;
        if w as f32 <= 2.0 * spec.inset * s || h <= 0 || spec.title.is_empty() {
            self.cache.remove(&id);
            return None;
        }
        if let Some((k, buf)) = self.cache.get(&id)
            && k.matches(spec)
        {
            return Some(buf.clone());
        }
        let key = Key::new(spec);
        let px = spec.px();
        let (title, typography, inset) = (spec.title, spec.typography, spec.inset);
        let ts = self
            .text
            .get_or_insert_with(|| TextSystem::with_cache_bytes(CACHE_BYTES));
        let style = TextStyle::ui(typography).with_size(px);
        let layout = ts.layout_elided(
            title,
            &style,
            w as f32 / s - 2.0 * inset,
            s,
            rot_text::Elide::End,
        );
        let mut px_data = vec![0u8; (w * h * 4) as usize];
        {
            let mut canvas = Canvas::new(&mut px_data, w as u32, h as u32, PixelOrder::Rgba);
            let y =
                rot_base::round_step(f64::from((h as f32 - layout.height() * s) / 2.0), 1.0) as f32;
            let [r, g, b, a] = key.color;
            ts.draw(
                &layout,
                &mut canvas,
                (rot_base::round_step(f64::from(inset * s), 1.0) as f32, y),
                Rgba { r, g, b, a },
            );
        }
        // RGBA bytes in memory are DRM's ABGR8888.
        let buf = MemoryRenderBuffer::from_slice(
            &px_data,
            Fourcc::Abgr8888,
            (w, h),
            1,
            Transform::Normal,
            None,
        );
        self.cache.insert(id, (key, buf.clone()));
        Some(buf)
    }

    /// Drop titles of windows that are gone or no longer have a header.
    pub fn retain(&mut self, keep: impl Fn(WindowId) -> bool) {
        self.cache.retain(|id, _| keep(*id));
    }

    /// Theme changed: fonts may differ, start over.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.text = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_room_no_title() {
        let mut t = Titles::default();
        let ty = Typography::default();
        let spec = |title, w| Spec {
            title,
            size: (w, 20),
            color: [1.0; 4],
            scale: 1.0,
            typography: &ty,
            inset: 8.0,
        };
        assert!(t.get(WindowId(1), &spec("x", 10)).is_none());
        assert!(t.get(WindowId(1), &spec("", 300)).is_none());
        assert!(t.text.is_none(), "fonts loaded without a title to draw");
    }
}
