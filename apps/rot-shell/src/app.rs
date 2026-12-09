//! The shell as a rot-ui `MultiApp`: one layer surface per output for the
//! bar, one overlay surface for the notification stack, workers feeding it
//! through rot-ui's `Waker`.
//!
//! Nothing here wakes up by itself: the loop blocks in epoll on the
//! compositor socket, the waker channel and the theme watcher; the only
//! timers are the next clock boundary and the next notification expiry
//! (both delivered as delayed waker messages).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use jiff::Zoned;
use rot_core::locale::CivilDate;
use rot_ui::{
    Anchor, BUTTON_LEFT, BUTTON_MIDDLE, BUTTON_RIGHT, DateGrid, Event, Extent, Host, KeyboardMode,
    Layer, LayerSpec, Message, Metrics, MultiApp, OutputEvent, OutputId, OutputInfo, Point,
    PointerEvent, PopupSpec, SurfaceId, Tokens, Ui, Waker, WidgetId, WidgetPopup, WindowSpec,
};

use crate::bar::{self, Bar, BarData};
use crate::config::{Config, Module};
use crate::modules::{clock_text, format_has_seconds, next_wake, scroll_target};
use crate::notes::{self, Notes};
use crate::notify::{Pushed, REASON_CLOSED, REASON_DISMISSED, REASON_EXPIRED};
use crate::proto::{Protos, Tracker};
use crate::shell::Model;
use crate::sys::{self, VolumeAction};
use crate::target::Target;
use crate::tray;
use crate::{Msg, bus, ipc, notifyd};

/// The bar on one output.
struct OutBar {
    surface: SurfaceId,
    output: OutputId,
    /// The output's key, to pick its tags and title.
    key: Option<String>,
    bar: Bar,
}

struct NotesSurface {
    surface: SurfaceId,
    notes: Notes,
}

/// A tray menu that waits for the item's `AboutToShow` answer.
struct PendingMenu {
    item: String,
    surface: SurfaceId,
    /// The tray cell the menu opens below.
    area: WidgetId,
}

struct Shell {
    model: Model,
    protos: Protos,
    tokens: Tokens,
    waker: Option<Waker>,
    proto: Option<std::rc::Rc<Tracker>>,
    bars: Vec<OutBar>,
    notes: Option<NotesSurface>,
    notes_dirty: bool,
    bars_dirty: bool,
    scroll_acc: f64,
    hover: Option<u32>,
    /// Deadline (ms since start) the pending expiry message is for.
    expiry: Option<u64>,
    started: Instant,
    /// The session-bus connection while there is one.
    dbus: Option<zbus::Connection>,
    pending_menu: Option<PendingMenu>,
    /// The tray item whose menu is open.
    open_menu: Option<String>,
    dnd: Arc<AtomicBool>,
    volume: Option<rot_desktop::audio::Reader>,
    socket: Option<std::path::PathBuf>,
}

pub fn run(cfg: Config) -> Result<()> {
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let mut model = Model::new(cfg);
    if model.uses(Module::Clock) {
        model.clock_text = clock_text(&model.cfg.clock.format, &Zoned::now());
    }
    let shell = Shell {
        model,
        protos: Protos::default(),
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
        pending_menu: None,
        open_menu: None,
        dnd: Arc::new(AtomicBool::new(false)),
        volume: None,
        socket: None,
    };
    rot_ui::run_multi("Rot Shell", "org.rot.Shell", &tokens, shell)
}

/// Scroll notches of a scroll event (wheel clicks, or touchpad pixels).
fn notches(dy: f32, steps120: i32) -> f64 {
    /// Touchpad pixels that count as one wheel click.
    const PIXELS_PER_NOTCH: f64 = 15.0;
    if steps120 != 0 {
        f64::from(steps120) / 120.0
    } else {
        f64::from(dy) / PIXELS_PER_NOTCH
    }
}

impl Shell {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn metrics(&self) -> Metrics {
        Metrics::from_tokens(&self.tokens)
    }

