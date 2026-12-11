use serde::Deserialize;
use serde_json::json;

use crate::grab::Pixels;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        Rect::new(
            x,
            y,
            (self.right().min(o.right()) - x).max(0.0),
            (self.bottom().min(o.bottom()) - y).max(0.0),
        )
    }

    pub fn union(&self, o: &Rect) -> Rect {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect::new(
            x,
            y,
            self.right().max(o.right()) - x,
            self.bottom().max(o.bottom()) - y,
        )
    }

    pub fn parse(text: &str) -> Option<Rect> {
        let (at, size) = text.trim().split_once(' ')?;
        let (x, y) = at.split_once(',')?;
        let (w, h) = size.trim().split_once('x')?;
        let r = Rect::new(
            x.trim().parse().ok()?,
            y.trim().parse().ok()?,
            w.trim().parse().ok()?,
            h.trim().parse().ok()?,
        );
        (!r.is_empty()).then_some(r)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub name: String,
    pub area: Rect,
    pub focused: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Win {
    pub id: u64,
    pub identifier: Option<String>,
    pub title: String,
    pub app_id: String,
    pub area: Rect,
    pub stack: usize,
    pub focused: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub heads: Vec<Head>,
    pub windows: Vec<Win>,
}

impl Layout {
    pub fn focused_head(&self) -> Option<&Head> {
        self.heads
            .iter()
            .find(|h| h.focused)
            .or_else(|| self.heads.first())
    }

    pub fn focused_window(&self) -> Option<&Win> {
        self.windows.iter().find(|w| w.focused)
    }

    pub fn window(&self, id: u64) -> Option<&Win> {
        self.windows.iter().find(|w| w.id == id)
    }

    pub fn head(&self, name: &str) -> Option<&Head> {
        self.heads.iter().find(|h| h.name == name)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LayoutError {
    #[error("{0}")]
    Wm(#[from] rot_desktop::wm::Error),
    #[error("rot-wm sent an unreadable {0} list: {1}")]
    Unreadable(&'static str, String),
}

#[derive(Deserialize)]
struct RawHead {
    name: String,
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    #[serde(default)]
    focused: bool,
}

#[derive(Deserialize)]
struct RawGeometry {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

#[derive(Deserialize)]
struct RawWin {
    id: u64,
    #[serde(default)]
    app_id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    visible: bool,
    #[serde(default)]
    focused: bool,
    #[serde(default)]
    minimized: bool,
    geometry: Option<RawGeometry>,
    identifier: Option<String>,
    stack: Option<usize>,
}

fn rect(x: i64, y: i64, w: i64, h: i64) -> Rect {
    Rect::new(x as f64, y as f64, w as f64, h as f64)
}

pub fn layout() -> Result<Layout, LayoutError> {
    let heads: Vec<RawHead> =
        serde_json::from_value(rot_desktop::wm::request(json!({"request": "outputs"}))?)
            .map_err(|e| LayoutError::Unreadable("screen", e.to_string()))?;
    let wins: Vec<RawWin> =
        serde_json::from_value(rot_desktop::wm::request(json!({"request": "windows"}))?)
            .map_err(|e| LayoutError::Unreadable("window", e.to_string()))?;
    Ok(Layout {
        heads: heads
            .into_iter()
            .filter(|h| h.width > 0 && h.height > 0)
            .map(|h| Head {
                area: rect(h.x, h.y, h.width, h.height),
                name: h.name,
                focused: h.focused,
            })
            .collect(),
        windows: wins
            .into_iter()
            .filter(|w| w.visible && !w.minimized)
            .filter_map(|w| {
                let g = w.geometry?;
                Some(Win {
                    id: w.id,
                    identifier: w.identifier.filter(|i| !i.is_empty()),
                    title: w.title,
                    app_id: w.app_id,
                    area: rect(g.x, g.y, g.width, g.height),
                    stack: w.stack.unwrap_or(0),
                    focused: w.focused,
                })
            })
            .collect(),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub name: String,
    pub area: Rect,
    pub image: rot_ui::Image,
}

impl Screen {
    pub fn new(name: String, area: Rect, px: Pixels) -> Option<Screen> {
        let image = rot_ui::Image::from_rgba(px.width, px.height, px.rgba).ok()?;
        Some(Screen { name, area, image })
    }

    pub fn scale(&self) -> f64 {
        if self.area.w > 0.0 {
            f64::from(self.image.width()) / self.area.w
        } else {
            1.0
        }
    }

    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.image.width() || y >= self.image.height() {
            return None;
        }
        let i = (y as usize * self.image.width() as usize + x as usize) * 4;
        self.image
            .data()
            .get(i..i + 4)
            .and_then(|p| <[u8; 4]>::try_from(p).ok())
    }

    pub fn snap(&self, x: f64, y: f64) -> (f64, f64) {
        let s = self.scale();
        let (px, py) = self.to_pixel(x, y);
        let px = px.clamp(0, i64::from(self.image.width()) - 1);
        let py = py.clamp(0, i64::from(self.image.height()) - 1);
        (
            self.area.x + px as f64 / s,
            self.area.y + py as f64 / s,
        )
    }

    pub fn to_pixel(&self, x: f64, y: f64) -> (i64, i64) {
        let s = self.scale();
        (
            ((x - self.area.x) * s).floor() as i64,
            ((y - self.area.y) * s).floor() as i64,
        )
    }
}

pub fn compose(screens: &[Screen], area: Rect) -> Option<Pixels> {
    let touched: Vec<&Screen> = screens
        .iter()
        .filter(|s| !s.area.intersect(&area).is_empty())
        .collect();
    let scale = touched.iter().map(|s| s.scale()).fold(0.0_f64, f64::max);
    if touched.is_empty() || scale <= 0.0 {
        return None;
    }
    let w = u32::try_from(rot_base::px(area.w, scale)).ok()?;
    let h = u32::try_from(rot_base::px(area.h, scale)).ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    if let [only] = touched.as_slice()
        && only.area.x <= area.x
        && only.area.y <= area.y
        && only.area.right() >= area.right()
        && only.area.bottom() >= area.bottom()
    {
        return crop(only, area);
    }
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
    for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (ox, oy) = ((i % w as usize) as f64, (i / w as usize) as f64);
        let lx = area.x + (ox + 0.5) / scale;
        let ly = area.y + (oy + 0.5) / scale;
        let Some(s) = touched.iter().find(|s| s.area.contains(lx, ly)) else {
            continue;
        };
        let (sx, sy) = s.to_pixel(lx, ly);
        if let (Ok(sx), Ok(sy)) = (u32::try_from(sx), u32::try_from(sy))
            && let Some(p) = s.pixel(sx, sy)
        {
            *px = p;
        }
    }
    Some(Pixels {
        width: w,
        height: h,
        rgba,
    })
}

fn crop(s: &Screen, area: Rect) -> Option<Pixels> {
    let scale = s.scale();
    let x0 = rot_base::px(area.x - s.area.x, scale).max(0);
    let y0 = rot_base::px(area.y - s.area.y, scale).max(0);
    let x1 = rot_base::px(area.right() - s.area.x, scale).min(s.image.width() as i32);
    let y1 = rot_base::px(area.bottom() - s.area.y, scale).min(s.image.height() as i32);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (x0, y0, x1, y1) = (x0 as usize, y0 as usize, x1 as usize, y1 as usize);
    let stride = s.image.width() as usize * 4;
    let mut rgba = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for row in s.image.data().chunks_exact(stride).skip(y0).take(y1 - y0) {
        rgba.extend_from_slice(row.get(x0 * 4..x1 * 4)?);
    }
    Some(Pixels {
        width: (x1 - x0) as u32,
        height: (y1 - y0) as u32,
        rgba,
    })
}
