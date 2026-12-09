//! The shell as a rot-ui `MultiApp`: one layer surface per output for the
//! bar, one overlay surface for the notification stack, workers feeding it
//! through rot-ui's `Waker`.
//!
//! Nothing here wakes up by itself: the loop blocks in epoll on the
//! compositor socket, the waker channel and the theme watcher; the only
//! timers are the next clock boundary and the next notification expiry
//! (both delivered as delayed waker messages).

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use rot_ui::{
    Align, Anchor, Event, Extent, Host, Id, KeyboardMode, Layer, LayerSpec, Layout, Message,
    MultiApp, OutputEvent, OutputId, OutputInfo, SurfaceId, Tokens, Ui, Waker, WindowSpec,
};

use crate::config::{Config, Module};
use crate::modules::{format_has_seconds, format_local, next_wake, scroll_target};
use crate::notify::{Pushed, REASON_CLOSED, REASON_DISMISSED, REASON_EXPIRED};
use crate::proto::Tracker;
use crate::shell::{Act, Model};
use crate::sys::{self, VolumeAction};
use crate::tray;
use crate::view::{BarView, NotesView, Origin, Shared, Touch};
use crate::{Msg, bus, ipc, notifyd};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

struct Bar {
    surface: SurfaceId,
    output: OutputId,
    view: Id<BarView>,
}

struct Notes {
    surface: SurfaceId,
    view: Id<NotesView>,
}

struct Shell {
    shared: Rc<Shared>,
    tokens: Tokens,
    waker: Option<Waker>,
    proto: Option<Rc<Tracker>>,
    bars: Vec<Bar>,
    notes: Option<Notes>,
    notes_dirty: bool,
    bars_dirty: bool,
    scroll_acc: f64,
    hover: Option<u32>,
    /// Deadline (ms since start) the pending expiry message is for.
    expiry: Option<u64>,
    started: Instant,
    /// The session-bus connection while there is one.
    dbus: Option<zbus::Connection>,
    /// What a bar tooltip should become (applied when the UI settles).
    tooltip: Option<Option<String>>,
    dnd: Arc<AtomicBool>,
    volume: Option<rot_desktop::audio::Reader>,
    socket: Option<std::path::PathBuf>,
}

fn unix_now() -> (u64, u32) {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (d.as_secs(), d.subsec_nanos())
}

pub fn run(cfg: Config) -> Result<()> {
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let mut model = Model::new(cfg.clone(), &tokens);
    if model.uses(Module::Clock) {
        model.clock_text = format_local(&cfg.clock.format, unix_now().0 as i64);
    }
    let shell = Shell {
        shared: Rc::new(Shared {
            model: model.into(),
            protos: Default::default(),
            touches: Default::default(),
        }),
        tokens: tokens.clone(),
        waker: None,
        proto: None,
        bars: Vec::new(),
        notes: None,
        notes_dirty: false,
        bars_dirty: false,
        scroll_acc: 0.0,
        hover: None,
        expiry: None,
        started: Instant::now(),
        dbus: None,
        tooltip: None,
        dnd: Arc::new(AtomicBool::new(false)),
        volume: None,
        socket: None,
    };
    rot_ui::run_multi("Rot Shell", "org.rot.Shell", &tokens, shell)
}

impl Shell {
    fn model(&self) -> std::cell::RefMut<'_, Model> {
        self.shared.model.borrow_mut()
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    // ── layers ──────────────────────────────────────────────────────────

    fn bar_spec(&self, height: u32) -> LayerSpec {
        LayerSpec {
            namespace: "rot-shell-bar".into(),
            layer: Layer::Top,
            anchor: Anchor {
                top: true,
                left: true,
                right: true,
                bottom: false,
            },
            width: Extent::Px(0),
            height: Extent::Px(height),
            margin_top: Extent::Px(0),
            margin_right: 0,
            margin_bottom: 0,
            margin_left: 0,
            keyboard: KeyboardMode::None,
            exclusive_zone: height as i32,
        }
    }

