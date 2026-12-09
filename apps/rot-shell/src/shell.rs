//! The shell's state and drawing: what the bar and the notification stack
//! show, built from theme tokens only. No Wayland objects live here (the
//! surfaces are in `wl`), so layout and painting are plain functions of
//! the data and the scale.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;

use rot_ui::geom::{Bounds, PxRect, line_px, snap};
use rot_ui::theme::Theme;
use rot_ui::{Painter, Rgba, TextSystem, Tokens};

use crate::config::{Config, Module};
use crate::icons::{self, Image};
use crate::modules::{self, Seg, Target, Tone};
use crate::notify::{Notification, Queue, QueueConfig, Urgency};
use crate::proto::Protos;
use crate::sys::{Battery, NetState, Vol};
use crate::tray::{Item, Status};

/// What a pointer press or scroll on a region means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Tag(usize),
    Title,
    Clock,
    Volume,
    Battery,
    Network,
    /// Tray item `index`.
    Tray(usize),
    Body(u32),
    Button(u32, String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub b: Bounds,
    pub act: Act,
}

/// One notification card: logical rectangle within the stack surface.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub id: u32,
    pub b: Bounds,
}

pub struct Model {
    pub cfg: Config,
    pub theme: Theme,
    pub text: TextSystem,
    pub queue: Queue,
    pub battery: Option<Battery>,
    pub volume: Option<Vol>,
    pub net: NetState,
    pub clock_text: String,
    pub tray: Vec<Item>,
    /// Scaled icons by item id and pixel size; `None` when nothing could
    /// be found (the first letter is drawn instead).
    icon_cache: HashMap<(String, u32), Option<Image>>,
    icon_dirs: Vec<PathBuf>,
    /// Shaped bodies by notification id, valid for the key they were made
    /// with; pruned to the visible cards.
    body_cache: HashMap<u32, (u64, Rc<rot_text::TextLayout>)>,
}

/// The shaped body of a notification, made once per (text, spans, width,
/// scale).
fn body_layout(
    cache: &mut HashMap<u32, (u64, Rc<rot_text::TextLayout>)>,
    text: &mut TextSystem,
    style: &rot_text::TextStyle,
    n: &Notification,
    inner: f32,
    scale: f32,
) -> Rc<rot_text::TextLayout> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    n.body.hash(&mut h);
    for s in &n.spans {
        (s.start, s.end, s.bold, s.italic).hash(&mut h);
    }
    inner.to_bits().hash(&mut h);
    scale.to_bits().hash(&mut h);
    let key = h.finish();
    if let Some((k, l)) = cache.get(&n.id)
        && *k == key
    {
        return l.clone();
    }
    let spans: Vec<rot_text::Span> = n
        .spans
        .iter()
        .map(|s| rot_text::Span {
            range: s.start..s.end,
            weight: s.bold.then_some(700.0),
            italic: s.italic.then_some(true),
            color: None,
        })
        .collect();
    let lay = Rc::new(text.layout_rich(&n.body, style, &spans, Some(inner), scale));
    cache.insert(n.id, (key, lay.clone()));
    lay
}

/// The cell text of a tray icon: measured as the icon's width, painted as
/// the icon.
pub const ICON_CELL: &str = "\u{FFFC}";

/// The image for an item at `px` pixels: the named icon from the theme,
/// else the pixmap closest in size.
fn resolve_icon(item: &Item, px: u32, theme: &str, dirs: &[PathBuf]) -> Option<Image> {
    let attention = item.status == Status::NeedsAttention
        && !(item.attention_name.is_empty() && item.attention_pixmaps.is_empty());
    let (name, maps) = if attention {
        (&item.attention_name, &item.attention_pixmaps)
    } else {
        (&item.icon_name, &item.pixmaps)
    };
    let pixmaps = [PathBuf::from("/usr/share/pixmaps")];
    icons::lookup(name, px, theme, &item.theme_path, dirs, &pixmaps)
        .and_then(|p| icons::load_png(&p))
        .map(|i| i.fit(px))
        .or_else(|| icons::pick_pixmap(maps, px).map(|p| p.to_image().fit(px)))
}

pub fn queue_config(cfg: &Config) -> QueueConfig {
    let n = &cfg.notifications;
    QueueConfig {
        max_visible: n.max_visible,
        timeout_low_ms: u64::from(n.timeout_low) * 1000,
        timeout_normal_ms: u64::from(n.timeout_normal) * 1000,
        history: n.history,
    }
}

