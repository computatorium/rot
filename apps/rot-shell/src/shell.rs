//! The shell's state and drawing: what the bar and the notification stack
//! show, built from theme tokens only. No Wayland objects live here (the
//! surfaces are in `wl`), so layout and painting are plain functions of
//! the data and the scale.

use std::cell::RefCell;

use rot_ui::geom::{Bounds, PxRect, line_px, snap};
use rot_ui::theme::Theme;
use rot_ui::{Painter, Rgba, TextSystem, Tokens};

use crate::config::{Config, Module};
use crate::modules::{self, Seg, Target, Tone};
use crate::notify::{Notification, Queue, QueueConfig, Urgency};
use crate::proto::Protos;
use crate::sys::{Battery, NetState, Vol};

/// What a pointer press or scroll on a region means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Tag(usize),
    Title,
    Clock,
    Volume,
    Battery,
    Network,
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
        }
    }

    pub fn set_tokens(&mut self, t: &Tokens) {
        self.theme = Theme::from_tokens(t);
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

    fn module_segs(
        &self,
        m: Module,
        protos: &Protos,
        output: Option<&crate::wl::Output>,
    ) -> Vec<Seg> {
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
                .map(|o| modules::tag_segs(&protos.output_workspaces(o).1))
                .unwrap_or_default(),
            Module::Title => output
                .and_then(|o| protos.focused_title(o))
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
            Module::Network => match &self.net {
                NetState::Unavailable => vec![],
                NetState::Offline => plain(Target::Network, "offline".into(), Tone::Muted),
                NetState::Wired => plain(Target::Network, "wired".into(), Tone::Normal),
                NetState::Wifi(s) => plain(Target::Network, format!("wifi {s}%"), Tone::Normal),
                NetState::Other(n) => plain(Target::Network, n.clone(), Tone::Normal),
            },
        }
    }

    fn region(
        &self,
        list: &[Module],
        protos: &Protos,
        output: Option<&crate::wl::Output>,
    ) -> Vec<Seg> {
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
        output: Option<&crate::wl::Output>,
    ) -> Vec<Hit> {
        let left = self.region(&self.cfg.bar.left, protos, output);
        let center = self.region(&self.cfg.bar.center, protos, output);
        let right = self.region(&self.cfg.bar.right, protos, output);
        let Model { theme, text, .. } = self;
        let t = &theme.tokens;
        let style = theme.text_style(&theme.label);
        let (pw, ph) = (p.width() as i32, p.height() as i32);
        let sep = line_px(1.0, scale);
        p.fill(PxRect::new(0, 0, pw, ph), t.colors.background);
        p.fill(PxRect::new(0, ph - sep, pw, ph), t.colors.separator);

        let ts = RefCell::new(&mut *text);
        let measure = |s: &str| ts.borrow_mut().layout(s, &style, None, scale).width();
        let pad = theme.metrics.sm;
        let placed = modules::layout(logical.0 as f32, pad, &left, &center, &right, &measure);
        let content_h = (ph - sep) as f32;
        let mut hits = Vec::new();
        for c in placed {
            let r = snap(Bounds::new(c.x, 0.0, c.x + c.w, content_h / scale), scale);
            let (bg, fg) = tone_colors(t, c.tone);
            if let Some(bg) = bg {
                p.fill(PxRect::new(r.x0, 0, r.x1, ph - sep), bg);
            }
            let lay = ts.borrow_mut().layout(&c.text, &style, None, scale);
            let y = ((content_h - lay.height() * scale) / 2.0).round();
            let x = (c.x + pad) * scale;
            p.set_clip(PxRect::new(r.x0, 0, r.x1, ph));
            p.text(&mut ts.borrow_mut(), &lay, x, y, fg);
            p.set_clip(PxRect::new(0, 0, pw, ph));
            let act = match c.target {
                Target::Tag(i) => Act::Tag(i),
                Target::Title => Act::Title,
                Target::Clock => Act::Clock,
                Target::Battery => Act::Battery,
                Target::Volume => Act::Volume,
                Target::Network => Act::Network,
            };
            hits.push(Hit {
                b: Bounds::new(c.x, 0.0, c.x + c.w, logical.1 as f32),
                act,
            });
        }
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
        let lay = self.text.layout(&n.body, &style, Some(inner), scale);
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
        let Model { theme, text, .. } = self;
        let t = &theme.tokens;
        let m = theme.metrics;
        let style = theme.text_style(&theme.label);
        let bold = style.clone().with_weight(700.0);
        let line_w = line_px(1.0, scale);
        let mut hits = Vec::new();
        let mut bodies = Vec::new();
        let (pw, ph) = (p.width() as i32, p.height() as i32);
        p.set_clip(PxRect::new(0, 0, pw, ph));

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
            p.set_clip(r.inset(line_w));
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
                let lay = text.layout_rich(&n.body, &style, &spans, Some(inner_w), scale);
                let h = lay
                    .lines()
                    .take(max_lines)
                    .last()
                    .map(|l| l.y + l.height)
                    .unwrap_or(0.0);
                let clip = snap(Bounds::new(x, y, x + inner_w, y + h), scale);
                p.set_clip(clip.intersect(&r.inset(line_w)));
                p.text(text, &lay, x * scale, (y * scale).round(), fg);
                p.set_clip(r.inset(line_w));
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
            p.set_clip(PxRect::new(0, 0, pw, ph));
            bodies.push(Hit {
                b: card.b,
                act: Act::Body(n.id),
            });
        }
        hits.extend(bodies);
        (hits, cards)
    }
}
