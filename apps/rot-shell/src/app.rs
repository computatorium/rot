use std::collections::HashMap;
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
use crate::cheatsheet::{self, Sheet};
use crate::command::{Command, Dim, History};
use crate::config::{Config, Module, Position};
use crate::modules::{clock_text, format_has_seconds, next_wake, scroll_target};
use crate::notes::{self, Notes};
use crate::notify::{Pushed, REASON_CLOSED, REASON_DISMISSED, REASON_EXPIRED};
use crate::overlay::{self, HistoryIds, IconNames, MenuSpot, OsdIds};
use crate::polkit_ui::{self, Dialogs};
use crate::popover::{Edge, Popover};
use crate::preview::Job;
use crate::proto::{Protos, Tracker};
use crate::quick::{self, Act, Detail, Live, Pane};
use crate::shell::Model;
use crate::sys::{self, VolumeAction};
use crate::target::Target;
use crate::tray;
use crate::wmlink::{self, MenuOpen, Switch, WmEvent};
use crate::{Msg, bus, ipc, notifyd};

struct OutBar {
    surface: SurfaceId,
    output: OutputId,

    key: Option<String>,
    bar: Bar,
}

struct NotesSurface {
    surface: SurfaceId,
    notes: Notes,
}

struct MenuSurface {
    surface: SurfaceId,
    window: u64,
    items: Vec<(WidgetId, String)>,
}

struct HistorySurface {
    surface: SurfaceId,
    ids: HistoryIds,
}

struct OsdSurface {
    surface: SurfaceId,
    ids: OsdIds,
}

struct PendingMenu {
    item: String,
    surface: SurfaceId,

    area: WidgetId,
}

struct Shell {
    model: Model,
    component: rot_ui::standard::Component,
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

    expiry: Option<u64>,
    started: Instant,

    dbus: Option<zbus::Connection>,
    pending_menu: Option<PendingMenu>,

    open_menu: Option<String>,
    dnd: Arc<AtomicBool>,
    volume: Option<rot_desktop::audio::Reader>,
    bus: Option<bus::Bus>,
    brightness: Option<rot_desktop::audio::Reader>,
    system: Option<zbus::Connection>,
    menu: Option<MenuSurface>,
    popover: Option<Popover>,
    sheet: Option<Sheet>,
    fed: Option<Pane>,
    quick_problem: Option<String>,
    mixer: Option<quick::Mixer>,
    history: Option<HistorySurface>,
    history_dirty: bool,
    switcher: Option<SurfaceId>,
    switch: Option<Switch>,
    thumbs: HashMap<u64, rot_ui::Image>,
    icons: IconNames,
    osd: Option<OsdSurface>,
    osd_gen: u64,
    bar_shown: bool,
    bar_hover: bool,
    popup_hold: bool,
    tick_gen: u64,
    autohide_gen: u64,
    socket: Option<std::path::PathBuf>,
    polkit: Dialogs,
}

pub fn run(read: rot_ui::standard::Config<Config>) -> Result<()> {
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let boot = tokens.clone();
    rot_ui::run_multi(
        "Rot Shell",
        "org.rot.Shell",
        &tokens,
        read,
        move |loaded, component| {
            let mut cfg = loaded.value;
            let mut notes: Vec<String> = loaded.problems.iter().map(ToString::to_string).collect();
            notes.extend(cfg.reconcile());
            report(&notes);
            let bar_shown = !cfg.bar.autohide;
            let mut model = Model::new(cfg);
            if model.uses(Module::Clock) {
                model.clock_text = clock_text(&model.cfg.clock.format, &Zoned::now());
            }
            Shell {
                model,
                component,
                protos: Protos::default(),
                tokens: boot,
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
                bus: None,
                brightness: None,
                system: None,
                menu: None,
                popover: None,
                sheet: None,
                fed: None,
                quick_problem: None,
                mixer: None,
                history: None,
                history_dirty: false,
                switcher: None,
                switch: None,
                thumbs: HashMap::new(),
                icons: IconNames::default(),
                osd: None,
                osd_gen: 0,
                bar_shown,
                bar_hover: false,
                popup_hold: false,
                tick_gen: 0,
                autohide_gen: 0,
                socket: None,
                polkit: Dialogs::default(),
            }
        },
    )
}

fn quick_pane(t: Target) -> Option<Pane> {
    match t {
        Target::Session => Some(Pane::Session),
        Target::Network => Some(Pane::Network),
        Target::Battery | Target::Brightness => Some(Pane::Power),
        Target::Volume => Some(Pane::Sound),
        Target::Bluetooth => Some(Pane::Bluetooth),
        _ => None,
    }
}

fn quick_cx<'a>(model: &'a Model, protos: &Protos, problem: Option<&str>) -> quick::Cx<'a> {
    let tracked = model.uses(Module::Title) || model.uses(Module::Taskbar);
    quick::Cx {
        windows: tracked.then(|| protos.outputs.values().map(|o| o.windows.len()).sum()),
        model,
        detail: &model.detail,
        problem: problem.map(str::to_string),
    }
}

fn report(notes: &[String]) {
    if !notes.is_empty() {
        rot_desktop::notify::problem("rot-shell", "shell.toml has problems", &notes.join("; "));
    }
}

const MAX_SCROLL_STEPS: f64 = 16.0;
const CAPTURE_PROGRAM: &str = "rot-capture";

