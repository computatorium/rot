//! Themed cursor images for named cursors (cursor-shape-v1 and the
//! default pointer). The XCursor theme and size come from
//! `[input.cursor]` (the same values are exported to clients as
//! `XCURSOR_THEME`/`XCURSOR_SIZE`); a drawn arrow if no theme is installed.

use std::collections::HashMap;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::input::pointer::CursorIcon;
use smithay::utils::{Logical, Point, Transform};
use tracing::warn;
use xcursor::parser::{Image, parse_xcursor};

/// RGBA pixels, size, hotspot.
pub type CursorImage = (Vec<u8>, (u16, u16), (u16, u16));

pub struct Cursors {
    theme: xcursor::CursorTheme,
    pub theme_name: String,
    pub size: u32,
    /// (icon, integer scale) → buffer and hotspot (logical).
    cache: HashMap<(CursorIcon, u32), (MemoryRenderBuffer, Point<i32, Logical>)>,
    warned: bool,
}

/// Alternative names for icons older themes spell differently.
fn fallbacks(icon: CursorIcon) -> &'static [&'static str] {
    match icon {
        CursorIcon::Default => &["left_ptr", "arrow"],
        CursorIcon::Pointer => &["hand2", "hand1"],
        CursorIcon::Text => &["xterm", "ibeam"],
        CursorIcon::Move | CursorIcon::AllScroll => &["fleur"],
        CursorIcon::Wait => &["watch"],
        CursorIcon::Crosshair => &["cross", "tcross"],
        CursorIcon::NotAllowed => &["crossed_circle", "circle"],
        CursorIcon::EResize => &["right_side"],
        CursorIcon::WResize => &["left_side"],
        CursorIcon::NResize => &["top_side"],
        CursorIcon::SResize => &["bottom_side"],
        CursorIcon::NeResize => &["top_right_corner"],
        CursorIcon::NwResize => &["top_left_corner"],
        CursorIcon::SeResize => &["bottom_right_corner"],
        CursorIcon::SwResize => &["bottom_left_corner"],
        CursorIcon::EwResize | CursorIcon::ColResize => &["sb_h_double_arrow", "h_double_arrow"],
        CursorIcon::NsResize | CursorIcon::RowResize => &["sb_v_double_arrow", "v_double_arrow"],
        _ => &[],
    }
}

impl Cursors {
    pub fn load(theme_name: &str, size: u32) -> Cursors {
        let theme_name = theme_name.to_string();
        let size = size.clamp(8, 256);
        Cursors {
            theme: xcursor::CursorTheme::load(&theme_name),
            theme_name,
            size,
            cache: HashMap::new(),
            warned: false,
        }
    }

    /// The configured theme or size changed.
    pub fn is(&self, theme: &str, size: u32) -> bool {
        self.theme_name == theme && self.size == size
    }

    /// The default cursor image at scale 1 (XWayland's root cursor):
    /// RGBA pixels, size, hotspot.
    pub fn default_image(&self) -> Option<CursorImage> {
        let imgs = self.images(CursorIcon::Default)?;
        let img = imgs
            .iter()
            .min_by_key(|i| (i64::from(self.size) - i64::from(i.size)).abs())?;
        Some((
            img.pixels_rgba.clone(),
            (img.width as u16, img.height as u16),
            (img.xhot as u16, img.yhot as u16),
        ))
    }

    fn images(&self, icon: CursorIcon) -> Option<Vec<Image>> {
        std::iter::once(icon.name())
            .chain(fallbacks(icon).iter().copied())
            .find_map(|name| {
                let path = self.theme.load_icon(name)?;
                let data = std::fs::read(path).ok()?;
                parse_xcursor(&data)
            })
            .filter(|v| !v.is_empty())
    }

    /// Buffer and hotspot for `icon` at an output scale.
    pub fn get(
        &mut self,
        icon: CursorIcon,
        scale: f64,
    ) -> (MemoryRenderBuffer, Point<i32, Logical>) {
        let int_scale = (scale.ceil() as u32).clamp(1, 8);
        if let Some(hit) = self.cache.get(&(icon, int_scale)) {
            return hit.clone();
        }
        let want = self.size * int_scale;
        let images = self.images(icon).or_else(|| {
            (icon != CursorIcon::Default)
                .then(|| self.images(CursorIcon::Default))
                .flatten()
        });
        let entry = match images {
            Some(imgs) => {
                let img = imgs
                    .iter()
                    .min_by_key(|i| (i64::from(want) - i64::from(i.size)).abs())
                    .cloned()
                    .unwrap_or_else(|| imgs[0].clone());
                let buf = MemoryRenderBuffer::from_slice(
                    &img.pixels_rgba,
                    Fourcc::Argb8888,
                    (img.width as i32, img.height as i32),
                    int_scale as i32,
                    Transform::Normal,
                    None,
                );
                let hot = Point::from((
                    img.xhot as i32 / int_scale as i32,
                    img.yhot as i32 / int_scale as i32,
                ));
                (buf, hot)
            }
            None => {
                if !self.warned {
                    warn!(theme = %self.theme_name, "no cursor theme found; drawing a fallback arrow");
                    self.warned = true;
                }
                fallback_arrow(want, int_scale)
            }
        };
        self.cache.insert((icon, int_scale), entry.clone());
        entry
    }
}

/// A plain arrow (black fill, white outline), `px` tall.
fn fallback_arrow(px: u32, scale: u32) -> (MemoryRenderBuffer, Point<i32, Logical>) {
    let h = px.max(8) as i32;
    let w = (h * 2 / 3).max(6);
    let mut data = vec![0u8; (w * h * 4) as usize];
    // Inside the arrow: x <= y * 0.6 for the upper 3/4, then a stem.
    let inside = |x: i32, y: i32| -> bool {
        if y < 0 || x < 0 || y >= h || x >= w {
            return false;
        }
        let body = y * 3 / 4;
        if y <= body.max(1) && y < h * 3 / 4 {
            x <= y * 3 / 5
        } else {
            let sx = (h * 3 / 4) * 3 / 10;
            x >= sx && x <= sx + h / 8 && y < h
        }
    };
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            if inside(x, y) {
                let edge = !inside(x - 1, y)
                    || !inside(x + 1, y)
                    || !inside(x, y - 1)
                    || !inside(x, y + 1);
                // Argb8888 little-endian byte order: B, G, R, A.
                let v = if edge { 255 } else { 0 };
                data[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
    }
    let buf = MemoryRenderBuffer::from_slice(
        &data,
        Fourcc::Argb8888,
        (w, h),
        scale as i32,
        Transform::Normal,
        None,
    );
    (buf, Point::from((0, 0)))
}