    fn notes_spec(&self) -> LayerSpec {
        let edge = self.model().theme.metrics.sm as i32;
        LayerSpec {
            namespace: "rot-shell-notifications".into(),
            layer: Layer::Overlay,
            anchor: Anchor {
                top: true,
                right: true,
                left: false,
                bottom: false,
            },
            width: Extent::Px(self.model().cfg.notifications.width),
            height: Extent::Content { max: 4000 },
            margin_top: Extent::Px(edge as u32),
            margin_right: edge,
            margin_bottom: 0,
            margin_left: 0,
            keyboard: KeyboardMode::None,
            exclusive_zone: 0,
        }
    }

    fn view_ui<W: rot_ui::Widget>(&self, w: W) -> (Ui, Id<W>) {
        let mut ui = Ui::new(&self.tokens);
        let root = ui.root();
        let id = ui.add(
            root,
            w,
            Layout::default().grow(1.0).align_self(Align::Stretch),
        );
        (ui, id)
    }

    fn open_bar(&mut self, host: &mut Host<'_>, info: &OutputInfo) {
        let h = self.model().bar_height();
        let (ui, view) = self.view_ui(BarView::new(
            self.shared.clone(),
            info.key().map(str::to_string),
        ));
        let spec = WindowSpec::layer("Rot bar", self.bar_spec(h));
        match host.open(spec, Some(info.id), ui) {
            Ok(surface) => self.bars.push(Bar {
                surface,
                output: info.id,
                view,
            }),
            Err(e) => eprintln!("rot-shell: cannot open the bar on {:?}: {e:#}", info.name),
        }
    }

    /// Create, resize or drop the notification stack to match the queue.
    fn sync_notes(&mut self, host: &mut Host<'_>) {
        if !std::mem::take(&mut self.notes_dirty) {
            return;
        }
        if self.model().queue.visible().is_empty() {
            if let Some(n) = self.notes.take() {
                host.close(n.surface);
                self.set_hover(None);
            }
            return;
        }
        match &self.notes {
            None => {
                let output = self.notes_output(host);
                let (ui, view) = self.view_ui(NotesView::new(self.shared.clone()));
                let spec = WindowSpec::layer("Rot notifications", self.notes_spec());
                match host.open(spec, output, ui) {
                    Ok(surface) => self.notes = Some(Notes { surface, view }),
                    Err(e) => eprintln!("rot-shell: cannot show notifications: {e:#}"),
                }
            }
            Some(n) => {
                let (s, v) = (n.surface, n.view);
                host.set_layer(s, self.notes_spec());
                if let Some(ui) = host.ui(s) {
                    // Re-measure and repaint.
                    let _ = ui.get_mut(v);
                }
            }
        }
    }

    /// The configured output for notifications (`None` = the compositor's
    /// focused output).
    fn notes_output(&self, host: &Host<'_>) -> Option<OutputId> {
        let want = self.model().cfg.notifications.output.clone();
        if want == "focused" {
            return None;
        }
        let found = host
            .outputs()
            .iter()
            .find(|o| o.name.as_deref() == Some(want.as_str()))
            .map(|o| o.id);
        if found.is_none() {
            eprintln!(
                "rot-shell: notifications.output {want:?} not found, using the focused output"
            );
        }
        found
    }

    fn repaint_bars(&mut self, host: &mut Host<'_>) {
        if !std::mem::take(&mut self.bars_dirty) {
            return;
        }
        for b in &self.bars {
            if let Some(ui) = host.ui(b.surface) {
                let _ = ui.get_mut(b.view);
            }
        }
    }

    fn settle(&mut self, host: &mut Host<'_>) {
        self.sync_notes(host);
        self.repaint_bars(host);
        if let Some(text) = self.tooltip.take() {
            for b in &self.bars {
                if let Some(ui) = host.ui(b.surface) {
                    ui.set_tooltip(b.view, text.clone());
                }
            }
        }
    }

    // ── notifications ───────────────────────────────────────────────────