fn tone_colors(t: &Tokens, tone: Tone) -> (Option<Rgba>, Rgba) {
    let c = &t.colors;
    match tone {
        Tone::Normal => (None, c.text),
        Tone::Muted => (None, c.muted),
        Tone::Inverted => (Some(c.selection), c.selection_text),
        Tone::Urgent | Tone::Critical => (Some(c.urgent), c.urgent_text),
        Tone::Warning => (Some(c.warning), c.warning_text),
    }
}

/// Draw a premultiplied RGBA image with its top-left corner at `x`, `y`
/// (pixels), pixel by pixel (the painter has no image primitive; icons are
/// a few hundred pixels).
fn blit(p: &mut Painter, img: &Image, x: i32, y: i32) {
    for (i, px) in img.rgba.as_chunks::<4>().0.iter().enumerate() {
        let a = px[3];
        if a == 0 {
            continue;
        }
        let un = |c: u8| ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
        let (dx, dy) = ((i as u32 % img.w) as i32, (i as u32 / img.w) as i32);
        p.fill(
            PxRect::new(x + dx, y + dy, x + dx + 1, y + dy + 1),
            Rgba {
                r: un(px[0]),
                g: un(px[1]),
                b: un(px[2]),
                a,
            },
        );
    }
}

impl Model {
    pub fn new(cfg: Config, tokens: &Tokens) -> Model {
        Model {
            queue: Queue::new(queue_config(&cfg)),
            cfg,
            theme: Theme::from_tokens(tokens),
            text: TextSystem::new(),
            battery: None,
            volume: None,
            net: NetState::Unavailable,
            clock_text: String::new(),
            tray: Vec::new(),
            icon_cache: HashMap::new(),
            icon_dirs: icons::base_dirs(),
            body_cache: HashMap::new(),
        }
    }

    pub fn set_tokens(&mut self, t: &Tokens) {
        self.theme = Theme::from_tokens(t);
    }

    // ── tray ────────────────────────────────────────────────────────────

    fn forget_icons(&mut self, id: &str) {
        self.icon_cache.retain(|(i, _), _| i != id);
    }

    /// A new or changed item (keeps its place in the row).
    pub fn tray_upsert(&mut self, item: Item) {
        self.forget_icons(&item.id);
        match self.tray.iter_mut().find(|t| t.id == item.id) {
            Some(t) => *t = item,
            None => self.tray.push(item),
        }
    }

    pub fn tray_gone(&mut self, id: &str) -> bool {
        self.forget_icons(id);
        let n = self.tray.len();
        self.tray.retain(|t| t.id != id);
        self.tray.len() != n
    }

    pub fn tray_clear(&mut self) -> bool {
        self.icon_cache.clear();
        !std::mem::take(&mut self.tray).is_empty()
    }

    pub fn tray_menu(&mut self, id: &str, menu: Option<rot_ui::Menu>) -> bool {
        match self.tray.iter_mut().find(|t| t.id == id) {
            Some(t) if t.menu != menu => {
                t.menu = menu;
                true
            }
            _ => false,
        }
    }

    pub fn uses(&self, m: Module) -> bool {
        let b = &self.cfg.bar;
        b.left.contains(&m) || b.center.contains(&m) || b.right.contains(&m)
    }

    /// Bar height in logical pixels (separator line included): the line
    /// height of the UI face plus the density's extra space, never below a
    /// control's height.
    pub fn bar_height(&mut self) -> u32 {
        let style = self.theme.text_style(&self.theme.label);
        let line = self.text.layout("Ag", &style, None, 1.0).height();
        let m = &self.theme.metrics;
        ((line + 2.0 * m.xs + 1.0).max(m.control_h)).ceil() as u32
    }

    // ── bar ─────────────────────────────────────────────────────────────