    // ── layers ──────────────────────────────────────────────────────────

    fn bar_spec(&self) -> LayerSpec {
        let height = bar::height(&self.metrics());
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
            exclusive_zone: i32::try_from(height).unwrap_or(i32::MAX),
        }
    }

    fn notes_spec(&self) -> LayerSpec {
        let edge = self.metrics().sm;
        LayerSpec {
            namespace: "rot-shell-notifications".into(),
            layer: Layer::Overlay,
            anchor: Anchor {
                top: true,
                right: true,
                left: false,
                bottom: false,
            },
            width: Extent::Px(self.model.cfg.notifications.width),
            height: Extent::Content { max: 4000 },
            margin_top: Extent::Px(edge as u32),
            margin_right: edge as i32,
            margin_bottom: 0,
            margin_left: 0,
            keyboard: KeyboardMode::None,
            exclusive_zone: 0,
        }
    }

    fn open_bar(&mut self, host: &mut Host<'_>, info: &OutputInfo) {
        let key = info.key().map(str::to_string);
        let mut ui = Ui::new(&self.tokens);
        let mut bar = Bar::build(&mut ui, &self.model.cfg.bar);
        bar.sync(
            &mut ui,
            &BarData {
                model: &self.model,
                protos: &self.protos,
                output: key.as_deref(),
            },
        );
        let spec = WindowSpec::layer("Rot bar", self.bar_spec());
        match host.open(spec, Some(info.id), ui) {
            Ok(surface) => self.bars.push(OutBar {
                surface,
                output: info.id,
                key,
                bar,
            }),
            Err(e) => eprintln!("rot-shell: cannot open the bar on {:?}: {e:#}", info.name),
        }
    }

    /// Create, resize or drop the notification stack to match the queue.
    fn sync_notes(&mut self, host: &mut Host<'_>) {
        if !std::mem::take(&mut self.notes_dirty) {
            return;
        }
        if self.model.queue.visible().is_empty() {
            if let Some(n) = self.notes.take() {
                host.close(n.surface);
                self.set_hover(None);
            }
            return;
        }
        let cfg = &self.model.cfg.notifications;
        match &mut self.notes {
            None => {
                let output = self.notes_output(host);
                let mut ui = Ui::new(&self.tokens);
                notes::style_root(&mut ui);
                let mut notes = Notes::default();
                notes.sync(&mut ui, &self.model.queue, cfg);
                let spec = WindowSpec::layer("Rot notifications", self.notes_spec());
                match host.open(spec, output, ui) {
                    Ok(surface) => self.notes = Some(NotesSurface { surface, notes }),
                    Err(e) => eprintln!("rot-shell: cannot show notifications: {e:#}"),
                }
            }
            Some(n) => {
                if let Some(ui) = host.ui(n.surface) {
                    n.notes.sync(ui, &self.model.queue, cfg);
                }
                let surface = n.surface;
                host.set_layer(surface, self.notes_spec());
            }
        }
    }

    /// The configured output for notifications (`None` = the compositor's
    /// focused output).
    fn notes_output(&self, host: &Host<'_>) -> Option<OutputId> {
        let want = &self.model.cfg.notifications.output;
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

    fn sync_bars(&mut self, host: &mut Host<'_>) {
        if !std::mem::take(&mut self.bars_dirty) {
            return;
        }
        let Shell {
            bars,
            model,
            protos,
            ..
        } = self;
        for b in bars {
            if let Some(ui) = host.ui(b.surface) {
                b.bar.sync(
                    ui,
                    &BarData {
                        model,
                        protos,
                        output: b.key.as_deref(),
                    },
                );
            }
        }
    }

    fn settle(&mut self, host: &mut Host<'_>) {
        self.sync_notes(host);
        self.sync_bars(host);
    }

    // ── notifications ───────────────────────────────────────────────────

    /// Remove a notification and tell the client why.
    fn dismiss(&mut self, id: u32, reason: u32) {
        let now = self.now_ms();
        if self.model.queue.close(id, now) {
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
        let expired = self.model.queue.expire(now);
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
        let want = self.model.queue.next_deadline();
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
            self.model.queue.set_paused(old, false, now);
        }
        if let Some(new) = under {
            self.model.queue.set_paused(new, true, now);
        }
        self.hover = under;
        self.arm_expiry();
    }

    /// A click on a card: the default action on a left click, and every
    /// click but a hover dismisses it.
    fn card_clicked(&mut self, id: u32, button: u32) {
        let has_default = self.model.queue.get(id).is_some_and(|n| n.default_action());
        if button == BUTTON_LEFT
            && has_default
            && let Some(c) = &self.dbus
        {
            notifyd::action(c, id, "default");
        }
        if matches!(button, BUTTON_LEFT | BUTTON_RIGHT | BUTTON_MIDDLE) {
            self.dismiss(id, REASON_DISMISSED);
        }
    }

    // ── messages ────────────────────────────────────────────────────────

    fn on_msg(&mut self, host: &mut Host<'_>, m: Msg) {
        let now = self.now_ms();
        match m {
            Msg::Battery(b) => {
                self.model.battery = b;
                self.bars_dirty = true;
            }
            Msg::Network(n) => {
                self.model.net = n;
                self.bars_dirty = true;
            }
            Msg::Volume(v) => {
                self.model.volume = v;
                self.bars_dirty = true;
            }
            Msg::Protos(p) => {
                self.protos = *p;
                self.bars_dirty = true;
            }
            Msg::Notify(inc) => {
                let pushed = self.model.queue.push(*inc, now);
                for id in self.model.queue.take_overflow() {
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
                self.model.queue.set_dnd(on);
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
                self.model.tray_upsert(*i);
                self.bars_dirty = true;
            }
            Msg::TrayGone(id) => self.bars_dirty |= self.model.tray_gone(&id),
            Msg::TrayClear => self.bars_dirty |= self.model.tray_clear(),
            Msg::TrayMenu(id, menu) => {
                self.model.tray_menu(&id, menu.clone());
                self.show_tray_menu(host, &id, menu);
            }
        }
    }

    fn tick_clock(&mut self) {
        let at = Zoned::now();
        let fmt = &self.model.cfg.clock.format;
        let text = clock_text(fmt, &at);
        if text != self.model.clock_text {
            self.model.clock_text = text;
            self.bars_dirty = true;
        }
        if let Some(w) = &self.waker {
            let secs = u64::try_from(at.timestamp().as_second()).unwrap_or(0);
            let nanos = u32::try_from(at.subsec_nanosecond()).unwrap_or(0);
            w.send_after(next_wake(secs, nanos, format_has_seconds(fmt)), Msg::Tick);
        }
    }

    // ── pointer ─────────────────────────────────────────────────────────

    fn pointer(&mut self, host: &mut Host<'_>, surface: SurfaceId, tag: u64, ev: PointerEvent) {
        let Some(target) = Target::of(tag) else {
            return;
        };
        match (target, ev) {
            (Target::Card(_), PointerEvent::Leave) => self.set_hover(None),
            (Target::Card(id), PointerEvent::Enter) => self.set_hover(Some(id)),
            (Target::Card(id), PointerEvent::Click { button, .. }) => self.card_clicked(id, button),
            (_, PointerEvent::Scroll { dy, steps120_y, .. }) => {
                self.scroll(surface, target, notches(dy, steps120_y))
            }
            (Target::Volume, PointerEvent::Click { button, .. })
                if button == BUTTON_LEFT || button == BUTTON_MIDDLE =>
            {
                self.volume(VolumeAction::ToggleMute);
            }
            (Target::Clock, PointerEvent::Click { button, .. }) if button == BUTTON_LEFT => {
                self.open_calendar(host, surface);
            }
            (Target::Tray(i), PointerEvent::Click { button, .. }) => {
                self.tray_click(host, surface, i, button);
            }
            _ => {}
        }
    }

    fn bar_of(&self, surface: SurfaceId) -> Option<&OutBar> {
        self.bars.iter().find(|b| b.surface == surface)
    }

    /// The bounds of the pointer area for `t` on the bar of `surface`.
    fn area_bounds(
        &self,
        host: &mut Host<'_>,
        surface: SurfaceId,
        t: Target,
    ) -> Option<(WidgetId, rot_ui::Bounds)> {
        let area = self.bar_of(surface)?.bar.area(t)?;
        let b = host.ui(surface)?.bounds(area)?;
        Some((area, b))
    }

    fn open_calendar(&mut self, host: &mut Host<'_>, surface: SurfaceId) {
        let Some((area, b)) = self.area_bounds(host, surface, Target::Clock) else {
            return;
        };
        let today = CivilDate::today();
        let mut grid = DateGrid::new(today.year(), today.month())
            .header(true)
            .first_weekday(self.model.cfg.clock.week_start.weekday());
        grid.set_today(today);
        grid.select(today);
        if let Some(ui) = host.ui(surface) {
            ui.open_popup(area, PopupSpec::below(b, WidgetPopup::boxed(grid)));
        }
    }

    fn tray_click(&mut self, host: &mut Host<'_>, surface: SurfaceId, i: usize, button: u32) {
        let Some(item) = self.model.tray.get(i).cloned() else {
            return;
        };
        let Some((area, b)) = self.area_bounds(host, surface, Target::Tray(i)) else {
            return;
        };
        let Some(c) = self.dbus.clone() else { return };
        if button == BUTTON_RIGHT || (button == BUTTON_LEFT && item.is_menu) {
            // The menu opens when the item has answered `AboutToShow`.
            if !item.menu_path.is_empty()
                && let Some(w) = &self.waker
            {
                tray::about_to_show(&c, &item.id, &item.menu_path, &tray::Tx::from(w));
                self.pending_menu = Some(PendingMenu {
                    item: item.id,
                    surface,
                    area,
                });
            }
        } else if button == BUTTON_LEFT || button == BUTTON_MIDDLE {
            let method = if button == BUTTON_LEFT {
                "Activate"
            } else {
                "SecondaryActivate"
            };
            tray::activate(&c, &item.id, method, b.x0 as i32, b.y1 as i32);
        }
    }

    /// Open the menu a tray item answered with, below its cell, if the
    /// user asked for it.
    fn show_tray_menu(&mut self, host: &mut Host<'_>, item: &str, menu: Option<rot_ui::Menu>) {
        let Some(p) = self.pending_menu.take_if(|p| p.item == item) else {
            return;
        };
        let (Some(menu), Some(ui)) = (menu, host.ui(p.surface)) else {
            return;
        };
        let Some(b) = ui.bounds(p.area) else { return };
        ui.open_menu_at(Point::new(b.x0, b.y1), menu, false);
        self.open_menu = Some(p.item);
    }

    /// A tray menu entry was chosen: tell the item.
    fn menu_chosen(&mut self, command: &str) {
        let Some(item) = self.open_menu.take() else {
            return;
        };
        let path = self
            .model
            .tray
            .iter()
            .find(|t| t.id == item)
            .map(|t| t.menu_path.clone());
        if let (Some(c), Some(p), Ok(n)) = (&self.dbus, path, command.parse::<i32>()) {
            tray::menu_clicked(c, (tray::split_id(&item).0, &p), n);
        }
    }

    fn scroll(&mut self, surface: SurfaceId, target: Target, notches: f64) {
        self.scroll_acc += notches;
        let steps = self.scroll_acc.trunc();
        if steps == 0.0 {
            return;
        }
        self.scroll_acc -= steps;
        let dir = if steps > 0.0 { 1 } else { -1 };
        for _ in 0..steps.abs() as usize {
            match target {
                Target::Tags => {
                    let Some(key) = self.bar_of(surface).and_then(|b| b.key.clone()) else {
                        return;
                    };
                    let ws = self.protos.tags(&key).to_vec();
                    if let Some(t) = scroll_target(&ws, dir)
                        && let Some(p) = &self.proto
                    {
                        p.activate(&key, t);
                    }
                }
                Target::Volume => self.volume(if dir > 0 {
                    VolumeAction::Down
                } else {
                    VolumeAction::Up
                }),
                _ => return,
            }
        }
    }

    fn volume(&mut self, a: VolumeAction) {
        let v = &self.model.cfg.volume;
        let args = sys::volume_args(a, v.step, v.max);
        sys::run_wpctl(args, self.volume.clone());
    }

    /// A button of a widget was clicked.
    fn clicked(&mut self, surface: SurfaceId, w: WidgetId) {
        if let Some(n) = self.notes.as_ref().filter(|n| n.surface == surface) {
            let Some((id, key)) = n.notes.action_of(w).map(|(id, k)| (id, k.to_string())) else {
                return;
            };
            if let Some(c) = &self.dbus {
                notifyd::action(c, id, &key);
            }
            self.dismiss(id, REASON_DISMISSED);
        } else if let Some(b) = self.bar_of(surface)
            && let (Some(index), Some(key), Some(p)) =
                (b.bar.tag_of(w), b.key.as_deref(), &self.proto)
        {
            p.activate(key, index);
        }
    }
}

impl MultiApp for Shell {
    fn start(&mut self, host: &mut Host<'_>, waker: Waker) {
        // One worker thread for every D-Bus backend and pactl: each hides
        // its module and logs one line when absent, and comes back by
        // itself when it appears.
        let uses = bus::Uses {
            battery: self.model.uses(Module::Battery),
            network: self.model.uses(Module::Network),
            volume: self.model.uses(Module::Volume),
            tray: self.model.uses(Module::Tray),
        };
        self.volume = bus::start(waker.clone(), uses);
        let (tags, title) = (
            self.model.uses(Module::Tags),
            self.model.uses(Module::Title),
        );
        self.proto = Tracker::bind(&mut host.wire(), waker.clone(), tags, title);
        match ipc::serve(self.dnd.clone(), waker.clone()) {
            Ok(p) => self.socket = Some(p),
            Err(e) => eprintln!("rot-shell: control socket disabled: {e:#}"),
        }
        self.waker = Some(waker);
        if self.model.uses(Module::Clock) {
            self.tick_clock();
        }
    }

    fn output(&mut self, host: &mut Host<'_>, ev: OutputEvent) {
        match ev {
            OutputEvent::Added(info) => self.open_bar(host, &info),
            OutputEvent::Changed(info) => {
                for b in self.bars.iter_mut().filter(|b| b.output == info.id) {
                    b.key = info.key().map(str::to_string);
                }
                self.bars_dirty = true;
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
        self.settle(host);
    }

    fn event(&mut self, host: &mut Host<'_>, surface: SurfaceId, e: Event) {
        match e {
            Event::Clicked(w) => self.clicked(surface, w),
            Event::Pointer(_, tag, ev) => self.pointer(host, surface, tag, ev),
            Event::Command(c) => self.menu_chosen(&c),
            _ => {}
        }
        self.settle(host);
    }

    fn message(&mut self, host: &mut Host<'_>, msg: Message) {
        if let Ok(m) = msg.downcast::<Msg>() {
            self.on_msg(host, *m);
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
        for b in &self.bars {
            host.set_layer(b.surface, self.bar_spec());
        }
        if let Some(n) = &mut self.notes
            && let Some(ui) = host.ui(n.surface)
        {
            n.notes.reset(ui);
            notes::style_root(ui);
        }
        self.bars_dirty = true;
        self.notes_dirty = true;
        self.settle(host);
    }

    fn scale_changed(&mut self, host: &mut Host<'_>, surface: SurfaceId, _scale: f32) {
        // Text metrics differ per scale: the stack's height may change, and
        // tray pixmaps are picked for the pixel size.
        if self.notes.as_ref().is_some_and(|n| n.surface == surface) {
            self.notes_dirty = true;
        } else {
            self.bars_dirty = true;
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