    /// Remove a notification and tell the client why.
    fn dismiss(&mut self, id: u32, reason: u32) {
        let now = self.now_ms();
        if self.model().queue.close(id, now) {
            if let Some(c) = &self.dbus {
                notifyd::closed(c, id, reason);
            }
            if self.hover == Some(id) {
                self.hover = None;
            }
            self.notes_dirty = true;
            self.arm_expiry();
        }
    }

    fn on_expiry(&mut self) {
        let now = self.now_ms();
        let expired = self.model().queue.expire(now);
        for id in &expired {
            if let Some(c) = &self.dbus {
                notifyd::closed(c, *id, REASON_EXPIRED);
            }
        }
        if !expired.is_empty() {
            self.notes_dirty = true;
        }
        self.arm_expiry();
    }

    /// One delayed message for the earliest expiry; a stale one is ignored
    /// when it arrives.
    fn arm_expiry(&mut self) {
        let want = self.model().queue.next_deadline();
        if self.expiry == want {
            return;
        }
        self.expiry = want;
        let (Some(deadline), Some(w)) = (want, &self.waker) else {
            return;
        };
        let delay = Duration::from_millis(deadline.saturating_sub(self.now_ms()));
        w.send_after(delay, Msg::Expiry(deadline));
    }

    /// Pause the countdown of the notification under the pointer.
    fn set_hover(&mut self, under: Option<u32>) {
        if under == self.hover {
            return;
        }
        let now = self.now_ms();
        if let Some(old) = self.hover {
            self.model().queue.set_paused(old, false, now);
        }
        if let Some(new) = under {
            self.model().queue.set_paused(new, true, now);
        }
        self.hover = under;
        self.arm_expiry();
    }

    // ── messages ────────────────────────────────────────────────────────

    fn on_msg(&mut self, m: Msg) {
        let now = self.now_ms();
        match m {
            Msg::Battery(b) => {
                self.model().battery = b;
                self.bars_dirty = true;
            }
            Msg::Network(n) => {
                self.model().net = n;
                self.bars_dirty = true;
            }
            Msg::Volume(v) => {
                self.model().volume = v;
                self.bars_dirty = true;
            }
            Msg::Protos(p) => {
                *self.shared.protos.borrow_mut() = *p;
                self.bars_dirty = true;
            }
            Msg::Notify(inc) => {
                let pushed = self.model().queue.push(*inc, now);
                for id in self.model().queue.take_overflow() {
                    if let Some(c) = &self.dbus {
                        notifyd::closed(c, id, REASON_EXPIRED);
                    }
                }
                if pushed != Pushed::Suppressed || self.notes.is_some() {
                    self.notes_dirty = true;
                }
                self.arm_expiry();
            }
            Msg::CloseNotification(id) => self.dismiss(id, REASON_CLOSED),
            Msg::Dnd => {
                let on = self.dnd.load(Ordering::SeqCst);
                self.model().queue.set_dnd(on);
            }
            Msg::Expiry(deadline) => {
                if self.expiry == Some(deadline) {
                    self.expiry = None;
                    self.on_expiry();
                }
            }
            Msg::Tick => self.tick_clock(),
            Msg::Session(c) => self.dbus = c,
            Msg::TrayItem(i) => {
                self.model().tray_upsert(*i);
                self.bars_dirty = true;
            }
            Msg::TrayGone(id) => {
                let changed = self.model().tray_gone(&id);
                self.bars_dirty |= changed;
            }
            Msg::TrayClear => {
                let changed = self.model().tray_clear();
                self.bars_dirty |= changed;
            }
            Msg::TrayMenu(id, menu) => {
                let changed = self.model().tray_menu(&id, menu);
                self.bars_dirty |= changed;
            }
        }
    }

    fn tick_clock(&mut self) {
        let (s, n) = unix_now();
        let fmt = self.model().cfg.clock.format.clone();
        let t = format_local(&fmt, s as i64);
        if t != self.model().clock_text {
            self.model().clock_text = t;
            self.bars_dirty = true;
        }
        if let Some(w) = &self.waker {
            w.send_after(next_wake(s, n, format_has_seconds(&fmt)), Msg::Tick);
        }
    }