    fn module_segs(&self, m: Module, protos: &Protos, output: Option<&str>) -> Vec<Seg> {
        let plain = |target, text: String, tone| {
            vec![Seg {
                target,
                text,
                tone,
                elastic: false,
            }]
        };
        match m {
            Module::Tags => output
                .map(|o| modules::tag_segs(protos.tags(o)))
                .unwrap_or_default(),
            Module::Title => output
                .and_then(|o| protos.title(o))
                .filter(|t| !t.is_empty())
                .map(|t| {
                    vec![Seg {
                        target: Target::Title,
                        text: t,
                        tone: Tone::Normal,
                        elastic: true,
                    }]
                })
                .unwrap_or_default(),
            Module::Clock if !self.clock_text.is_empty() => {
                plain(Target::Clock, self.clock_text.clone(), Tone::Normal)
            }
            Module::Clock => vec![],
            Module::Battery => self
                .battery
                .as_ref()
                .map(|b| {
                    let c = &self.cfg.battery;
                    let tone = if b.charging || b.full {
                        Tone::Normal
                    } else if b.percent <= c.critical {
                        Tone::Critical
                    } else if b.percent <= c.warning {
                        Tone::Warning
                    } else {
                        Tone::Normal
                    };
                    let plus = if b.charging { "+" } else { "" };
                    plain(Target::Battery, format!("bat {}%{plus}", b.percent), tone)
                })
                .unwrap_or_default(),
            Module::Volume => self
                .volume
                .as_ref()
                .map(|v| {
                    if v.muted {
                        plain(Target::Volume, "vol mute".into(), Tone::Muted)
                    } else {
                        plain(Target::Volume, format!("vol {}%", v.percent), Tone::Normal)
                    }
                })
                .unwrap_or_default(),
            Module::Tray => self
                .tray
                .iter()
                .enumerate()
                .filter(|(_, t)| t.status != Status::Passive)
                .map(|(i, t)| Seg {
                    target: Target::Tray(i),
                    text: ICON_CELL.into(),
                    tone: if t.status == Status::NeedsAttention {
                        Tone::Urgent
                    } else {
                        Tone::Normal
                    },
                    elastic: false,
                })
                .collect(),
            Module::Network => match &self.net {
                NetState::Unavailable => vec![],
                NetState::Offline => plain(Target::Network, "offline".into(), Tone::Muted),
                NetState::Wired => plain(Target::Network, "wired".into(), Tone::Normal),
                NetState::Wifi(s) => plain(Target::Network, format!("wifi {s}%"), Tone::Normal),
                NetState::Other(n) => plain(Target::Network, n.clone(), Tone::Normal),
            },
        }
    }

    fn region(&self, list: &[Module], protos: &Protos, output: Option<&str>) -> Vec<Seg> {
        list.iter()
            .flat_map(|m| self.module_segs(*m, protos, output))
            .collect()
    }

    /// Paint one output's bar and return its pointer regions.
    pub fn paint_bar(
        &mut self,
        p: &mut Painter,
        logical: (u32, u32),
        scale: f32,
        protos: &Protos,
        output: Option<&str>,
    ) -> Vec<Hit> {
        let base = p.clip();
        let left = self.region(&self.cfg.bar.left, protos, output);
        let center = self.region(&self.cfg.bar.center, protos, output);
        let right = self.region(&self.cfg.bar.right, protos, output);
        let Model {
            theme,
            text,
            cfg,
            tray,
            icon_cache,
            icon_dirs,
            ..
        } = self;
        let t = &theme.tokens;
        let style = theme.text_style(&theme.label);
        let (pw, ph) = (p.width() as i32, p.height() as i32);
        let sep = line_px(1.0, scale);
        p.fill(PxRect::new(0, 0, pw, ph), t.colors.background);
        p.fill(PxRect::new(0, ph - sep, pw, ph), t.colors.separator);

        let ts = RefCell::new(&mut *text);
        // Tray icons fill the bar's height less a little air.
        let icon_l = (((ph - sep) as f32 / scale) - 2.0 * theme.metrics.xs)
            .floor()
            .max(8.0);
        let icon_px = (icon_l * scale).round() as u32;
        let measure = |s: &str| {
            if s == ICON_CELL {
                icon_l
            } else {
                ts.borrow_mut().layout(s, &style, None, scale).width()
            }
        };
        let pad = theme.metrics.sm;
        let placed = modules::layout(logical.0 as f32, pad, &left, &center, &right, &measure);
        let content_h = (ph - sep) as f32;
        let mut hits = Vec::new();
        for c in placed {
            let r = snap(Bounds::new(c.x, 0.0, c.x + c.w, content_h / scale), scale);
            let (bg, fg) = tone_colors(t, c.tone);
            if let Target::Tray(i) = c.target {
                let item = &tray[i];
                let key = (item.id.clone(), icon_px);
                let img = icon_cache.entry(key).or_insert_with(|| {
                    resolve_icon(item, icon_px, &cfg.tray.icon_theme, icon_dirs)
                });
                let x0 = ((c.x + pad) * scale).round() as i32;
                let y0 = ((content_h - icon_px as f32) / 2.0).round() as i32;
                match img {
                    Some(img) => {
                        p.set_clip(PxRect::new(r.x0, 0, r.x1, ph).intersect(&base));
                        blit(p, img, x0, y0);
                        p.set_clip(base);
                    }
                    None => {
                        // No icon found: the item's first letter.
                        let letter: String = item.title.chars().next().into_iter().collect();
                        let lay = ts.borrow_mut().layout(
                            if letter.is_empty() { "?" } else { &letter },
                            &style,
                            None,
                            scale,
                        );
                        let ty = ((content_h - lay.height() * scale) / 2.0).round();
                        p.text(&mut ts.borrow_mut(), &lay, x0 as f32, ty, t.colors.text);
                    }
                }
                if c.tone == Tone::Urgent {
                    p.frame(
                        PxRect::new(r.x0, 0, r.x1, ph - sep),
                        line_px(1.0, scale),
                        t.colors.urgent,
                    );
                }
                hits.push(Hit {
                    b: Bounds::new(c.x, 0.0, c.x + c.w, logical.1 as f32),
                    act: Act::Tray(i),
                });
                continue;
            }
            if let Some(bg) = bg {
                p.fill(PxRect::new(r.x0, 0, r.x1, ph - sep), bg);
            }
            let lay = ts.borrow_mut().layout(&c.text, &style, None, scale);
            let y = ((content_h - lay.height() * scale) / 2.0).round();
            let x = (c.x + pad) * scale;
            p.set_clip(PxRect::new(r.x0, 0, r.x1, ph).intersect(&base));
            p.text(&mut ts.borrow_mut(), &lay, x, y, fg);
            p.set_clip(base);
            let act = match c.target {
                Target::Tag(i) => Act::Tag(i),
                Target::Title => Act::Title,
                Target::Clock => Act::Clock,
                Target::Battery => Act::Battery,
                Target::Volume => Act::Volume,
                Target::Network => Act::Network,
                Target::Tray(i) => Act::Tray(i),
            };
            hits.push(Hit {
                b: Bounds::new(c.x, 0.0, c.x + c.w, logical.1 as f32),
                act,
            });
        }
        p.set_clip(base);
        hits
    }

