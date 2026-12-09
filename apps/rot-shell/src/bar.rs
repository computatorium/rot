use rot_text::Elide;
use rot_theme::Roles;
use rot_ui::{
    Align, Button, ButtonStyle, Container, Icon, Id, Image, Justify, Label, Layout, LookOverride,
    Metrics, PointerArea, Rgba, Separator, Space, Tone, Track, Ui, WidgetId,
};

use crate::config::{self, Module};
use crate::modules::{self, Level, TagState};
use crate::proto::Protos;
use crate::shell::Model;
use crate::sys::{BatteryState, NetState, VpnState};
use crate::target::Target;
use crate::tray::{self, Item, Status};

pub struct BarData<'a> {
    pub model: &'a Model,
    pub protos: &'a Protos,

    pub output: Option<&'a str>,
}

pub fn logical(v: f32) -> i32 {
    rot_ui::geom::px(v, 1.0)
}

pub fn logical_u32(v: f32) -> u32 {
    u32::try_from(logical(v)).unwrap_or(0)
}

pub fn height(m: &Metrics) -> u32 {
    logical_u32((m.control_h + m.border).ceil())
}

struct Text {
    outer: WidgetId,
    area: Option<Id<PointerArea>>,
    cell: Id<Container>,
    label: Id<Label>,

    fill: Option<(Rgba, Rgba)>,
}

impl Text {
    fn build(ui: &mut Ui, parent: WidgetId, target: Option<Target>, elastic: bool) -> Text {
        let area = target.map(|t| ui.add(parent, PointerArea::new(t.tag()), stretched()));
        let layout = Layout::row()
            .pad_xy(Space::Sm, Space::None)
            .align(Align::Center)
            .shrink(if elastic { 1.0 } else { 0.0 });
        let cell = ui.add(area.map_or(parent, |a| a.id()), Container::new(), layout);
        let mut label = Label::new("");
        if elastic {
            label = label.elide(Elide::End);
        }
        let label = ui.add(cell, label, Layout::default().shrink(1.0));
        Text {
            outer: area.map_or(cell.id(), |a| a.id()),
            area,
            cell,
            label,
            fill: None,
        }
    }

    fn set(&mut self, ui: &mut Ui, colors: &Roles, text: Option<&str>, tone: Tone, level: Level) {
        ui.set_hidden(self.outer, text.is_none());
        let Some(text) = text else { return };
        ui.update(self.label, |l| l.set_text(text));
        ui.update(self.label, |l| l.set_tone(tone));
        let fill = match level {
            Level::Normal => None,
            Level::Warning => Some((colors.warning, colors.warning_text)),
            Level::Critical => Some((colors.urgent, colors.urgent_text)),
        };
        if fill != self.fill {
            let (bg, fg) = fill.unzip();
            ui.set_look(
                self.cell,
                LookOverride {
                    bg: bg.map(Some),
                    ..LookOverride::default()
                },
            );
            ui.set_look(
                self.label,
                LookOverride {
                    fg,
                    ..LookOverride::default()
                },
            );
            self.fill = fill;
        }
    }
}

struct TagButton {
    index: usize,
    name: String,
    id: Id<Button>,
    look: LookOverride,
}

struct Tags {
    area: Id<PointerArea>,
    buttons: Vec<TagButton>,
}

impl Tags {
    fn sync(&mut self, ui: &mut Ui, colors: &Roles, tags: &[modules::Tag]) {
        let same = self.buttons.len() == tags.len()
            && self
                .buttons
                .iter()
                .zip(tags)
                .all(|(b, t)| b.index == t.index && b.name == t.name);
        if !same {
            for b in self.buttons.drain(..) {
                ui.remove(b.id);
            }
            for t in tags {
                let id = ui.add(
                    self.area,
                    Button::new(t.name.clone()).style(ButtonStyle::Compact),
                    Layout::default().shrink(0.0),
                );
                self.buttons.push(TagButton {
                    index: t.index,
                    name: t.name.clone(),
                    id,
                    look: LookOverride::default(),
                });
            }
        }
        for (b, t) in self.buttons.iter_mut().zip(tags) {
            let look = match t.state {
                TagState::Normal => LookOverride::default(),
                TagState::Active => fill(colors.selection, colors.selection_text),
                TagState::Urgent => fill(colors.urgent, colors.urgent_text),
            };
            if look != b.look {
                ui.set_look(b.id, look.clone());
                b.look = look;
            }
        }
    }
}