    // ── pointer ─────────────────────────────────────────────────────────

    fn touch(&mut self, t: Touch) {
        match t {
            Touch::Hover(h) => self.set_hover(h),
            Touch::Press {
                origin,
                act,
                button,
                at,
            } => self.press(&origin, act, button, at),
            Touch::TrayHover(i) => {
                let text = i.and_then(|i| {
                    let m = self.model();
                    let t = m.tray.get(i)?;
                    Some(t.tooltip.clone()).filter(|s| !s.is_empty())
                });
                self.tooltip = Some(text);
            }
            Touch::MenuAbout(id) => {
                let path = self
                    .model()
                    .tray
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.menu_path.clone())
                    .filter(|p| !p.is_empty());
                if let (Some(c), Some(p), Some(w)) = (&self.dbus, path, &self.waker) {
                    tray::about_to_show(c, &id, &p, &tray::Tx::from(w));
                }
            }
            Touch::MenuChosen { item, command } => {
                let path = self
                    .model()
                    .tray
                    .iter()
                    .find(|t| t.id == item)
                    .map(|t| t.menu_path.clone());
                if let (Some(c), Some(p), Ok(n)) = (&self.dbus, path, command.parse::<i32>()) {
                    tray::menu_clicked(c, (tray::split_id(&item).0, &p), n);
                }
            }
            Touch::Scroll {
                origin,
                act,
                notches,
            } => self.scroll(&origin, act, notches),
        }
    }

    fn press(&mut self, origin: &Origin, act: Act, button: u32, at: (i32, i32)) {
        let left = button == BTN_LEFT;
        match act {
            Act::Tag(i) if left => {
                if let (Origin::Bar(Some(out)), Some(p)) = (origin, &self.proto) {
                    p.activate(out, i);
                }
            }
            Act::Volume if left || button == BTN_MIDDLE => self.volume(VolumeAction::ToggleMute),
            Act::Tray(i) if left || button == BTN_MIDDLE => {
                let id = self.model().tray.get(i).map(|t| t.id.clone());
                if let (Some(id), Some(c)) = (id, &self.dbus) {
                    let method = if left {
                        "Activate"
                    } else {
                        "SecondaryActivate"
                    };
                    tray::activate(c, &id, method, at.0, at.1);
                }
            }
            Act::Body(nid) => {
                let has_default = self
                    .model()
                    .queue
                    .get(nid)
                    .is_some_and(|n| n.default_action());
                if left
                    && has_default
                    && let Some(c) = &self.dbus
                {
                    notifyd::action(c, nid, "default");
                }
                if left || button == BTN_RIGHT || button == BTN_MIDDLE {
                    self.dismiss(nid, REASON_DISMISSED);
                }
            }
            Act::Button(nid, key) if left => {
                if let Some(c) = &self.dbus {
                    notifyd::action(c, nid, &key);
                }
                self.dismiss(nid, REASON_DISMISSED);
            }
            _ => {}
        }
    }

    fn scroll(&mut self, origin: &Origin, act: Act, notches: f64) {
        self.scroll_acc += notches;
        let steps = self.scroll_acc.trunc();
        if steps == 0.0 {
            return;
        }
        self.scroll_acc -= steps;
        let dir = if steps > 0.0 { 1 } else { -1 };
        for _ in 0..steps.abs() as usize {
            match act {
                Act::Tag(_) => {
                    let Origin::Bar(Some(out)) = origin else {
                        return;
                    };
                    let ws = self.shared.protos.borrow().tags(out).to_vec();
                    if let Some(t) = scroll_target(&ws, dir)
                        && let Some(p) = &self.proto
                    {
                        p.activate(out, t);
                    }
                }
                Act::Volume => self.volume(if dir > 0 {
                    VolumeAction::Down
                } else {
                    VolumeAction::Up
                }),
                _ => return,
            }
        }
    }

    fn volume(&mut self, a: VolumeAction) {
        let m = self.model();
        let v = &m.cfg.volume;
        let args = sys::volume_args(a, v.step, v.max);
        drop(m);
        sys::run_wpctl(args, self.volume.clone());
    }
}

