use std::collections::HashMap;

use rot_layout::WindowId;
use rot_text::{Canvas, PixelOrder, TextStyle, TextSystem};
use rot_theme::{Rgba, TextRole, Typography};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::Transform;

use crate::theme::Color;

const CACHE_BYTES: usize = 512 << 10;

#[derive(Clone, Copy, Debug)]
pub struct Spec<'a> {
    pub title: &'a str,

    pub size: (i32, i32),
    pub color: Color,
    pub scale: f64,
    pub typography: &'a Typography,

    pub inset: f32,
}

impl Spec<'_> {
    fn px(&self) -> f32 {
        let s = self.scale as f32;
        let body = self.typography.size(TextRole::Body);
        body.min(0.75 * self.size.1 as f32 / s).max(1.0)
    }
}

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

    pub fn retain(&mut self, keep: impl Fn(WindowId) -> bool) {
        self.cache.retain(|id, _| keep(*id));
    }

    pub fn clear(&mut self) {
        self.cache.clear();
        self.text = None;
    }
}