    // ── notifications ───────────────────────────────────────────────────

    /// Heights of the cards (and the "N more" row) for the current queue:
    /// returns the cards in stack order and the total height.
    pub fn layout_notes(&mut self, scale: f32) -> (Vec<Card>, f32) {
        let width = self.cfg.notifications.width as f32;
        let gap = self.theme.metrics.xs;
        let mut cards = Vec::new();
        let mut y = 0.0f32;
        let visible: Vec<Notification> = self.queue.visible().iter().map(|e| e.n.clone()).collect();
        self.body_cache
            .retain(|id, _| visible.iter().any(|n| n.id == *id));
        for n in &visible {
            let h = self.card_height(n, scale);
            cards.push(Card {
                id: n.id,
                b: Bounds::new(0.0, y, width, y + h),
            });
            y += h + gap;
        }
        if self.queue.waiting() > 0 {
            let h = self.more_height(scale);
            cards.push(Card {
                id: 0,
                b: Bounds::new(0.0, y, width, y + h),
            });
            y += h + gap;
        }
        (cards, (y - gap).max(0.0))
    }

    #[cfg(test)]
    pub fn body_cache_len(&self) -> usize {
        self.body_cache.len()
    }

    fn more_height(&mut self, scale: f32) -> f32 {
        let style = self.theme.text_style(&self.theme.label);
        let line = self.text.layout("Ag", &style, None, scale).height();
        line + 2.0 * self.theme.metrics.xs + 2.0
    }

    fn body_height(&mut self, n: &Notification, scale: f32) -> f32 {
        if n.body.is_empty() {
            return 0.0;
        }
        let inner = self.inner_width();
        let style = self.theme.text_style(&self.theme.label);
        let lay = body_layout(
            &mut self.body_cache,
            &mut self.text,
            &style,
            n,
            inner,
            scale,
        );
        let max = self.cfg.notifications.body_lines;
        lay.lines()
            .take(max)
            .last()
            .map(|l| l.y + l.height)
            .unwrap_or(0.0)
    }

    fn inner_width(&self) -> f32 {
        self.cfg.notifications.width as f32 - 2.0 * self.theme.metrics.md - 2.0
    }

    fn card_height(&mut self, n: &Notification, scale: f32) -> f32 {
        let m = self.theme.metrics;
        let style = self.theme.text_style(&self.theme.label);
        let line = self.text.layout("Ag", &style, None, scale).height();
        let mut h = 1.0 + m.sm + line;
        let body = self.body_height(n, scale);
        if body > 0.0 {
            h += m.xs + body;
        }
        if n.buttons().next().is_some() {
            h += m.sm + m.control_h;
        }
        h + m.sm + 1.0
    }

