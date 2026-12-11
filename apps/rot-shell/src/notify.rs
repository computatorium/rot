use std::collections::VecDeque;
use std::rc::Rc;

use jiff::Timestamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    Low,
    Normal,
    Critical,
}

impl Urgency {
    pub fn from_hint(b: Option<u8>) -> Urgency {
        match b {
            Some(0) => Urgency::Low,
            Some(2) => Urgency::Critical,
            _ => Urgency::Normal,
        }
    }
}

pub const REASON_EXPIRED: u32 = 1;
pub const REASON_DISMISSED: u32 = 2;
pub const REASON_CLOSED: u32 = 3;

pub const MAX_ACTIVE: usize = 64;

pub const MAX_SUMMARY: usize = 256;
pub const MAX_BODY: usize = 4096;
pub const MAX_ACTIONS: usize = 16;

fn truncate_chars(s: &mut String, max: usize) {
    if let Some((i, _)) = s.char_indices().nth(max) {
        s.truncate(i);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Incoming {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,

    pub actions: Vec<String>,
    pub urgency: Option<u8>,
    pub transient: bool,
    pub category: String,

    pub expire_timeout: i32,

    pub at: Timestamp,
}

impl Incoming {
    pub fn clamp(&mut self) {
        truncate_chars(&mut self.app, MAX_SUMMARY);
        truncate_chars(&mut self.summary, MAX_SUMMARY);
        truncate_chars(&mut self.body, MAX_BODY);
        truncate_chars(&mut self.category, MAX_SUMMARY);
        self.actions.truncate(MAX_ACTIONS * 2);
        for a in &mut self.actions {
            truncate_chars(a, MAX_SUMMARY);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub key: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Notification {
    pub id: u32,
    pub app: String,
    pub summary: String,

    pub body: String,
    pub spans: Vec<StyleSpan>,
    pub actions: Vec<Action>,
    pub urgency: Urgency,
    pub transient: bool,
    pub category: String,

    pub timeout_ms: Option<u64>,

    pub sent: Timestamp,
}

impl Notification {
    pub fn default_action(&self) -> bool {
        self.actions.iter().any(|a| a.key == "default")
    }

    pub fn buttons(&self) -> impl Iterator<Item = &Action> {
        self.actions.iter().filter(|a| a.key != "default")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueConfig {
    pub max_visible: usize,
    pub timeout_low_ms: u64,
    pub timeout_normal_ms: u64,
    pub history: usize,
    pub muted: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub n: Rc<Notification>,

    budget: Option<u64>,

    deadline: Option<u64>,
    paused: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pushed {
    Shown,
    Replaced,

    Suppressed,
}

pub struct Queue {
    cfg: QueueConfig,

    active: Vec<Entry>,
    history: VecDeque<Rc<Notification>>,
    dnd: bool,

    overflow: Vec<u32>,
}

impl Queue {
    pub fn new(cfg: QueueConfig) -> Queue {
        Queue {
            cfg,
            active: Vec::new(),
            history: VecDeque::new(),
            dnd: false,
            overflow: Vec::new(),
        }
    }

    pub fn set_config(&mut self, cfg: QueueConfig) {
        self.cfg = cfg;
    }

    pub fn take_overflow(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.overflow)
    }

    pub fn set_dnd(&mut self, on: bool) {
        self.dnd = on;
    }

    pub fn dnd(&self) -> bool {
        self.dnd
    }

    pub fn remove_history(&mut self, id: u32) -> bool {
        let n = self.history.len();
        self.history.retain(|h| h.id != id);
        self.history.len() != n
    }

    pub fn clear_history(&mut self) -> bool {
        !std::mem::take(&mut self.history).is_empty()
    }

    pub fn history(&self) -> &VecDeque<Rc<Notification>> {
        &self.history
    }

    pub fn visible(&self) -> &[Entry] {
        self.active
            .get(..self.cfg.max_visible)
            .unwrap_or(&self.active)
    }

    pub fn waiting(&self) -> usize {
        self.active.len().saturating_sub(self.cfg.max_visible)
    }

    pub fn get(&self, id: u32) -> Option<&Rc<Notification>> {
        self.active.iter().find(|e| e.n.id == id).map(|e| &e.n)
    }

    pub fn resolve(&self, inc: Incoming) -> Notification {
        let urgency = Urgency::from_hint(inc.urgency);
        let timeout_ms = match (urgency, inc.expire_timeout) {
            (Urgency::Critical, _) => None,
            (_, t) if t > 0 => Some(t as u64),
            (Urgency::Low, _) => Some(self.cfg.timeout_low_ms),
            (Urgency::Normal, _) => Some(self.cfg.timeout_normal_ms),
        };
        let (body, spans) = parse_markup(&inc.body);
        let mut actions = Vec::new();
        for pair in inc.actions.as_chunks::<2>().0 {
            actions.push(Action {
                key: pair[0].clone(),
                label: pair[1].clone(),
            });
        }
        Notification {
            id: inc.id,
            app: inc.app,
            summary: inc.summary,
            body,
            spans,
            actions,
            urgency,
            transient: inc.transient,
            category: inc.category,
            timeout_ms,
            sent: inc.at,
        }
    }

    pub fn push(&mut self, mut inc: Incoming, now: u64) -> Pushed {
        inc.clamp();
        let n = Rc::new(self.resolve(inc));
        if !n.transient {
            match self.history.iter_mut().find(|h| h.id == n.id) {
                Some(h) => *h = n.clone(),
                None => {
                    self.history.push_back(n.clone());
                    while self.history.len() > self.cfg.history {
                        self.history.pop_front();
                    }
                }
            }
        }
        let existing = self.active.iter().position(|e| e.n.id == n.id);
        let muted = self.cfg.muted.iter().any(|m| *m == n.app);
        if (self.dnd || muted) && n.urgency != Urgency::Critical {
            if let Some(i) = existing {
                self.active.remove(i);
                self.refresh(now);
            }
            return Pushed::Suppressed;
        }
        let entry = Entry {
            budget: n.timeout_ms,
            deadline: None,
            paused: existing
                .and_then(|i| self.active.get(i))
                .is_some_and(|e| e.paused),
            n,
        };
        let r = match existing {
            Some(i) => {
                if let Some(slot) = self.active.get_mut(i) {
                    *slot = entry;
                }
                Pushed::Replaced
            }
            None => {
                self.active.insert(0, entry);
                while self.active.len() > MAX_ACTIVE {
                    if let Some(old) = self.active.pop() {
                        self.overflow.push(old.n.id);
                    }
                }
                Pushed::Shown
            }
        };
        self.refresh(now);
        r
    }

    pub fn close(&mut self, id: u32, now: u64) -> bool {
        let Some(i) = self.active.iter().position(|e| e.n.id == id) else {
            return false;
        };
        self.active.remove(i);
        self.refresh(now);
        true
    }

    pub fn close_all(&mut self, keep_critical: bool, now: u64) -> Vec<u32> {
        let (kept, gone): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut self.active)
            .into_iter()
            .partition(|e| keep_critical && e.n.urgency == Urgency::Critical);
        self.active = kept;
        self.refresh(now);
        gone.into_iter().map(|e| e.n.id).collect()
    }

    pub fn expire(&mut self, now: u64) -> Vec<u32> {
        let mut due: Vec<(u64, u32)> = self
            .active
            .iter()
            .filter_map(|e| e.deadline.filter(|&d| d <= now).map(|d| (d, e.n.id)))
            .collect();
        due.sort();
        self.active
            .retain(|e| !e.deadline.is_some_and(|d| d <= now));
        self.refresh(now);
        due.into_iter().map(|(_, id)| id).collect()
    }

    pub fn next_deadline(&self) -> Option<u64> {
        self.active.iter().filter_map(|e| e.deadline).min()
    }

    pub fn set_paused(&mut self, id: u32, paused: bool, now: u64) {
        if let Some(e) = self.active.iter_mut().find(|e| e.n.id == id) {
            e.paused = paused;
        }
        self.refresh(now);
    }

    fn refresh(&mut self, now: u64) {
        let max = self.cfg.max_visible;
        for (i, e) in self.active.iter_mut().enumerate() {
            let running = i < max && !e.paused;
            if running && e.deadline.is_none() {
                if let Some(b) = e.budget.take() {
                    e.deadline = Some(now + b);
                }
            } else if !running && let Some(d) = e.deadline.take() {
                e.budget = Some(d.saturating_sub(now));
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleSpan {
    pub start: usize,
    pub end: usize,
    pub bold: bool,
    pub italic: bool,
}

pub fn parse_markup(src: &str) -> (String, Vec<StyleSpan>) {
    let mut out = String::new();
    let mut spans: Vec<StyleSpan> = Vec::new();
    let (mut bold, mut italic) = (0u32, 0u32);
    let mut rest = src;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            push_text(&mut out, &mut spans, &decode(rest), bold > 0, italic > 0);
            break;
        };
        push_text(
            &mut out,
            &mut spans,
            &decode(&rest[..lt]),
            bold > 0,
            italic > 0,
        );
        let tail = &rest[lt..];
        let Some(gt) = tail.find('>') else {
            push_text(&mut out, &mut spans, &decode(tail), bold > 0, italic > 0);
            break;
        };
        let inner = tail[1..gt].trim();
        rest = &tail[gt + 1..];
        let closing = inner.starts_with('/');
        let inner = inner.trim_start_matches('/').trim_end_matches('/').trim();
        let name = inner
            .split(|c: char| c.is_whitespace())
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match (name.as_str(), closing) {
            ("b", false) => bold += 1,
            ("b", true) => bold = bold.saturating_sub(1),
            ("i", false) => italic += 1,
            ("i", true) => italic = italic.saturating_sub(1),
            ("br", _) => push_text(&mut out, &mut spans, "\n", bold > 0, italic > 0),
            ("img", false) => {
                if let Some(alt) = attr(inner, "alt") {
                    push_text(&mut out, &mut spans, &decode(&alt), bold > 0, italic > 0);
                }
            }
            _ => {}
        }
    }
    (out, spans)
}

fn push_text(out: &mut String, spans: &mut Vec<StyleSpan>, s: &str, bold: bool, italic: bool) {
    if s.is_empty() {
        return;
    }
    let start = out.len();
    out.push_str(s);
    if !(bold || italic) {
        return;
    }
    match spans.last_mut() {
        Some(l) if l.end == start && l.bold == bold && l.italic == italic => l.end = out.len(),
        _ => spans.push(StyleSpan {
            start,
            end: out.len(),
            bold,
            italic,
        }),
    }
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let pos = tag.find(&format!("{name}="))?;
    let v = &tag[pos + name.len() + 1..];
    let q = v.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let v = &v[1..];
    Some(v[..v.find(q)?].to_string())
}

fn decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        let decoded = tail.find(';').filter(|&e| e <= 10).and_then(|e| {
            let ch = match &tail[1..e] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                n if n.starts_with("#x") || n.starts_with("#X") => {
                    char::from_u32(u32::from_str_radix(&n[2..], 16).ok()?)?
                }
                n if n.starts_with('#') => char::from_u32(n[1..].parse().ok()?)?,
                _ => return None,
            };
            Some((ch, e))
        });
        match decoded {
            Some((ch, e)) => {
                out.push(ch);
                rest = &tail[e + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}
