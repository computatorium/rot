//! Window titles on tab/stack headers, drawn with rot-text into small
//! memory buffers (one per header, re-drawn only when the title, size,
//! state, scale or theme changes). The text system — fonts, shaping,
//! glyph cache — is created with the first header, so sessions without
//! tabbed or stacked layouts never load fonts.

use std::collections::HashMap;

use rot_layout::WindowId;
use rot_text::{Canvas, PixelOrder, TextStyle, TextSystem};
use rot_theme::{Rgba, Typography};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::Transform;

use crate::theme::Color;

/// Glyph cache budget: headers show a handful of short strings.
const CACHE_BYTES: usize = 512 << 10;
/// Logical px between the header edge and the text.
const PAD: f32 = 6.0;

/// Everything a title image depends on.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    title: String,
    size: (i32, i32),
    color: [u8; 4],
    scale_bits: u64,
    style_size_bits: u32,
}

#[derive(Default)]
pub struct Titles {
    text: Option<TextSystem>,
    cache: HashMap<WindowId, (Key, MemoryRenderBuffer)>,
}

fn rgba(c: Color) -> [u8; 4] {
    c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

impl Titles {
    /// The title image for a header's inner area of `size` physical px,
    /// or `None` when there is no room for text.
    pub fn get(
        &mut self,
        id: WindowId,
        title: &str,
        size: (i32, i32),
        color: Color,
        scale: f64,
        typography: &Typography,
    ) -> Option<MemoryRenderBuffer> {
        let s = scale as f32;
        let (w, h) = size;
        if w as f32 <= 2.0 * PAD * s || h <= 0 || title.is_empty() {
            self.cache.remove(&id);
            return None;
        }
        // The UI size, shrunk to fit short headers.
        let px = typography.ui_size_px.min(0.75 * h as f32 / s).max(1.0);
        let key = Key {
            title: title.to_string(),
            size,
            color: rgba(color),
            scale_bits: scale.to_bits(),
            style_size_bits: px.to_bits(),
        };
        if let Some((k, buf)) = self.cache.get(&id)
            && *k == key
        {
            return Some(buf.clone());
        }
        let ts = self
            .text
            .get_or_insert_with(|| TextSystem::with_cache_bytes(CACHE_BYTES));
        let style = TextStyle::ui(typography).with_size(px);
        let layout = ts.layout_elided(title, &style, w as f32 / s - 2.0 * PAD, s);
        let mut px_data = vec![0u8; (w * h * 4) as usize];
        {
            let mut canvas = Canvas::new(&mut px_data, w as u32, h as u32, PixelOrder::Rgba);
            let y = ((h as f32 - layout.height() * s) / 2.0).round();
            let [r, g, b, a] = key.color;
            ts.draw(
                &layout,
                &mut canvas,
                ((PAD * s).round(), y),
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
        assert!(
            t.get(WindowId(1), "x", (10, 20), [1.0; 4], 1.0, &ty)
                .is_none()
        );
        assert!(
            t.get(WindowId(1), "", (300, 20), [1.0; 4], 1.0, &ty)
                .is_none()
        );
        assert!(t.text.is_none(), "fonts loaded without a title to draw");
    }
}