impl MultiApp for Shell {
    fn start(&mut self, host: &mut Host<'_>, waker: Waker) {
        // One worker thread for every D-Bus backend and pactl: each hides
        // its module and logs one line when absent, and comes back by
        // itself when it appears.
        self.volume = {
            let m = self.model();
            let uses = bus::Uses {
                battery: m.uses(Module::Battery),
                network: m.uses(Module::Network),
                volume: m.uses(Module::Volume),
                tray: m.uses(Module::Tray),
            };
            drop(m);
            bus::start(waker.clone(), uses)
        };
        let (tags, title) = {
            let m = self.model();
            (m.uses(Module::Tags), m.uses(Module::Title))
        };
        self.proto = Tracker::bind(&mut host.wire(), waker.clone(), tags, title);
        match ipc::serve(self.dnd.clone(), waker.clone()) {
            Ok(p) => self.socket = Some(p),
            Err(e) => eprintln!("rot-shell: control socket disabled: {e:#}"),
        }
        self.waker = Some(waker);
        if self.model().uses(Module::Clock) {
            self.tick_clock();
        }
        let _ = host;
    }

    fn output(&mut self, host: &mut Host<'_>, ev: OutputEvent) {
        match ev {
            OutputEvent::Added(info) => self.open_bar(host, &info),
            OutputEvent::Changed(info) => {
                for b in self.bars.iter().filter(|b| b.output == info.id) {
                    if let Some(ui) = host.ui(b.surface)
                        && let Some(v) = ui.get_mut(b.view)
                    {
                        v.output = info.key().map(str::to_string);
                    }
                }
            }
            OutputEvent::Removed(id) => {
                for b in self.bars.iter().filter(|b| b.output == id) {
                    host.close(b.surface);
                }
                self.bars.retain(|b| b.output != id);
            }
        }
        // Tags and titles are keyed by output name.
        if let Some(p) = &self.proto {
            p.outputs_changed(host.wire().output_keys());
        }
    }

    fn event(&mut self, host: &mut Host<'_>, _surface: SurfaceId, e: Event) {
        if matches!(e, Event::Clicked(_)) {
            let touches = std::mem::take(&mut *self.shared.touches.borrow_mut());
            for t in touches {
                self.touch(t);
            }
        }
        self.settle(host);
    }

    fn message(&mut self, host: &mut Host<'_>, msg: Message) {
        if let Ok(m) = msg.downcast::<Msg>() {
            self.on_msg(*m);
        }
        self.settle(host);
    }

    fn surface_closed(&mut self, host: &mut Host<'_>, surface: SurfaceId) {
        // The compositor took the surface away (its output went).
        self.bars.retain(|b| b.surface != surface);
        if self.notes.as_ref().is_some_and(|n| n.surface == surface) {
            self.notes = None;
            self.notes_dirty = true;
        }
        self.settle(host);
    }

    fn theme_changed(&mut self, host: &mut Host<'_>, tokens: &Tokens) {
        self.tokens = tokens.clone();
        self.model().set_tokens(tokens);
        let h = self.model().bar_height();
        for b in &self.bars {
            host.set_layer(b.surface, self.bar_spec(h));
            if let Some(ui) = host.ui(b.surface) {
                let _ = ui.get_mut(b.view);
            }
        }
        self.notes_dirty = true;
        self.settle(host);
    }

    fn scale_changed(&mut self, host: &mut Host<'_>, surface: SurfaceId, _scale: f32) {
        // Text metrics differ per scale: the stack's height may change.
        if self.notes.as_ref().is_some_and(|n| n.surface == surface) {
            self.notes_dirty = true;
        }
        self.settle(host);
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        if let Some(p) = self.socket.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}