fn notches(dy: f32, steps120: i32) -> f64 {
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

    fn bar_spec(&self) -> LayerSpec {
        let m = self.metrics();
        let height = bar::height(&m);
        let autohide = self.model.cfg.bar.autohide;
        let shown = if autohide && !self.bar_shown {
            bar::logical_u32(m.border)
        } else {
            height
        };
        let bottom = self.model.cfg.bar.position == Position::Bottom;
        let gap = if self.model.cfg.bar.floating {
            m.sm as u32
        } else {
            0
        };
        LayerSpec {
            namespace: "rot-shell-bar".into(),
            layer: Layer::Top,
            anchor: Anchor {
                top: !bottom,
                left: true,
                right: true,
                bottom,
            },
            width: Extent::Px(0),
            height: Extent::Px(shown),
            margin_top: Extent::Px(if bottom { 0 } else { gap }),
            margin_right: gap as i32,
            margin_bottom: if bottom { gap as i32 } else { 0 },
            margin_left: gap as i32,
            keyboard: KeyboardMode::None,
            exclusive_zone: if autohide {
                0
            } else {
                i32::try_from(height + gap).unwrap_or(i32::MAX)
            },
            opaque: true,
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
            height: Extent::Content { max: u32::MAX },
            margin_top: Extent::Px(bar::logical_u32(edge)),
            margin_right: bar::logical(edge),
            margin_bottom: 0,
            margin_left: 0,
            keyboard: KeyboardMode::None,
            exclusive_zone: 0,
            opaque: false,
        }
    }

    fn open_bar(&mut self, host: &mut Host<'_>, info: &OutputInfo) {
        let only = &self.model.cfg.bar.outputs;
        if !only.is_empty() && !only.iter().any(|n| Some(n.as_str()) == info.key()) {
            return;
        }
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
        self.sync_history(host);
        self.sync_popover(host);
    }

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

    fn close_toasts(&mut self, keep_critical: bool) {
        let now = self.now_ms();
        let gone = self.model.queue.close_all(keep_critical, now);
        if gone.is_empty() {
            return;
        }
        for id in &gone {
            if let Some(c) = &self.dbus {
                notifyd::closed(c, *id, REASON_DISMISSED);
            }
        }
        if self.hover.is_some_and(|h| gone.contains(&h)) {
            self.hover = None;
        }
        self.notes_dirty = true;
        self.arm_expiry();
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

    fn on_msg(&mut self, host: &mut Host<'_>, m: Msg) {
        let now = self.now_ms();
        match m {
            Msg::Battery(b) => {
                self.model.battery = b;
                self.bars_dirty = true;
            }
            Msg::Network(n) => {
                if let Some(uri) = &n.portal
                    && self.model.net.portal.is_none()
                    && self.model.cfg.network.captive_portal
                {
                    sign_in_prompt(uri.clone());
                }
                self.model.net = n;
                self.bars_dirty = true;
            }
            Msg::Bluetooth(b) => {
                self.model.bluetooth = b;
                self.bars_dirty = true;
            }
            Msg::NetDetail(n) => self.model.detail.net = Live::of(n),
            Msg::Profiles(p) => self.model.detail.profiles = Live::of(p),
            Msg::Audio(Ok(a)) => self.model.detail.audio = Live::Ready(a),
            Msg::Audio(Err(e)) => {
                self.model.detail.audio = Live::Gone;
                self.quick_problem = Some(e);
            }
            Msg::QuickProblem(e) => self.quick_problem = Some(e),
            Msg::Bindings(Ok(list)) => self.open_sheet(host, list),
            Msg::Bindings(Err(e)) => eprintln!("rot-shell: key bindings: {e}"),
            Msg::Mic(Ok(v)) => {
                let text = if v.muted {
                    "Microphone muted"
                } else {
                    "Microphone on"
                };
                self.show_osd(host, text, f32::from(v.percent.min(100)) / 100.0, v.muted);
            }
            Msg::Mic(Err(e)) => eprintln!("rot-shell: microphone: {e}"),
            Msg::Blockers(what, list) => self.model.detail.blockers = Some((what, list)),
            Msg::Volume(v) => {
                let changed = match (&self.model.volume, &v) {
                    (Some(old), Some(new)) if old != new => Some(new.clone()),
                    _ => None,
                };
                self.model.volume = v;
                self.bars_dirty = true;
                if let Some(v) = changed {
                    let text = if v.muted {
                        "Volume muted".to_string()
                    } else {
                        format!("Volume {}%", v.percent)
                    };
                    self.show_osd(host, &text, f32::from(v.percent.min(100)) / 100.0, v.muted);
                }
            }
            Msg::Brightness(b) => {
                let changed = match (&self.model.brightness, &b) {
                    (Some(old), Some(new)) if old != new => Some(new.percent()),
                    _ => None,
                };
                self.model.brightness = b;
                self.bars_dirty = true;
                if let Some(p) = changed {
                    self.show_osd(
                        host,
                        &format!("Brightness {p}%"),
                        f32::from(p) / 100.0,
                        false,
                    );
                }
            }
            Msg::Media(t) => {
                self.model.media = t;
                self.bars_dirty = true;
            }
            Msg::System(c) => self.system = c,
            Msg::Wm(ev) => self.wm_event(host, *ev),
            Msg::Thumb(window, image) => self.thumb(host, window, image),
            Msg::OsdHide(g) => {
                if g == self.osd_gen
                    && let Some(o) = self.osd.take()
                {
                    host.close(o.surface);
                }
            }
            Msg::Autohide(g) => {
                let cfg = &self.model.cfg.bar;
                if g == self.autohide_gen
                    && cfg.autohide
                    && self.bar_shown
                    && !self.bar_hover
                    && !self.popup_hold
                {
                    self.bar_shown = false;
                    self.apply_bar_spec(host);
                }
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
                self.history_dirty = true;
                self.bars_dirty = true;
                self.arm_expiry();
            }
            Msg::CloseNotification(id) => self.dismiss(id, REASON_CLOSED),
            Msg::Command(c) => self.command(host, c),
            Msg::Expiry(deadline) => {
                if self.expiry == Some(deadline) {
                    self.expiry = None;
                    self.on_expiry();
                }
            }
            Msg::Tick(g) if g == self.tick_gen => self.tick_clock(),
            Msg::Tick(_) => {}
            Msg::Session(c) => self.dbus = c,
            Msg::Polkit(ev) => self.polkit_event(host, *ev),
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

    fn polkit_event(&mut self, host: &mut Host<'_>, ev: crate::polkit::Event) {
        let Some(w) = self.waker.clone() else { return };
        let cx = polkit_ui::Context {
            tokens: &self.tokens,
            waker: &w,
        };
        self.polkit.on_event(host, &cx, ev);
    }

    fn polkit_ui_event(&mut self, host: &mut Host<'_>, e: &Event) {
        let Some(w) = self.waker.clone() else { return };
        let cx = polkit_ui::Context {
            tokens: &self.tokens,
            waker: &w,
        };
        self.polkit.ui_event(host, &cx, e);
    }

    fn tick_clock(&mut self) {
        self.tick_gen += 1;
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
            w.send_after(
                next_wake(secs, nanos, format_has_seconds(fmt)),
                Msg::Tick(self.tick_gen),
            );
        }
    }

    fn pointer(&mut self, host: &mut Host<'_>, surface: SurfaceId, tag: u64, ev: PointerEvent) {
        let Some(target) = Target::of(tag) else {
            return;
        };
        if self.history.as_ref().is_some_and(|h| h.surface == surface) {
            if let (Target::Card(id), PointerEvent::Click { button, .. }) = (target, ev) {
                if button == BUTTON_RIGHT {
                    self.toggle_mute(id);
                } else if self.model.queue.remove_history(id) {
                    self.history_dirty = true;
                    self.bars_dirty = true;
                }
            }
            return;
        }
        match (target, ev) {
            (Target::Bar, PointerEvent::Enter) => self.bar_entered(host),
            (Target::Bar, PointerEvent::Leave) => self.bar_left(),
            (Target::Media, PointerEvent::Click { button, .. }) => self.media_click(button),
            (Target::Keyboard, PointerEvent::Click { button, .. }) => self.keyboard_click(button),
            (Target::Capture, PointerEvent::Click { button, .. }) if button == BUTTON_LEFT => {
                self.stop_capture();
            }
            (Target::Launcher, PointerEvent::Click { button, .. }) if button == BUTTON_LEFT => {
                self.run_command(&self.model.cfg.launcher.command);
            }

            (Target::Bell, PointerEvent::Click { button, .. }) => {
                self.bell_click(host, surface, button);
            }
            (Target::Tasks, PointerEvent::Click { button, x, y }) if button == BUTTON_MIDDLE => {
                self.close_task(host, surface, x, y);
            }
            (Target::Card(_), PointerEvent::Leave) => self.set_hover(None),
            (Target::Card(id), PointerEvent::Enter) => self.set_hover(Some(id)),
            (Target::Card(id), PointerEvent::Click { button, .. }) => self.card_clicked(id, button),
            (_, PointerEvent::Scroll { dy, steps120_y, .. }) => {
                self.scroll(host, surface, target, notches(dy, steps120_y))
            }
            (Target::Volume, PointerEvent::Click { button, .. }) if button == BUTTON_MIDDLE => {
                self.volume(VolumeAction::ToggleMute);
            }
            (Target::Bluetooth, PointerEvent::Click { button, .. }) if button == BUTTON_MIDDLE => {
                self.bluetooth_toggle();
            }
            (
                Target::Volume
                | Target::Network
                | Target::Battery
                | Target::Brightness
                | Target::Bluetooth
                | Target::Session,
                PointerEvent::Click { button, .. },
            ) if button == BUTTON_LEFT => {
                if let Some(pane) = quick_pane(target) {
                    self.toggle_pane(host, Some((surface, target)), pane);
                }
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
        self.popup_hold = true;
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
        self.popup_hold = true;
        if button == BUTTON_RIGHT || (button == BUTTON_LEFT && item.is_menu) {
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
            tray::activate(&c, &item.id, method, bar::logical(b.x0), bar::logical(b.y1));
        }
    }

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

    fn run_command(&self, command: &str) {
        match rot_desktop::split_exec(command) {
            Some(argv) if !argv.is_empty() => {
                crate::wmlink::background("launch", move || {
                    rot_desktop::launch::launch(&argv, None)
                });
            }
            _ => eprintln!("rot-shell: {command:?} is not a command"),
        }
    }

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

    fn scroll(&mut self, host: &mut Host<'_>, surface: SurfaceId, target: Target, notches: f64) {
        self.scroll_acc += notches;
        let steps = self.scroll_acc.trunc();
        if steps == 0.0 {
            return;
        }
        self.scroll_acc -= steps;
        let dir = if steps > 0.0 { 1 } else { -1 };
        for _ in 0..steps.abs().min(MAX_SCROLL_STEPS) as usize {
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
                Target::Brightness => self.command(
                    host,
                    Command::Brightness(if dir > 0 { Dim::Down } else { Dim::Up }),
                ),
                _ => return,
            }
        }
    }

    fn volume(&mut self, a: VolumeAction) {
        let v = &self.model.cfg.volume;
        let args = sys::volume_args(a, v.step, v.max);
        sys::run_wpctl(args, self.volume.clone());
    }

    fn clicked(&mut self, host: &mut Host<'_>, surface: SurfaceId, w: WidgetId) {
        if self.menu.as_ref().is_some_and(|m| m.surface == surface) {
            self.menu_clicked(host, w);
        } else if self.history.as_ref().is_some_and(|h| h.surface == surface) {
            self.history_clicked(host, w);
        } else if let Some(n) = self.notes.as_ref().filter(|n| n.surface == surface) {
            let Some((id, key)) = n.notes.action_of(w).map(|(id, k)| (id, k.to_string())) else {
                return;
            };
            if let Some(c) = &self.dbus {
                notifyd::action(c, id, &key);
            }
            self.dismiss(id, REASON_DISMISSED);
        } else if let Some(b) = self.bar_of(surface) {
            let key = b.key.clone();
            if let (Some(index), Some(key), Some(p)) =
                (b.bar.tag_of(w), key.as_deref(), &self.proto)
            {
                p.activate(key, index);
            } else if let (Some(windows), Some(key), Some(p)) =
                (b.bar.task_windows(w), key.as_deref(), &self.proto)
            {
                p.task_click(key, windows, host.wire().seat().as_ref());
            }
        }
    }
}

impl Shell {
    fn command(&mut self, host: &mut Host<'_>, c: Command) {
        match c {
            Command::Dnd => {
                let on = self.dnd.load(Ordering::SeqCst);
                self.model.queue.set_dnd(on);
                if on {
                    self.close_toasts(true);
                }
                self.bars_dirty = true;
                self.history_dirty = true;
            }
            Command::Volume(a) => self.volume(a),
            Command::Brightness(d) => self.dim(d),
            Command::Media(c) => self.media(c),
            Command::History(History::Toggle) => self.toggle_history(host, None),
            Command::History(History::Clear) => self.clear_history(),
            Command::Session => self.toggle_pane(host, None, Pane::Session),
            Command::Bindings => self.toggle_sheet(host),
            Command::MicMute => {
                let Some(w) = self.waker.clone() else { return };
                crate::wmlink::background("microphone", move || {
                    w.send(Msg::Mic(rot_desktop::audio::toggle_mute(
                        rot_desktop::audio::DEFAULT_SOURCE,
                    )));
                    Ok::<(), String>(())
                });
            }
        }
    }

    fn dim(&mut self, d: Dim) {
        let (Some(b), Some(c)) = (self.model.brightness.clone(), self.system.clone()) else {
            return;
        };
        let cfg = &self.model.cfg.brightness;
        let step = i32::from(cfg.step);
        let value = match d {
            Dim::Up => b.target(step, cfg.floor),
            Dim::Down => b.target(-step, cfg.floor),
            Dim::Set(p) => b.value_at(p.max(cfg.floor)).max(1),
        };
        sys::set_brightness(&c, &b, value, self.brightness.clone());
    }

    fn media(&self, what: sys::Control) {
        if let (Some(t), Some(c)) = (&self.model.media, &self.dbus) {
            rot_desktop::mpris::control(c, sys::PROGRAM, &t.bus, what);
        }
    }

    fn media_click(&self, button: u32) {
        match button {
            BUTTON_LEFT => self.media(sys::Control::PlayPause),
            BUTTON_MIDDLE => self.media(sys::Control::Next),
            BUTTON_RIGHT => self.media(sys::Control::Previous),
            _ => {}
        }
    }

    fn bluetooth_toggle(&self) {
        if let Some(a) = self
            .model
            .bluetooth
            .as_ref()
            .and_then(|s| s.adapter.as_ref())
        {
            self.bluetooth_power(a.path.clone(), !a.powered);
        }
    }

    fn bluetooth_power(&self, adapter: String, on: bool) {
        self.bus_act(true, "Bluetooth", move |c| async move {
            rot_desktop::bluez::set_power(&c, &adapter, on).await
        });
    }

    fn stop_capture(&self) {
        if !self.model.capturing.others().contains(&CAPTURE_PROGRAM) {
            return;
        }
        crate::wmlink::background("stop recording", || {
            rot_sys::process::Cmd::tool(CAPTURE_PROGRAM)?
                .arg("stop")
                .run_checked(&rot_sys::cancel::CancelToken::new(), CAPTURE_PROGRAM)
                .map(|_| ())
        });
    }

    fn keyboard_click(&self, button: u32) {
        let step = match button {
            BUTTON_LEFT => "next",
            BUTTON_RIGHT => "prev",
            _ => return,
        };
        let request = format!("keyboard_layout {step}");
        crate::wmlink::background("keyboard layout", move || {
            rot_desktop::wm::action(&request).map(|_| ())
        });
    }

    fn toggle_dnd(&mut self, host: &mut Host<'_>) {
        let now = !self.dnd.load(Ordering::SeqCst);
        self.dnd.store(now, Ordering::SeqCst);
        self.command(host, Command::Dnd);
    }

    fn clear_history(&mut self) {
        self.close_toasts(false);
        if self.model.queue.clear_history() {
            self.history_dirty = true;
            self.bars_dirty = true;
        }
    }

    fn bell_click(&mut self, host: &mut Host<'_>, surface: SurfaceId, button: u32) {
        match button {
            BUTTON_LEFT => {
                self.popup_hold = self.history.is_none();
                let output = host.output_of(surface);
                self.toggle_history(host, output);
            }
            BUTTON_MIDDLE => self.toggle_dnd(host),
            _ => {}
        }
    }

    fn close_task(&mut self, host: &mut Host<'_>, surface: SurfaceId, x: f32, y: f32) {
        let Some(key) = self.bar_of(surface).and_then(|b| b.key.clone()) else {
            return;
        };
        let Some(ui) = host.ui(surface) else { return };
        let index = self.bar_of(surface).and_then(|b| b.bar.lead_at(ui, x, y));
        if let (Some(i), Some(p)) = (index, &self.proto) {
            p.close_window(&key, i);
        }
    }

    fn apply_bar_spec(&mut self, host: &mut Host<'_>) {
        let spec = self.bar_spec();
        for b in &self.bars {
            host.set_layer(b.surface, spec.clone());
        }
    }

    fn bus_uses(&self) -> bus::Uses {
        bus::Uses {
            battery: self.model.uses(Module::Battery),
            network: self.model.uses(Module::Network) || self.model.cfg.network.captive_portal,
            bluetooth: self.model.uses(Module::Bluetooth),
            volume: self.model.uses(Module::Volume),
            tray: self.model.uses(Module::Tray),
        }
    }

    fn bar_entered(&mut self, host: &mut Host<'_>) {
        self.bar_hover = true;
        self.popup_hold = false;
        self.autohide_gen += 1;
        if self.model.cfg.bar.autohide && !self.bar_shown {
            self.bar_shown = true;
            self.apply_bar_spec(host);
        }
    }

    fn bar_left(&mut self) {
        self.bar_hover = false;
        let cfg = &self.model.cfg.bar;
        if !cfg.autohide || !self.bar_shown || self.popup_hold {
            return;
        }
        self.autohide_gen += 1;
        if let Some(w) = &self.waker {
            let delay = Duration::from_millis(u64::from(cfg.autohide_delay));
            w.send_after(delay, Msg::Autohide(self.autohide_gen));
        }
    }

    fn wm_event(&mut self, host: &mut Host<'_>, ev: WmEvent) {
        match ev {
            WmEvent::Menu(Some(m)) => self.open_menu(host, &m),
            WmEvent::Menu(None) => self.close_popups(host),
            WmEvent::Switcher(Some(s)) => self.show_switcher(host, &s),
            WmEvent::Switcher(None) => self.close_switcher(host),
            WmEvent::Keyboard(k) => {
                self.model.keyboard = k;
                self.bars_dirty = true;
            }
            WmEvent::Capture(c) => {
                self.model.capturing = c;
                self.bars_dirty = true;
            }
        }
    }

    fn toggle_sheet(&mut self, host: &mut Host<'_>) {
        let open = self.sheet.is_some();
        self.close_popups(host);
        if open {
            return;
        }
        let Some(w) = self.waker.clone() else { return };
        crate::wmlink::background("key bindings", move || {
            w.send(Msg::Bindings(cheatsheet::fetch()));
            Ok::<(), String>(())
        });
    }

    fn open_sheet(&mut self, host: &mut Host<'_>, list: Vec<cheatsheet::Shortcut>) {
        self.close_popups(host);
        let mut ui = Ui::new(&self.tokens);
        let parts = Sheet::build(&mut ui, list);
        let spec = WindowSpec::layer("Rot keyboard shortcuts", cheatsheet::layer(&self.metrics()));
        match host.open(spec, None, ui) {
            Ok(surface) => self.sheet = Some(Sheet::new(surface, parts)),
            Err(e) => eprintln!("rot-shell: cannot show the key bindings: {e:#}"),
        }
    }

    fn toggle_pane(&mut self, host: &mut Host<'_>, under: Option<(SurfaceId, Target)>, pane: Pane) {
        let same = self.popover.as_ref().is_some_and(|p| p.pane() == pane);
        self.close_popups(host);
        if !same {
            self.open_pane(host, under, pane);
        }
    }

    fn open_pane(&mut self, host: &mut Host<'_>, under: Option<(SurfaceId, Target)>, pane: Pane) {
        let m = self.metrics();
        let edge = under
            .and_then(|(surface, target)| {
                let (_, area) = self.area_bounds(host, surface, target)?;
                let ui = host.ui(surface)?;
                let width = ui.bounds(ui.root())?.x1;
                Some(Edge::under(area, width))
            })
            .unwrap_or(Edge::Right(0));
        let output = under.and_then(|(s, _)| host.output_of(s));
        let max_h = output
            .and_then(|o| host.output(o))
            .and_then(|o| o.logical_size)
            .and_then(|(_, h)| u32::try_from(h).ok())
            .unwrap_or(u32::MAX);
        let spec = crate::popover::spec_for(
            &m,
            bar::height(&m),
            self.model.cfg.bar.position == Position::Bottom,
            edge,
            max_h,
        );
        self.quick_problem = None;
        self.model.detail = Detail {
            charge_limit: (pane == Pane::Power)
                .then(rot_core::charge::current)
                .flatten(),
            ..Detail::default()
        };
        let cx = quick_cx(&self.model, &self.protos, self.quick_problem.as_deref());
        let (ui, view) = Popover::build(&self.tokens, pane, &cx);
        match host.open(WindowSpec::layer("Rot quick settings", spec), output, ui) {
            Ok(surface) => {
                self.popup_hold = true;
                self.popover = Some(Popover { surface, view });
            }
            Err(e) => eprintln!("rot-shell: cannot show quick settings: {e:#}"),
        }
        self.feeds();
    }

    fn feeds(&mut self) {
        let pane = self.popover.as_ref().map(Popover::pane);
        if pane == self.fed {
            return;
        }
        self.fed = pane;
        let Some(bus) = &self.bus else { return };
        bus.set_detail(match pane {
            Some(Pane::Network) => Some(sys::Feed::Network),
            Some(Pane::Power) => Some(sys::Feed::Power),
            _ => None,
        });
        let sound = (pane == Some(Pane::Sound))
            .then(|| self.waker.clone().map(sys::sound_reader))
            .flatten();
        bus.set_sound(sound);
        if pane == Some(Pane::Network) {
            self.bus_act(true, "Wi-Fi scan", |c| async move {
                rot_desktop::nm::wifi_scan(&c).await
            });
        }
    }

    fn sync_popover(&mut self, host: &mut Host<'_>) {
        let Shell {
            popover,
            model,
            protos,
            quick_problem,
            ..
        } = self;
        let Some(p) = popover else { return };
        let cx = quick_cx(model, protos, quick_problem.as_deref());
        if let Some(ui) = host.ui(p.surface) {
            p.view.sync(ui, &cx);
        }
    }

    fn popover_event(&mut self, host: &mut Host<'_>, e: &Event) {
        if matches!(e, Event::Cancel) {
            self.close_popups(host);
            return;
        }
        let Shell {
            popover,
            model,
            protos,
            quick_problem,
            ..
        } = self;
        let Some(p) = popover else { return };
        let Some(ui) = host.ui(p.surface) else { return };
        let cx = quick_cx(model, protos, quick_problem.as_deref());
        if let Some(act) = p.view.event(ui, &cx, e) {
            self.quick_problem = None;
            self.act(host, act);
        }
    }

    fn bus_act<F>(&self, system: bool, name: &'static str, f: impl FnOnce(zbus::Connection) -> F)
    where
        F: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        let conn = if system { &self.system } else { &self.dbus };
        let (Some(conn), Some(w)) = (conn.clone(), self.waker.clone()) else {
            return;
        };
        let job = f(conn.clone());
        rot_desktop::abus::detach(&conn, sys::PROGRAM, name, async move {
            if let Err(e) = job.await {
                w.send(Msg::QuickProblem(format!("{name}: {e}")));
            }
            Ok(())
        });
    }

    fn mixer(&mut self) -> Option<&quick::Mixer> {
        if self.mixer.is_none() {
            self.mixer = self.waker.clone().and_then(quick::Mixer::spawn);
        }
        self.mixer.as_ref()
    }

    fn act(&mut self, host: &mut Host<'_>, act: Act) {
        use rot_desktop::{bluez, nm, power};
        match act {
            Act::Leave(what) => {
                self.close_popups(host);
                crate::wmlink::background("session", move || {
                    what.run().inspect_err(|e| {
                        let summary = format!("{} did not happen", what.label());
                        if let Err(n) = rot_desktop::notify::send("Rot", &summary, &e.to_string()) {
                            eprintln!("rot-shell: cannot show a notification: {n:#}");
                        }
                    })
                });
            }
            Act::CheckLeave(what) => {
                let Some(w) = self.waker.clone() else { return };
                crate::wmlink::background("session check", move || {
                    w.send(Msg::Blockers(what, what.blockers()));
                    Ok::<(), String>(())
                });
            }
            Act::Settings(page) => {
                self.close_popups(host);
                crate::wmlink::background("settings", move || {
                    rot_desktop::launch::launch(
                        &["rot-settings".to_string(), page.to_string()],
                        None,
                    )
                });
            }
            Act::Airplane(on) => {
                self.bus_act(true, "airplane mode", move |c| async move {
                    nm::set_airplane(&c, on).await
                });
            }
            Act::Wifi(on) => {
                self.bus_act(
                    true,
                    "Wi-Fi",
                    move |c| async move { nm::set_wifi(&c, on).await },
                );
            }
            Act::JoinInSettings(ssid) => {
                self.close_popups(host);
                crate::wmlink::background("settings", move || {
                    rot_desktop::launch::launch(
                        &["rot-settings".to_string(), "--join".to_string(), ssid],
                        None,
                    )
                });
            }
            Act::WifiConnect { ap, secret } => {
                self.bus_act(true, "Wi-Fi", move |c| async move {
                    let credential = secret
                        .as_ref()
                        .map_or(nm::Credential::None, nm::Credential::Password);
                    nm::wifi_join(
                        &c,
                        &nm::Join {
                            device: &ap.device,
                            ap: Some(&ap.path),
                            ssid: &ap.ssid,
                            security: ap.security,
                            hidden: false,
                            all_users: false,
                            credential,
                        },
                    )
                    .await
                });
            }
            Act::WifiDisconnect { device } => {
                self.bus_act(true, "Wi-Fi", move |c| async move {
                    nm::wifi_disconnect(&c, &device).await
                });
            }
            Act::Vpn { uuid, on } => {
                self.bus_act(true, "VPN", move |c| async move {
                    if on {
                        nm::vpn_connect(&c, &uuid).await
                    } else {
                        nm::vpn_disconnect(&c, &uuid).await
                    }
                });
            }
            Act::Profile(name) => {
                self.bus_act(true, "power mode", move |c| async move {
                    power::set_profile(&c, &name).await
                });
            }
            Act::Brightness(p) => self.dim(Dim::Set(p)),
            Act::Volume { id, percent } => {
                if let Some(m) = self.mixer() {
                    m.volume(id, percent);
                }
            }
            Act::Mute { id, on } => {
                if let Some(m) = self.mixer() {
                    m.mute(id, on);
                }
            }
            Act::DefaultSink(id) => {
                if let Some(m) = self.mixer() {
                    m.default_sink(id);
                }
            }
            Act::BtPower { adapter, on } => self.bluetooth_power(adapter, on),
            Act::BtLink { device, on } => {
                self.bus_act(true, "Bluetooth", move |c| async move {
                    if on {
                        bluez::connect(&c, &device).await
                    } else {
                        bluez::disconnect(&c, &device).await
                    }
                });
            }
        }
    }

    fn close_popups(&mut self, host: &mut Host<'_>) {
        if let Some(m) = self.menu.take() {
            host.close(m.surface);
        }
        if let Some(p) = self.popover.take() {
            host.close(p.surface);
        }
        if let Some(s) = self.sheet.take() {
            host.close(s.surface);
        }
        self.feeds();
        if let Some(h) = self.history.take() {
            host.close(h.surface);
        }
    }

    fn output_named(host: &Host<'_>, name: &str) -> Option<OutputInfo> {
        host.outputs()
            .iter()
            .find(|o| o.name.as_deref() == Some(name))
            .cloned()
    }

    fn open_menu(&mut self, host: &mut Host<'_>, m: &MenuOpen) {
        self.close_popups(host);
        let mt = self.metrics();
        let info = Self::output_named(host, &m.output);
        let mut ui = Ui::new(&self.tokens);
        let items = overlay::build_menu(&mut ui, m);
        let (_, height) = ui.preferred_size(Some(mt.search_w));
        let (ow, oh) = info
            .as_ref()
            .and_then(|o| o.logical_size)
            .unwrap_or((i32::MAX, i32::MAX));
        let spot = MenuSpot {
            x: (rot_ui::geom::px(m.x, 1.0)).clamp(0, (ow - bar::logical(mt.search_w)).max(0)),
            y: (rot_ui::geom::px(m.y, 1.0)).clamp(0, (oh - bar::logical(height.ceil())).max(0)),
        };
        let spec = WindowSpec::layer("Rot window menu", overlay::menu_spec(&mt, &spot));
        match host.open(spec, info.map(|o| o.id), ui) {
            Ok(surface) => {
                self.menu = Some(MenuSurface {
                    surface,
                    window: m.window.id,
                    items,
                });
            }
            Err(e) => eprintln!("rot-shell: cannot show the window menu: {e:#}"),
        }
    }

    fn menu_clicked(&mut self, host: &mut Host<'_>, w: WidgetId) {
        let Some(m) = self.menu.take_if(|m| m.items.iter().any(|(i, _)| *i == w)) else {
            return;
        };
        host.close(m.surface);
        let Some((_, action)) = m.items.iter().find(|(i, _)| *i == w) else {
            return;
        };
        let request = format!("window {} {action}", m.window);
        crate::wmlink::background("window menu", move || {
            rot_desktop::wm::action(&request).map(|_| ())
        });
    }

    fn show_switcher(&mut self, host: &mut Host<'_>, s: &Switch) {
        self.switch = Some(s.clone());
        if let Some(surface) = self.switcher {
            if let Some(ui) = host.ui(surface) {
                overlay::build_switcher(ui, s, &mut self.icons, &self.thumbs);
            }
            return;
        }
        let output = s
            .output
            .as_deref()
            .and_then(|n| Self::output_named(host, n))
            .map(|o| o.id);
        let mut ui = Ui::new(&self.tokens);
        overlay::build_switcher(&mut ui, s, &mut self.icons, &self.thumbs);
        let spec = WindowSpec::layer(
            "Rot window switcher",
            overlay::switcher_spec(&self.metrics(), &self.model.cfg.switcher),
        );
        match host.open(spec, output, ui) {
            Ok(surface) => {
                self.switcher = Some(surface);
                self.request_previews(host, s, output);
            }
            Err(e) => eprintln!("rot-shell: cannot show the window switcher: {e:#}"),
        }
    }

    fn request_previews(&self, host: &Host<'_>, s: &Switch, output: Option<OutputId>) {
        let Some(p) = self
            .proto
            .as_ref()
            .filter(|_| self.model.cfg.switcher.previews)
        else {
            return;
        };
        let scale = output
            .and_then(|o| host.output(o))
            .map_or(1, |o| o.scale.max(1));
        let side = (overlay::preview_box(&self.metrics()) * scale as f32).ceil() as u32;
        let jobs = s
            .windows
            .iter()
            .filter(|w| !w.identifier.is_empty())
            .map(|w| Job {
                window: w.id,
                identifier: w.identifier.clone(),
            })
            .collect();
        p.previews.request(jobs, side);
    }

    fn thumb(&mut self, host: &mut Host<'_>, window: u64, image: rot_ui::Image) {
        let (Some(surface), Some(s)) = (self.switcher, self.switch.as_ref()) else {
            return;
        };
        self.thumbs.insert(window, image);
        if let Some(ui) = host.ui(surface) {
            overlay::build_switcher(ui, s, &mut self.icons, &self.thumbs);
        }
    }

    fn close_switcher(&mut self, host: &mut Host<'_>) {
        if let Some(p) = &self.proto {
            p.previews.close();
        }
        self.thumbs = HashMap::new();
        self.switch = None;
        if let Some(surface) = self.switcher.take() {
            host.close(surface);
        }
    }

    fn show_osd(&mut self, host: &mut Host<'_>, text: &str, fraction: f32, muted: bool) {
        if let Some(o) = &self.osd {
            if let Some(ui) = host.ui(o.surface) {
                overlay::set_osd(ui, &o.ids, text, fraction, muted);
            }
        } else {
            let mut ui = Ui::new(&self.tokens);
            let ids = overlay::build_osd(&mut ui);
            overlay::set_osd(&mut ui, &ids, text, fraction, muted);
            let spec = WindowSpec::layer("Rot OSD", overlay::osd_spec(&self.metrics()));
            match host.open(spec, None, ui) {
                Ok(surface) => self.osd = Some(OsdSurface { surface, ids }),
                Err(e) => {
                    eprintln!("rot-shell: cannot show the on-screen display: {e:#}");
                    return;
                }
            }
        }
        self.osd_gen += 1;
        if let Some(w) = &self.waker {
            let delay = Duration::from_millis(u64::from(self.model.cfg.osd.timeout));
            w.send_after(delay, Msg::OsdHide(self.osd_gen));
        }
    }

    fn toggle_history(&mut self, host: &mut Host<'_>, output: Option<OutputId>) {
        let open = self.history.is_some();
        self.close_popups(host);
        if open {
            return;
        }
        self.close_toasts(true);
        let mut ui = Ui::new(&self.tokens);
        let cfg = &self.model.cfg;
        let ids = overlay::build_history(&mut ui, &self.model.queue, &cfg.notifications);
        let m = self.metrics();
        let spec = overlay::history_spec(
            &m,
            &cfg.notifications,
            bar::height(&m),
            cfg.bar.position == Position::Bottom,
        );
        match host.open(
            WindowSpec::layer("Rot notification centre", spec),
            output,
            ui,
        ) {
            Ok(surface) => self.history = Some(HistorySurface { surface, ids }),
            Err(e) => eprintln!("rot-shell: cannot show the notification centre: {e:#}"),
        }
    }

    fn sync_history(&mut self, host: &mut Host<'_>) {
        if !std::mem::take(&mut self.history_dirty) {
            return;
        }
        let Some(h) = &mut self.history else { return };
        if let Some(ui) = host.ui(h.surface) {
            h.ids = overlay::build_history(ui, &self.model.queue, &self.model.cfg.notifications);
        }
    }

    fn toggle_mute(&mut self, id: u32) {
        let Some(app) = self
            .model
            .queue
            .history()
            .iter()
            .find(|n| n.id == id)
            .map(|n| n.app.clone())
        else {
            return;
        };
        let mut muted = self.model.cfg.notifications.muted.clone();
        if muted.contains(&app) {
            muted.retain(|m| *m != app);
        } else {
            muted.push(app);
        }
        let list = muted.into_iter().map(toml::Value::String).collect();
        if let Err(e) = self
            .component
            .set_value("notifications.muted", toml::Value::Array(list))
        {
            eprintln!("rot-shell: muted apps not saved: {e:#}");
        }
    }

    fn history_clicked(&mut self, host: &mut Host<'_>, w: WidgetId) {
        let Some(h) = &self.history else { return };
        if w == h.ids.dnd {
            self.toggle_dnd(host);
        } else if w == h.ids.clear {
            self.clear_history();
        }
    }
}

impl MultiApp for Shell {
    fn start(&mut self, host: &mut Host<'_>, waker: Waker) {
        let (bus, brightness) = bus::start(waker.clone(), self.bus_uses());
        self.volume = bus.volume();
        self.bus = Some(bus);
        self.brightness = Some(brightness);
        wmlink::start(waker.clone());
        let (tags, title) = (
            self.model.uses(Module::Tags),
            self.model.uses(Module::Title) || self.model.uses(Module::Taskbar),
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

        if let Some(p) = &self.proto {
            p.outputs_changed(host.wire().output_keys());
        }
        self.settle(host);
    }

    fn event(&mut self, host: &mut Host<'_>, surface: SurfaceId, e: Event) {
        if self.polkit.owns(surface) {
            self.polkit_ui_event(host, &e);
            return;
        }
        if self.popover.as_ref().is_some_and(|p| p.surface == surface) {
            self.popover_event(host, &e);
            self.settle(host);
            return;
        }
        if let Some(s) = self.sheet.as_ref().filter(|s| s.surface == surface) {
            if matches!(e, Event::Cancel) {
                self.close_popups(host);
            } else if let Some(ui) = host.ui(surface) {
                s.event(ui, &e);
            }
            return;
        }
        match e {
            Event::Clicked(w) => self.clicked(host, surface, w),
            Event::Pointer(_, tag, ev) => self.pointer(host, surface, tag, ev),
            Event::Command(c) => self.menu_chosen(&c),
            Event::Cancel => self.close_popups(host),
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

    fn config_changed(&mut self, host: &mut Host<'_>, texts: rot_core::config::LayerTexts) {
        if !self.component.owns(&texts) {
            return;
        }
        let loaded = self.component.reload::<Config>(&texts);
        let mut cfg = loaded.value;
        let mut notes: Vec<String> = loaded.problems.iter().map(ToString::to_string).collect();
        notes.extend(cfg.reconcile());
        report(&notes);
        let relayout = cfg.bar != self.model.cfg.bar;
        if cfg.bar.autohide != self.model.cfg.bar.autohide {
            self.bar_shown = !cfg.bar.autohide;
        }
        self.model.apply(cfg);
        let uses = self.bus_uses();
        if let Some(bus) = &mut self.bus {
            bus.set_uses(uses);
            self.volume = bus.volume();
        }
        if self.model.uses(Module::Clock) {
            self.tick_clock();
        }
        if relayout {
            let old: Vec<SurfaceId> = self.bars.drain(..).map(|b| b.surface).collect();
            for s in old {
                host.close(s);
            }
            for info in host.outputs().to_vec() {
                self.open_bar(host, &info);
            }
        }
        self.bars_dirty = true;
        self.notes_dirty = true;
        self.settle(host);
    }

    fn surface_closed(&mut self, host: &mut Host<'_>, surface: SurfaceId) {
        if let Some(w) = self.waker.clone() {
            let cx = polkit_ui::Context {
                tokens: &self.tokens,
                waker: &w,
            };
            self.polkit.closed(host, &cx, surface);
        }
        self.bars.retain(|b| b.surface != surface);
        if self.menu.as_ref().is_some_and(|m| m.surface == surface) {
            self.menu = None;
        }
        if self.popover.as_ref().is_some_and(|p| p.surface == surface) {
            self.popover = None;
            self.feeds();
        }
        if self.sheet.as_ref().is_some_and(|s| s.surface == surface) {
            self.sheet = None;
        }
        if self.history.as_ref().is_some_and(|h| h.surface == surface) {
            self.history = None;
        }
        if self.switcher == Some(surface) {
            self.switcher = None;
            self.switch = None;
            self.thumbs = HashMap::new();
            if let Some(p) = &self.proto {
                p.previews.close();
            }
        }
        if self.osd.as_ref().is_some_and(|o| o.surface == surface) {
            self.osd = None;
        }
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

const SIGN_IN_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

fn sign_in_prompt(uri: String) {
    crate::wmlink::background("captive portal", move || {
        let note = rot_desktop::notify::Notification::new("Network", "Sign in to the network")
            .body("This network needs a sign-in before it gives access to the internet.")
            .icon("network-wireless-no-route-symbolic")
            .action("open", "Sign in");
        let (_, answer) = rot_desktop::notify::show_and_wait(&note, SIGN_IN_WAIT)?;
        match answer.as_deref() {
            Some("open") => rot_desktop::launch::open_uri(&uri),
            _ => Ok(()),
        }
    });
}