fn stretched() -> Layout {
    Layout::row().align(Align::Stretch)
}

pub(crate) fn fill(bg: Rgba, fg: Rgba) -> LookOverride {
    LookOverride {
        bg: Some(Some(bg)),
        fg: Some(fg),
        ..LookOverride::default()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Face {
    Named(String),
    Pixmap(Image),

    Letter(char),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TraySpec {
    index: usize,
    id: String,
    tooltip: String,

    frame: Option<Rgba>,
    pub(crate) face: Face,
}

pub(crate) fn tray_spec(index: usize, item: &Item, colors: &Roles, px: u32) -> TraySpec {
    let attention = item.status == Status::NeedsAttention
        && !(item.attention_name.is_empty() && item.attention_pixmaps.is_empty());
    let (name, maps) = if attention {
        (&item.attention_name, &item.attention_pixmaps)
    } else {
        (&item.icon_name, &item.pixmaps)
    };
    let face = if !name.is_empty() {
        Face::Named(name.clone())
    } else if let Some(img) = tray::pick_pixmap(maps, px).and_then(tray::Pixmap::image) {
        Face::Pixmap(img)
    } else {
        Face::Letter(item.title.chars().next().unwrap_or('?'))
    };
    TraySpec {
        index,
        id: item.id.clone(),
        tooltip: item.tooltip.clone(),
        frame: (item.status == Status::NeedsAttention).then_some(colors.urgent),
        face,
    }
}

struct Tray {
    row: Id<Container>,
    specs: Vec<TraySpec>,

    areas: Vec<Id<PointerArea>>,
}

impl Tray {
    fn sync(&mut self, ui: &mut Ui, colors: &Roles, items: &[Item]) {
        let (icon, scale) = (ui.theme().metrics.icon_md, ui.scale());
        let px = u32::try_from(rot_ui::geom::px(icon, scale)).unwrap_or(0);
        let specs: Vec<TraySpec> = items
            .iter()
            .enumerate()
            .filter(|(_, t)| t.status != Status::Passive)
            .map(|(i, t)| tray_spec(i, t, colors, px))
            .collect();
        if specs == self.specs {
            return;
        }
        for child in ui.children(self.row).to_vec() {
            ui.remove(child);
        }
        self.areas.clear();
        for spec in &specs {
            let area = ui.add(
                self.row,
                PointerArea::new(Target::Tray(spec.index).tag()),
                stretched(),
            );
            let cell = ui.add(
                area,
                Container::new(),
                Layout::row()
                    .pad_xy(Space::Xs, Space::None)
                    .align(Align::Center),
            );
            if let Some(border) = spec.frame {
                ui.set_look(
                    cell,
                    LookOverride {
                        edge: Some(rot_ui::Edge::Border),
                        border: Some(border),
                        ..LookOverride::default()
                    },
                );
            }
            let content: WidgetId = match &spec.face {
                Face::Named(n) => ui
                    .add(cell, Icon::named(n.clone(), icon), Layout::default())
                    .id(),
                Face::Pixmap(img) => ui
                    .add(cell, Icon::image(img.clone(), icon), Layout::default())
                    .id(),
                Face::Letter(c) => ui
                    .add(cell, Label::new(c.to_string()), Layout::default())
                    .id(),
            };
            if !spec.tooltip.is_empty() {
                ui.set_tooltip(content, Some(spec.tooltip.clone()));
            }
            self.areas.push(area);
        }
        self.specs = specs;
    }
}

struct TaskButton {
    id: Id<Button>,
    label: String,
    windows: Vec<usize>,
    lead: usize,
    look: LookOverride,
}

struct Tasks {
    area: Id<PointerArea>,
    buttons: Vec<TaskButton>,
}

impl Tasks {
    fn sync(&mut self, ui: &mut Ui, colors: &Roles, groups: &[modules::TaskGroup]) {
        let same = self.buttons.len() == groups.len()
            && self
                .buttons
                .iter()
                .zip(groups)
                .all(|(b, g)| b.label == g.label);
        if !same {
            for b in self.buttons.drain(..) {
                ui.remove(b.id);
            }
            for g in groups {
                let id = ui.add(
                    self.area,
                    Button::new(g.label.clone()).style(ButtonStyle::Compact),
                    Layout::default().shrink(1.0),
                );
                self.buttons.push(TaskButton {
                    id,
                    label: g.label.clone(),
                    windows: Vec::new(),
                    lead: 0,
                    look: LookOverride::default(),
                });
            }
        }
        for (b, g) in self.buttons.iter_mut().zip(groups) {
            b.windows.clone_from(&g.windows);
            b.lead = g.lead;
            let look = if g.active && !g.minimized {
                fill(colors.selection, colors.selection_text)
            } else {
                LookOverride::default()
            };
            if look != b.look {
                ui.set_look(b.id, look.clone());
                b.look = look;
            }
        }
    }
}

pub struct Bar {
    tasks: Option<Tasks>,
    launcher: Option<Id<Button>>,
    power: Option<Id<Button>>,
    tags: Option<Tags>,
    title: Option<Text>,
    clock: Option<Text>,
    battery: Option<Text>,
    volume: Option<Text>,
    network: Option<Text>,
    brightness: Option<Text>,
    media: Option<Text>,
    keyboard: Option<Text>,
    bell: Option<Text>,
    tray: Option<Tray>,
    frame: Id<PointerArea>,
}

impl Bar {
    pub fn build(ui: &mut Ui, cfg: &config::Bar) -> Bar {
        let root = ui.root();
        ui.set_layout(root, Layout::column());
        let frame = ui.add(
            root,
            PointerArea::new(Target::Bar.tag()),
            Layout::column().grow(1.0),
        );
        let bottom = cfg.position == config::Position::Bottom;
        if bottom {
            ui.add(frame, Separator::horizontal(), Layout::default());
        }
        let row = ui.add(
            frame,
            Container::new(),
            Layout::grid_cols(&[
                Track::MinMax(0.0, 1.0),
                Track::Auto,
                Track::MinMax(0.0, 1.0),
            ])
            .grow(1.0),
        );
        if !bottom {
            ui.add(frame, Separator::horizontal(), Layout::default());
        }
        let mut bar = Bar {
            tasks: None,
            launcher: None,
            power: None,
            tags: None,
            title: None,
            clock: None,
            battery: None,
            volume: None,
            network: None,
            brightness: None,
            media: None,
            keyboard: None,
            bell: None,
            tray: None,
            frame,
        };
        for (list, justify) in [
            (&cfg.left, Justify::Start),
            (&cfg.center, Justify::Start),
            (&cfg.right, Justify::End),
        ] {
            let group = ui.add(row, Container::new(), stretched().justify(justify));
            for m in list {
                bar.add_module(ui, group.id(), *m);
            }
        }
        bar
    }

    fn add_module(&mut self, ui: &mut Ui, group: WidgetId, m: Module) {
        match m {
            Module::Tags => {
                let area = ui.add(group, PointerArea::new(Target::Tags.tag()), stretched());
                self.tags = Some(Tags {
                    area,
                    buttons: Vec::new(),
                });
            }
            Module::Taskbar => {
                let area = ui.add(group, PointerArea::new(Target::Tasks.tag()), stretched());
                self.tasks = Some(Tasks {
                    area,
                    buttons: Vec::new(),
                });
            }
            Module::Launcher => {
                self.launcher = Some(ui.add(
                    group,
                    Button::new("Apps").style(ButtonStyle::Compact),
                    Layout::default().shrink(0.0),
                ));
            }
            Module::Power => {
                self.power = Some(ui.add(
                    group,
                    Button::new("Power").style(ButtonStyle::Compact),
                    Layout::default().shrink(0.0),
                ));
            }
            Module::Title => self.title = Some(Text::build(ui, group, None, true)),
            Module::Clock => {
                self.clock = Some(Text::build(ui, group, Some(Target::Clock), false));
            }
            Module::Battery => self.battery = Some(Text::build(ui, group, None, false)),
            Module::Volume => {
                self.volume = Some(Text::build(ui, group, Some(Target::Volume), false));
            }
            Module::Network => self.network = Some(Text::build(ui, group, None, false)),
            Module::Brightness => {
                self.brightness = Some(Text::build(ui, group, Some(Target::Brightness), false));
            }
            Module::Media => {
                self.media = Some(Text::build(ui, group, Some(Target::Media), true));
            }
            Module::Keyboard => {
                self.keyboard = Some(Text::build(ui, group, Some(Target::Keyboard), false));
            }
            Module::Notifications => {
                self.bell = Some(Text::build(ui, group, Some(Target::Bell), false));
            }
            Module::Tray => {
                let row = ui.add(group, Container::new(), stretched().gap(Space::Xs));
                self.tray = Some(Tray {
                    row,
                    specs: Vec::new(),
                    areas: Vec::new(),
                });
            }
        }
    }

    pub fn sync(&mut self, ui: &mut Ui, d: &BarData<'_>) {
        let colors = ui.theme().tokens.colors.clone();
        let m = d.model;
        if let Some(tags) = &mut self.tags {
            let ws = d.output.map_or(&[][..], |o| d.protos.tags(o));
            tags.sync(ui, &colors, &modules::tags(ws));
        }
        if let Some(tasks) = &mut self.tasks {
            let wins = d.output.map_or(&[][..], |o| d.protos.windows(o));
            tasks.sync(ui, &colors, &modules::task_groups(wins));
        }
        if let Some(t) = &mut self.title {
            let title = d
                .output
                .and_then(|o| d.protos.title(o))
                .filter(|t| !t.is_empty());
            t.set(ui, &colors, title.as_deref(), Tone::Normal, Level::Normal);
        }
        if let Some(t) = &mut self.clock {
            let text = Some(m.clock_text.as_str()).filter(|t| !t.is_empty());
            t.set(ui, &colors, text, Tone::Normal, Level::Normal);
        }
        if let Some(t) = &mut self.battery {
            let reading = m.battery.as_ref().map(|b| {
                let plus = if b.state == BatteryState::Charging {
                    "+"
                } else {
                    ""
                };
                (
                    format!("bat {}%{plus}", b.percent),
                    modules::battery_level(b, &m.cfg.battery),
                )
            });
            let (text, level) = match &reading {
                Some((t, l)) => (Some(t.as_str()), *l),
                None => (None, Level::Normal),
            };
            t.set(ui, &colors, text, Tone::Normal, level);
        }
        if let Some(t) = &mut self.volume {
            let (text, tone) = match &m.volume {
                Some(v) if v.muted => (Some("vol mute".to_string()), Tone::Muted),
                Some(v) => (Some(format!("vol {}%", v.percent)), Tone::Normal),
                None => (None, Tone::Normal),
            };
            t.set(ui, &colors, text.as_deref(), tone, Level::Normal);
        }
        if let Some(t) = &mut self.network {
            let (link, tone) = match &m.net.link {
                NetState::Unavailable => (None, Tone::Normal),
                NetState::Offline => (Some("offline".to_string()), Tone::Muted),
                NetState::Wired => (Some("wired".to_string()), Tone::Normal),
                NetState::Wifi(s) => (Some(format!("wifi {s}%")), Tone::Normal),
                NetState::Other(n) => (Some(n.clone()), Tone::Normal),
            };
            let text = link.map(|l| match m.net.vpn {
                Some(VpnState::On) => format!("{l} vpn"),
                Some(VpnState::Connecting) => format!("{l} vpn..."),
                _ => l,
            });
            t.set(ui, &colors, text.as_deref(), tone, Level::Normal);
        }
        if let Some(t) = &mut self.brightness {
            let text = m
                .brightness
                .as_ref()
                .map(|b| format!("bright {}%", b.percent()));
            t.set(ui, &colors, text.as_deref(), Tone::Normal, Level::Normal);
        }
        if let Some(t) = &mut self.media {
            let track = m.media.as_ref().map(|tr| {
                let what = match (tr.artist.is_empty(), tr.title.is_empty()) {
                    (_, true) => tr
                        .bus
                        .trim_start_matches(rot_desktop::mpris::PREFIX)
                        .to_string(),
                    (true, false) => tr.title.clone(),
                    (false, false) => format!("{} - {}", tr.artist, tr.title),
                };
                let state = if tr.playing { "play" } else { "pause" };
                (format!("{state} {what}"), tr.playing)
            });
            let tone = if track.as_ref().is_some_and(|(_, playing)| *playing) {
                Tone::Normal
            } else {
                Tone::Muted
            };
            t.set(
                ui,
                &colors,
                track.as_ref().map(|(s, _)| s.as_str()),
                tone,
                Level::Normal,
            );
        }
        if let Some(t) = &mut self.keyboard {
            let code = m
                .keyboard
                .as_ref()
                .and_then(|k| k.layouts.get(k.active))
                .map(String::as_str);
            t.set(ui, &colors, code, Tone::Normal, Level::Normal);
        }
        if let Some(t) = &mut self.bell {
            let held = m.queue.history().len();
            let (text, tone) = if m.queue.dnd() {
                ("dnd".to_string(), Tone::Muted)
            } else if held > 0 {
                (format!("bell {held}"), Tone::Normal)
            } else {
                ("bell".to_string(), Tone::Muted)
            };
            t.set(ui, &colors, Some(&text), tone, Level::Normal);
        }
        if let Some(t) = &mut self.tray {
            t.sync(ui, &colors, &m.tray);
        }
    }

    pub fn lead_at(&self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        self.tasks
            .as_ref()?
            .buttons
            .iter()
            .find(|b| {
                ui.bounds(b.id)
                    .is_some_and(|r| x >= r.x0 && x < r.x1 && y >= r.y0 && y < r.y1)
            })
            .map(|b| b.lead)
    }

    pub fn tag_of(&self, w: WidgetId) -> Option<usize> {
        self.tags
            .as_ref()?
            .buttons
            .iter()
            .find(|b| b.id.id() == w)
            .map(|b| b.index)
    }

    pub fn task_windows(&self, w: WidgetId) -> Option<&[usize]> {
        self.tasks
            .as_ref()?
            .buttons
            .iter()
            .find(|b| b.id.id() == w)
            .map(|b| b.windows.as_slice())
    }

    pub fn is_launcher(&self, w: WidgetId) -> bool {
        self.launcher.is_some_and(|b| b.id() == w)
    }

    pub fn power_button(&self, w: WidgetId) -> Option<WidgetId> {
        self.power.map(|b| b.id()).filter(|b| *b == w)
    }

    pub fn area(&self, t: Target) -> Option<WidgetId> {
        match t {
            Target::Tags => self.tags.as_ref().map(|t| t.area.id()),
            Target::Tasks => self.tasks.as_ref().map(|t| t.area.id()),
            Target::Clock => self.clock.as_ref()?.area.map(|a| a.id()),
            Target::Volume => self.volume.as_ref()?.area.map(|a| a.id()),
            Target::Tray(i) => {
                let tray = self.tray.as_ref()?;
                let k = tray.specs.iter().position(|s| s.index == i)?;
                tray.areas.get(k).map(|a| a.id())
            }
            Target::Brightness => self.brightness.as_ref()?.area.map(|a| a.id()),
            Target::Media => self.media.as_ref()?.area.map(|a| a.id()),
            Target::Keyboard => self.keyboard.as_ref()?.area.map(|a| a.id()),
            Target::Bell => self.bell.as_ref()?.area.map(|a| a.id()),
            Target::Bar => Some(self.frame.id()),
            Target::Card(_) => None,
        }
    }
}