    /// Paint the stack; returns pointer regions (buttons before bodies so
    /// they win) and the cards for hover tracking.
    pub fn paint_notes(&mut self, p: &mut Painter, scale: f32) -> (Vec<Hit>, Vec<Card>) {
        let (cards, _) = self.layout_notes(scale);
        let visible: Vec<Notification> = self.queue.visible().iter().map(|e| e.n.clone()).collect();
        let waiting = self.queue.waiting();
        let inner_w = self.inner_width();
        let max_lines = self.cfg.notifications.body_lines;
        let Model {
            theme,
            text,
            body_cache,
            ..
        } = self;
        let t = &theme.tokens;
        let m = theme.metrics;
        let style = theme.text_style(&theme.label);
        let bold = style.clone().with_weight(700.0);
        let line_w = line_px(1.0, scale);
        let mut hits = Vec::new();
        let mut bodies = Vec::new();
        let base = p.clip();

        for card in &cards {
            let r = snap(card.b, scale);
            let Some(n) = visible.iter().find(|n| n.id == card.id) else {
                // "N more" row.
                p.fill(r, t.colors.surface);
                p.frame(r, line_w, t.colors.separator);
                let s = format!("{waiting} more");
                let lay = text.layout(&s, &style, None, scale);
                let y = card.b.y0 + (card.b.h() - lay.height()) / 2.0;
                p.text(
                    text,
                    &lay,
                    (card.b.x0 + m.md) * scale,
                    (y * scale).round(),
                    t.colors.muted,
                );
                continue;
            };
            let border = if n.urgency == Urgency::Critical {
                t.colors.urgent
            } else {
                t.colors.focused
            };
            p.fill(r, t.colors.surface);
            p.frame(r, line_w, border);
            let fg = if n.urgency == Urgency::Low {
                t.colors.muted
            } else {
                t.colors.text
            };
            let x = card.b.x0 + 1.0 + m.md;
            let mut y = card.b.y0 + 1.0 + m.sm;
            p.set_clip(r.inset(line_w).intersect(&base));
            // Summary (or the application name when it is empty), elided.
            let title = if n.summary.is_empty() {
                &n.app
            } else {
                &n.summary
            };
            let shown = {
                let ts = RefCell::new(&mut *text);
                modules::elide(title, inner_w, &|s: &str| {
                    ts.borrow_mut().layout(s, &bold, None, scale).width()
                })
            };
            let lay = text.layout(&shown, &bold, None, scale);
            p.text(text, &lay, x * scale, (y * scale).round(), fg);
            y += lay.height();
            if !n.body.is_empty() {
                y += m.xs;
                let lay = body_layout(body_cache, text, &style, n, inner_w, scale);
                let h = lay
                    .lines()
                    .take(max_lines)
                    .last()
                    .map(|l| l.y + l.height)
                    .unwrap_or(0.0);
                let clip = snap(Bounds::new(x, y, x + inner_w, y + h), scale);
                p.set_clip(clip.intersect(&r.inset(line_w)).intersect(&base));
                p.text(text, &lay, x * scale, (y * scale).round(), fg);
                p.set_clip(r.inset(line_w).intersect(&base));
                y += h;
            }
            if n.buttons().next().is_some() {
                y += m.sm;
                let mut bx = x;
                for a in n.buttons() {
                    let lay = text.layout(&a.label, &style, None, scale);
                    let w = lay.width() + 2.0 * m.md;
                    if bx + w > x + inner_w {
                        break;
                    }
                    let b = Bounds::new(bx, y, bx + w, y + m.control_h);
                    let br = snap(b, scale);
                    p.fill(br, t.colors.raised);
                    p.bevel(
                        br,
                        line_px(m.bevel, scale),
                        true,
                        t.colors.bevel_light,
                        t.colors.bevel_dark,
                    );
                    let ty = y + (m.control_h - lay.height()) / 2.0;
                    p.text(
                        text,
                        &lay,
                        (bx + m.md) * scale,
                        (ty * scale).round(),
                        t.colors.text,
                    );
                    hits.push(Hit {
                        b,
                        act: Act::Button(n.id, a.key.clone()),
                    });
                    bx += w + m.xs;
                }
            }
            p.set_clip(base);
            bodies.push(Hit {
                b: card.b,
                act: Act::Body(n.id),
            });
        }
        hits.extend(bodies);
        (hits, cards)
    }
}
