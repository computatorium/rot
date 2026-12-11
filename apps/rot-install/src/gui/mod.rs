mod build;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use rot_core::config::{LayerTexts, Loaded};
use rot_install::config::{InstallConfig, StorageChoice, User};
use rot_storage::{Ids, Snapshot};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    App, ButtonStyle, Card, CardContent, Event, Key, KeyPress, ListRow, Message, Tone, Ui, Waker,
    WindowSpec, standard,
};
use serde::Deserialize;

use self::build::{Disclosure, PlanView, Widgets};
use crate::engine::{self, Env, Prepared, Progress, Secrets};
use crate::flow::Screen;
use crate::flow::disk::{self, Choices, Group, Target};
use crate::flow::network::{self, Wifi};
use crate::flow::packages::{Model, Row, packages};
use crate::flow::review;
use crate::flow::steps::{self, Status, Steps};
use crate::flow::storage::{self, Form};
use crate::flow::user::{self, Account};

const SCHEMA: &str = include_str!("../../data/install.schema.toml");
const OUTPUT_LINES: usize = 8;
const PROGRESS_FRAME: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Config {
    install: Look,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Look {
    animation: bool,
}

struct Disks {
    snap: Option<Arc<Snapshot>>,
    error: Option<String>,
    groups: Vec<Group>,
}

impl Disks {
    fn read(ids: &Ids) -> Disks {
        let (snap, error) = match engine::snapshot() {
            Ok(s) => (Some(Arc::new(s)), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        Disks {
            groups: disk::groups(snap.as_deref(), ids),
            snap,
            error,
        }
    }
}

struct Probe {
    disks: Option<Disks>,
    model: Model,
}

enum Msg {
    Probe(Box<Probe>),
    Disks(Box<Disks>),
    Net(network::Status),
    Wifi(Result<Vec<Wifi>, String>),
    Joined(Result<(), String>),
    Prepared(u64, Result<Box<(Prepared, Vec<String>)>, String>),
    Progress(Vec<Progress>),
}

pub fn run(env: Env) -> Result<()> {
    let read = standard::Config::<Config>::start(SCHEMA, &[])?;
    rot_ui::check_display()?;
    let env = Arc::new(env);
    let ids = Ids::generate()?;
    rot_ui::run(read, move |ui, loaded, component| {
        let m = ui.theme().metrics;
        let spec = WindowSpec::toplevel(
            "Install Rot",
            "org.rot.Install",
            (m.dialog_wide + m.dialog_normal) as u32,
            m.dialog_wide as u32,
        );
        (spec, Installer::build(ui, env, ids, loaded, component))
    })?;
    Ok(())
}

struct Installer {
    component: Component,
    env: Arc<Env>,
    w: Widgets,
    cfg: InstallConfig,
    waker: Option<Waker>,
    screen: Screen,
    ids: Ids,
    snap: Option<Arc<Snapshot>>,
    picks: Choices,
    kind_cards: Vec<rot_ui::Id<Card>>,
    disk_cards: Vec<rot_ui::Id<Card>>,
    model: Option<Model>,
    groups: Vec<(String, rot_ui::Id<rot_ui::Checkbox>)>,
    choice: Option<StorageChoice>,
    form: Form,
    wifi: Vec<Wifi>,
    pass: Secret,
    root: Secret,
    luks: Secret,
    prepared: Option<Prepared>,
    generation: u64,
    seen: (u64, u64),
    steps: Steps,
    cancel: Option<CancelToken>,
    details: bool,
}

fn initial() -> InstallConfig {
    InstallConfig {
        hostname: "rot".into(),
        user: User {
            name: String::new(),
            full_name: String::new(),
            admin: true,
        },
        locale: "en_US.UTF-8".into(),
        extra_locales: Vec::new(),
        keymap: "us".into(),
        security: Default::default(),
        timezone: "UTC".into(),
        profile: "standard".into(),
        add_groups: BTreeSet::new(),
        remove_groups: BTreeSet::new(),
        exclude_packages: BTreeSet::new(),
        desktop: None,
        multilib: false,
        update_check: true,
        rot_repo: None,
        storage: None,
    }
}

fn text_of(ui: &Ui, id: rot_ui::Id<rot_ui::TextInput>) -> String {
    ui.get(id)
        .map(|t| t.value().to_string())
        .unwrap_or_default()
}

fn secret_of(ui: &Ui, id: rot_ui::Id<rot_ui::TextInput>) -> Secret {
    Secret::new(text_of(ui, id))
}

fn combo_text(ui: &Ui, id: rot_ui::Id<rot_ui::ComboBox>) -> Option<String> {
    ui.get(id).and_then(|c| c.value_text()).map(str::to_string)
}

fn combo_index(ui: &Ui, id: rot_ui::Id<rot_ui::ComboBox>) -> Option<usize> {
    ui.get(id).and_then(|c| c.value())
}

fn checked(ui: &Ui, id: rot_ui::Id<rot_ui::Checkbox>) -> bool {
    ui.get(id).is_some_and(|c| c.value())
}

impl Installer {
    fn build(
        ui: &mut Ui,
        env: Arc<Env>,
        ids: Ids,
        loaded: Loaded<Config>,
        component: Component,
    ) -> Installer {
        let problem = problem_line(&loaded.problems);
        let cfg = initial();
        let w = build::build(ui, &env, &cfg, loaded.value.install.animation);
        let mut app = Installer {
            component,
            env,
            w,
            cfg,
            waker: None,
            screen: Screen::Welcome,
            ids,
            snap: None,
            picks: Choices::default(),
            kind_cards: Vec::new(),
            disk_cards: Vec::new(),
            model: None,
            groups: Vec::new(),
            choice: None,
            form: Form::default(),
            wifi: Vec::new(),
            pass: Secret::default(),
            root: Secret::default(),
            luks: Secret::default(),
            prepared: None,
            generation: 0,
            seen: (0, 0),
            steps: Steps::default(),
            cancel: None,
            details: false,
        };
        let canvas = app.w.canvas;
        ui.update(canvas, |c| {
            c.update(|_| ());
            true
        });
        app.show(ui, Screen::Welcome);
        if let Some(p) = problem {
            app.fail(ui, p);
        }
        app
    }

    fn fail(&mut self, ui: &mut Ui, msg: impl Into<String>) {
        let t = msg.into();
        ui.update(self.w.error, |l| l.set_text(t));
    }

    fn clear_error(&mut self, ui: &mut Ui) {
        ui.update(self.w.error, |l| l.set_text(""));
    }

    fn set_text(&mut self, ui: &mut Ui, id: rot_ui::Id<rot_ui::Label>, t: impl Into<String>) {
        let t = t.into();
        ui.update(id, |l| l.set_text(t));
    }

    fn start_probe(&mut self) {
        let Some(w) = &self.waker else { return };
        let (env, ids, cfg) = (self.env.clone(), self.ids.clone(), self.cfg.clone());
        let _ = w.spawn_job("probe", move || {
            let disks = (!env.firstboot).then(|| Disks::read(&ids));
            let model = Model::new(&env, &cfg, &env.detected());
            Msg::Probe(Box::new(Probe { disks, model }))
        });
    }

    fn read_disks(&mut self) {
        let Some(w) = &self.waker else { return };
        let ids = self.ids.clone();
        let _ = w.spawn_job("disks", move || Msg::Disks(Box::new(Disks::read(&ids))));
    }

    fn disks_read(&mut self, ui: &mut Ui, d: Disks) {
        self.snap = d.snap;
        self.picks = Choices::new(d.groups, self.picks.kind);
        if let Some(e) = d.error {
            self.fail(ui, format!("The disks could not be read: {e}"));
        }
        let focus = match self.screen {
            Screen::Kind => self.enter_kind(ui),
            Screen::Disk => self.enter_disk(ui),
            _ => return,
        };
        ui.set_focus(Some(focus));
    }

    fn probed(&mut self, ui: &mut Ui, p: Probe) {
        if let Some(d) = p.disks {
            self.disks_read(ui, d);
        }
        ui.set_hidden(self.w.welcome.busy, true);
        self.fill_packages(ui, &p.model);
        self.model = Some(p.model);
        self.refresh_packages(ui);
        if self.screen == Screen::Welcome {
            ui.set_disabled(self.w.next, false);
            ui.set_focus(Some(self.w.next.id()));
        }
    }

    fn fill_packages(&mut self, ui: &mut Ui, model: &Model) {
        let env = self.env.clone();
        let profiles: Vec<String> = model
            .profiles
            .iter()
            .map(|id| {
                env.catalog
                    .profile(id)
                    .map_or(id.clone(), |p| p.name.clone())
            })
            .collect();
        let desktops: Vec<String> = model
            .desktops
            .iter()
            .map(|id| {
                env.catalog
                    .desktop(id)
                    .map_or("No desktop".to_string(), |d| d.name.clone())
            })
            .collect();
        let (pc, dc) = (self.w.packages.profile, self.w.packages.desktop);
        let (pi, di) = (model.profile, model.desktop);
        ui.update(pc, |c| {
            let a = c.set_items(profiles);
            let b = c.set_value(Some(pi));
            a | b
        });
        ui.update(dc, |c| {
            let a = c.set_items(desktops);
            let b = c.set_value(Some(di));
            a | b
        });
        let hardware = format!("Detected: {}", model.hardware());
        let label = self.w.packages.hardware;
        self.set_text(ui, label, hardware);
        let container = self.w.packages.groups;
        let mut section = None;
        for r in model.rows(&env) {
            match r {
                Row::Category(name) => {
                    let block = ui.add(
                        container,
                        rot_ui::Container::new(),
                        rot_ui::Layout::column()
                            .align(rot_ui::Align::Stretch)
                            .gap(rot_ui::Space::Sm),
                    );
                    let heading = build::text(ui, block, &name);
                    build::role(ui, heading, rot_ui::TextRole::Strong);
                    section = Some(block);
                }
                Row::Group(id) => {
                    let Some(g) = env.catalog.group(&id).filter(|g| !g.required) else {
                        continue;
                    };
                    let Some(block) = section else { continue };
                    let mut label =
                        format!("{}  ·  {}", g.name, packages(model.group_size(&env, g)));
                    if model.recommended.contains(&id) {
                        label.push_str("  ·  Recommended");
                    }
                    if g.requires_multilib {
                        label.push_str("  ·  Needs 32-bit support");
                    }
                    let row = ui.add(
                        block,
                        rot_ui::Container::new(),
                        rot_ui::Layout::column().gap(rot_ui::Space::Xs),
                    );
                    let c = ui.add(
                        row,
                        rot_ui::Checkbox::new(label, model.is_on(g)),
                        rot_ui::Layout::default(),
                    );
                    build::muted(ui, row, &g.description);
                    self.groups.push((id, c));
                }
                Row::Profile | Row::Desktop | Row::Multilib => {}
            }
        }
        for block in ui.children(container).to_vec() {
            if ui.children(block).len() <= 1 {
                ui.remove(block);
            }
        }
    }

    fn refresh_packages(&mut self, ui: &mut Ui) {
        let Some(m) = &self.model else { return };
        let env = self.env.clone();
        let summary = format!("{} selected", packages(m.count(&env, &self.cfg)));
        let (di, pi, ml) = (m.desktop, m.profile, m.multilib);
        let states: Vec<(rot_ui::Id<rot_ui::Checkbox>, bool)> = self
            .groups
            .iter()
            .filter_map(|(id, c)| Some((*c, m.is_on(env.catalog.group(id)?))))
            .collect();
        let (pc, dc, mc, sm) = (
            self.w.packages.profile,
            self.w.packages.desktop,
            self.w.packages.multilib,
            self.w.packages.summary,
        );
        ui.update(pc, |c| c.set_value(Some(pi)));
        ui.update(dc, |c| c.set_value(Some(di)));
        ui.update(mc, |c| c.set_value(ml));
        for (c, on) in states {
            ui.update(c, |c| c.set_value(on));
        }
        self.set_text(ui, sm, summary);
    }

    fn show(&mut self, ui: &mut Ui, screen: Screen) {
        self.screen = screen;
        self.details = false;
        self.clear_error(ui);
        for (s, id) in self.w.pages.clone() {
            ui.set_hidden(id, s != screen);
        }
        let order = Screen::order(self.env.firstboot);
        let n = order.iter().position(|s| *s == screen).map_or(1, |i| i + 1);
        let step = format!(
            "Step {n} of {}{}",
            order.len(),
            if self.env.dry_run {
                "  ·  Dry run"
            } else {
                ""
            }
        );
        let (t, sub, s) = (self.w.title, self.w.subtitle, self.w.step);
        self.set_text(ui, t, screen.title());
        self.set_text(ui, sub, screen.subtitle());
        self.set_text(ui, s, step);
        ui.set_hidden(self.w.head, screen == Screen::Welcome);
        let installing = screen == Screen::Progress && self.steps.done.is_none();
        ui.set_hidden(
            self.w.back,
            matches!(screen, Screen::Welcome | Screen::Progress),
        );
        ui.set_hidden(self.w.quit, installing || screen == Screen::Welcome);
        ui.set_disabled(self.w.next, false);
        let label = match screen {
            Screen::Welcome => "Start",
            Screen::Review => "Install",
            Screen::Progress => "Cancel",
            _ => "Continue",
        };
        let next = self.w.next;
        let style = if screen == Screen::Progress {
            ButtonStyle::Standard
        } else {
            ButtonStyle::Primary
        };
        ui.update(next, |b| {
            let a = b.set_label(label);
            let c = b.set_style(style);
            a | c
        });
        let focus = match screen {
            Screen::Welcome => {
                ui.set_disabled(self.w.next, self.model.is_none());
                self.w.next.id()
            }
            Screen::Locale => self.w.locale.language.id(),
            Screen::Network => {
                self.enter_network();
                self.w.network.list.id()
            }
            Screen::Kind => {
                self.read_disks();
                self.enter_kind(ui)
            }
            Screen::Disk => self.enter_disk(ui),
            Screen::Storage => {
                self.enter_storage(ui);
                self.w.storage.encrypt.id()
            }
            Screen::User => self.w.user.name.id(),
            Screen::Packages => self.w.packages.profile.id(),
            Screen::Review => {
                self.enter_review(ui);
                self.w.back.id()
            }
            Screen::Progress => self.w.next.id(),
        };
        ui.set_focus(Some(focus));
    }

    fn go(&mut self, ui: &mut Ui, delta: i32) {
        if let Some(s) = self.screen.step(self.env.firstboot, delta) {
            self.show(ui, s);
        }
    }

    fn quit(&mut self, ui: &mut Ui) {
        if self.screen == Screen::Progress && self.steps.done.is_none() {
            return;
        }
        ui.quit();
    }

    fn enter_network(&mut self) {
        let Some(w) = &self.waker else { return };
        let _ = w.spawn_job("network", || Msg::Net(network::status()));
        let _ = w.spawn_job("wifi", || {
            Msg::Wifi(network::wifi_list(&CancelToken::new()).map_err(|e| format!("{e:#}")))
        });
    }

    fn net_status(&mut self, ui: &mut Ui, s: network::Status) {
        let text = if s.route {
            "Connected. Rot will download its software over this connection.".to_string()
        } else {
            "Not connected. Wired networks connect by themselves. For Wi-Fi, choose a network below."
                .to_string()
        };
        let id = self.w.network.status;
        self.set_text(ui, id, text);
    }

    fn wifi_list(&mut self, ui: &mut Ui, list: Result<Vec<Wifi>, String>) {
        let list = list.unwrap_or_default();
        let rows: Vec<ListRow> = list
            .iter()
            .map(|n| {
                ListRow::new(n.ssid.clone()).detail(format!(
                    "Signal {}%{}{}",
                    n.signal,
                    if n.secured { "  ·  Secured" } else { "" },
                    if n.active { "  ·  Connected" } else { "" }
                ))
            })
            .collect();
        for id in &self.w.network.wifi {
            ui.set_hidden(*id, list.is_empty());
        }
        self.wifi = list;
        ui.update(self.w.network.list, |l| l.set_rows(rows));
    }

    fn connect(&mut self, ui: &mut Ui) {
        let Some(n) = ui
            .get(self.w.network.list)
            .and_then(|l| l.value())
            .and_then(|i| self.wifi.get(i))
            .cloned()
        else {
            self.fail(ui, "Choose a Wi-Fi network first.");
            return;
        };
        let password = (n.secured && !text_of(ui, self.w.network.password).is_empty())
            .then(|| secret_of(ui, self.w.network.password));
        let Some(w) = &self.waker else { return };
        let ssid = n.ssid;
        let _ = w.spawn_job("wifi-connect", move || {
            Msg::Joined(
                network::wifi_connect(&ssid, password, &CancelToken::new())
                    .map_err(|e| format!("{e:#}")),
            )
        });
        self.clear_error(ui);
        let id = self.w.network.status;
        self.set_text(ui, id, "Connecting…");
    }

    fn rebuild(
        &mut self,
        ui: &mut Ui,
        parent: rot_ui::Id<rot_ui::Container>,
        cards: Vec<CardContent>,
        selected: Option<usize>,
        enabled: &[bool],
    ) -> Vec<rot_ui::Id<Card>> {
        for c in ui.children(parent).to_vec() {
            ui.remove(c);
        }
        cards
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let id = build::card(ui, parent, c);
                ui.update(id, |c| c.set_selected(selected == Some(i)));
                ui.set_disabled(id, !enabled.get(i).copied().unwrap_or(true));
                id
            })
            .collect()
    }

    fn enter_kind(&mut self, ui: &mut Ui) -> rot_ui::WidgetId {
        let cards: Vec<CardContent> = self
            .picks
            .groups
            .iter()
            .map(|g| CardContent {
                title: g.title.into(),
                body: g.note().to_string(),
                quiet: g.quiet,
                ..CardContent::default()
            })
            .collect();
        let enabled: Vec<bool> = self.picks.groups.iter().map(Group::enabled).collect();
        let parent = self.w.kind.cards;
        self.kind_cards = self.rebuild(ui, parent, cards, self.picks.kind, &enabled);
        self.kind_cards
            .get(self.picks.kind.unwrap_or(0))
            .map_or(self.w.next.id(), |c| c.id())
    }

    fn enter_disk(&mut self, ui: &mut Ui) -> rot_ui::WidgetId {
        let cards: Vec<CardContent> = self
            .picks
            .group()
            .map(|g| {
                g.targets
                    .iter()
                    .map(|t| CardContent {
                        title: t.title.clone(),
                        body: t.card_body(),
                        meta: t.path.clone(),
                        usage: (!t.usage.is_empty()).then(|| t.usage.clone()),
                        quiet: false,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let enabled: Vec<bool> = self
            .picks
            .group()
            .map(|g| g.targets.iter().map(Target::enabled).collect())
            .unwrap_or_default();
        let parent = self.w.disk.cards;
        self.disk_cards = self.rebuild(ui, parent, cards, self.picks.disk, &enabled);
        self.disk_detail(ui);
        self.disk_cards
            .get(self.picks.disk.unwrap_or(0))
            .map_or(self.w.next.id(), |c| c.id())
    }

    fn select_card(&mut self, ui: &mut Ui, w: rot_ui::WidgetId) -> bool {
        if let Some(i) = self.kind_cards.iter().position(|c| c.id() == w) {
            self.picks.pick_kind(Some(i));
            for (j, c) in self.kind_cards.iter().enumerate() {
                ui.update(*c, |c| c.set_selected(self.picks.kind == Some(j)));
            }
            return true;
        }
        if let Some(i) = self.disk_cards.iter().position(|c| c.id() == w) {
            self.picks.pick_disk(i);
            for (j, c) in self.disk_cards.iter().enumerate() {
                ui.update(*c, |c| c.set_selected(self.picks.disk == Some(j)));
            }
            self.disk_detail(ui);
            return true;
        }
        false
    }

    fn disk_detail(&mut self, ui: &mut Ui) {
        let (summary, warnings, detail) = match self.picks.target().map(|t| &t.plan) {
            Some(Ok(p)) => (
                p.summary.clone(),
                p.warnings.join("\n"),
                p.detail.join("\n"),
            ),
            _ => Default::default(),
        };
        self.show_plan(ui, self.w.disk.plan, summary, warnings, detail);
    }

    fn show_plan(
        &mut self,
        ui: &mut Ui,
        v: PlanView,
        summary: String,
        warnings: String,
        detail: String,
    ) {
        self.set_text(ui, v.summary, summary);
        ui.set_hidden(v.warning, warnings.is_empty());
        self.set_text(ui, v.warning, warnings);
        ui.set_hidden(v.more.toggle, detail.is_empty());
        self.set_text(ui, v.more.detail, detail);
        self.apply_details(ui, v.more);
    }

    fn apply_details(&mut self, ui: &mut Ui, v: Disclosure) {
        ui.set_hidden(v.scroll, !self.details);
        let label = if self.details {
            "Hide details"
        } else {
            "Details"
        };
        ui.update(v.toggle, |b| b.set_label(label));
    }

    fn apply_advanced(&mut self, ui: &mut Ui) {
        let s = &self.w.storage;
        let (toggle, shown) = (s.advanced, s.advanced_box);
        ui.set_hidden(shown, !self.details);
        let label = if self.details {
            "Hide advanced"
        } else {
            "Advanced"
        };
        ui.update(toggle, |b| b.set_label(label));
    }

    fn toggle_details(&mut self, ui: &mut Ui) {
        self.details = !self.details;
        match self.screen {
            Screen::Storage => self.apply_advanced(ui),
            Screen::Progress => self.apply_steps(ui),
            Screen::Review => self.apply_details(ui, self.w.review.more),
            _ => self.apply_details(ui, self.w.disk.plan.more),
        }
    }

    fn apply_steps(&mut self, ui: &mut Ui) {
        let w = &self.w.progress;
        ui.set_hidden(w.more, !self.details);
        let label = if self.details {
            "Hide details"
        } else {
            "Details"
        };
        ui.update(w.toggle, |b| b.set_label(label));
    }

    fn enter_storage(&mut self, ui: &mut Ui) {
        if let Some(c) = &self.choice {
            self.form.adopt(c);
        }
        let (fs, i) = (self.w.storage.fs, self.form.fs);
        ui.update(fs, |c| c.set_value(Some(i)));
        self.apply_advanced(ui);
        self.fit_size(ui);
        self.storage_changed(ui);
    }

    fn fit_size(&mut self, ui: &mut Ui) {
        let Some(b) = storage::bounds(self.choice.as_ref(), self.snap.as_deref()) else {
            return;
        };
        let auto = checked(ui, self.w.storage.size_auto);
        ui.update(self.w.storage.size, |s| {
            let ranged = s.set_range(b.min, b.max);
            let valued = auto && s.set_value(b.auto);
            ranged || valued
        });
    }

    fn storage_changed(&mut self, ui: &mut Ui) {
        let s = &self.w.storage;
        self.form.fs = combo_index(ui, s.fs).unwrap_or(0);
        self.form.swap = combo_index(ui, s.swap).unwrap_or(0);
        self.form.encrypt = checked(ui, s.encrypt);
        self.form.tpm2 = checked(ui, s.tpm);
        self.form.secure_boot = checked(ui, s.secure_boot);
        let firmware = self.env.facts.firmware;
        let (tpm, secure_boot) = (s.tpm, s.secure_boot);
        ui.set_hidden(tpm, !(self.form.encrypt && firmware.tpm2));
        ui.set_hidden(secure_boot, !firmware.setup_mode);
        let size = s.size;
        self.fit_size(ui);
        let auto = checked(ui, self.w.storage.size_auto);
        let gib = ui.get(size).map_or(1.0, |w| w.value());
        self.form.size = if auto {
            String::new()
        } else {
            format!("{gib:.1}")
        };
        ui.set_disabled(size, auto);
        let s = &self.w.storage;
        let size_rows = s.size_rows.clone();
        let pass_rows = s.pass_rows.clone();
        let show_size = storage::takes_size(self.choice.as_ref());
        for id in size_rows {
            ui.set_hidden(id, !show_size);
        }
        for id in pass_rows {
            ui.set_hidden(id, !self.form.encrypt);
        }
    }

    fn enter_review(&mut self, ui: &mut Ui) {
        self.prepared = None;
        self.generation += 1;
        let generation = self.generation;
        let w = &self.w.review;
        let (status, digest, prompt, confirm, summary) =
            (w.status, w.digest, w.prompt, w.confirm, w.summary);
        let warning = w.warning;
        let more = w.more;
        self.set_text(ui, status, "Preparing the summary…");
        ui.set_hidden(status, false);
        self.set_text(ui, digest, "");
        self.set_text(ui, prompt, "");
        self.set_text(ui, warning, "");
        ui.set_hidden(warning, true);
        for c in ui.children(summary).to_vec() {
            ui.remove(c);
        }
        ui.set_hidden(more.toggle, true);
        self.apply_details(ui, more);
        ui.update(confirm, |t| t.set_value(""));
        ui.set_hidden(confirm, true);
        ui.set_disabled(self.w.next, true);
        let mut cfg = self.cfg.clone();
        cfg.storage = self.choice.clone();
        let (env, snap) = (self.env.clone(), self.snap.clone());
        let Some(w) = &self.waker else { return };
        let _ = w.spawn_job("prepare", move || {
            Msg::Prepared(
                generation,
                engine::prepare(&env, &cfg, snap.as_deref())
                    .and_then(|p| p.review(&env).map(|l| Box::new((p, l))))
                    .map_err(|e| format!("{e:#}")),
            )
        });
    }

    fn prepared(
        &mut self,
        ui: &mut Ui,
        generation: u64,
        r: Result<Box<(Prepared, Vec<String>)>, String>,
    ) {
        if self.screen != Screen::Review || generation != self.generation {
            return;
        }
        let w = &self.w.review;
        let (status, digest, prompt, summary, more, confirm) =
            (w.status, w.digest, w.prompt, w.summary, w.more, w.confirm);
        match r {
            Ok(b) => {
                let (p, lines) = *b;
                let word = p.confirm_word();
                ui.set_hidden(status, true);
                for (label, value) in review::rows(&p) {
                    let row = rot_ui::form_row(ui, summary, rot_ui::FormFill::Label);
                    ui.add(
                        row.label,
                        rot_ui::Label::new(label).tone(Tone::Muted),
                        rot_ui::Layout::default(),
                    );
                    ui.add(
                        row.control,
                        rot_ui::Label::new(value).wrap(true),
                        rot_ui::Layout::default(),
                    );
                }
                let d = if p.digest.is_empty() {
                    String::new()
                } else {
                    format!("Plan digest {}", p.digest)
                };
                self.set_text(ui, digest, d);
                self.set_text(
                    ui,
                    prompt,
                    format!("To begin, type “{word}” below. Nothing has been changed yet."),
                );
                let warnings: Vec<&str> = lines
                    .iter()
                    .filter_map(|l| {
                        l.strip_prefix("CONFIRM: ")
                            .or_else(|| l.strip_prefix("Warning: "))
                    })
                    .collect();
                let wl = self.w.review.warning;
                ui.set_hidden(wl, warnings.is_empty());
                self.set_text(ui, wl, warnings.join("\n"));
                self.set_text(ui, more.detail, lines.join("\n"));
                ui.set_hidden(more.toggle, false);
                ui.set_hidden(confirm, false);
                ui.set_focus(Some(confirm.id()));
                self.prepared = Some(p);
            }
            Err(e) => {
                ui.set_hidden(status, false);
                self.set_text(
                    ui,
                    status,
                    format!("Rot cannot be installed with these choices: {e}"),
                );
                self.set_text(ui, prompt, "Go back and change the choice named above.");
            }
        }
    }

    fn confirm_changed(&mut self, ui: &mut Ui) {
        let ok = self
            .prepared
            .as_ref()
            .is_some_and(|p| review::confirmed(&text_of(ui, self.w.review.confirm), p));
        ui.set_disabled(self.w.next, !ok);
    }

    fn start_install(&mut self, ui: &mut Ui) {
        let typed = text_of(ui, self.w.review.confirm);
        let Some(p) = self
            .prepared
            .clone()
            .filter(|p| review::confirmed(&typed, p))
        else {
            return;
        };
        let secrets = Secrets {
            user: std::mem::take(&mut self.pass),
            root: (!p.cfg.user.admin).then(|| std::mem::take(&mut self.root)),
            luks: p
                .plan
                .as_ref()
                .is_some_and(|pl| pl.luks.is_some())
                .then(|| std::mem::take(&mut self.luks)),
        };
        for id in [
            self.w.user.pass,
            self.w.user.pass2,
            self.w.user.root,
            self.w.user.root2,
            self.w.storage.pass,
            self.w.storage.pass2,
        ] {
            ui.update(id, |t| t.set_value(""));
        }
        self.steps = Steps::default();
        let run = steps::launch(self.env.clone(), p, secrets);
        self.cancel = Some(run.cancel.clone());
        if let Some(w) = self.waker.clone() {
            let rx = run.rx;
            let _ = std::thread::Builder::new()
                .name("install-progress".into())
                .spawn(move || {
                    let mut end = false;
                    while !end {
                        let Ok(first) = rx.recv() else { break };
                        let mut batch = vec![first];
                        let deadline = Instant::now() + PROGRESS_FRAME;
                        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                            match rx.recv_timeout(left) {
                                Ok(p) => batch.push(p),
                                Err(_) => break,
                            }
                        }
                        end = batch.iter().any(|p| matches!(p, Progress::Finished(_)));
                        w.send(Msg::Progress(batch));
                    }
                });
        }
        self.show(ui, Screen::Progress);
    }

    fn progress(&mut self, ui: &mut Ui, batch: Vec<Progress>) {
        for p in batch {
            self.steps.ingest(p);
        }
        let s = &self.steps;
        let (rows_rev, output_rev) = (s.rows_rev, s.output_rev);
        let rows_changed = rows_rev != self.seen.0;
        let output_changed = output_rev != self.seen.1;
        self.seen = (rows_rev, output_rev);
        let rows: Vec<ListRow> = if rows_changed {
            s.rows
                .iter()
                .map(|r| {
                    ListRow::new(r.label.clone()).detail(match r.status {
                        Status::Planned => "Planned",
                        Status::Running => "Running",
                        Status::Ok => "Done",
                        Status::Failed => "Failed",
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        let last = rows.len().checked_sub(1);
        let fraction = if s.done.as_ref().is_some_and(|d| d.is_ok()) {
            1.0
        } else {
            s.fraction()
        };
        let label = s.current().map(|r| r.label.clone()).unwrap_or_default();
        let output = if output_changed {
            let skip = s.output.len().saturating_sub(OUTPUT_LINES);
            Some(
                s.output
                    .iter()
                    .skip(skip)
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        } else {
            None
        };
        let w = &self.w.progress;
        let (bar, current, list, out, log) = (w.bar, w.current, w.steps, w.output, w.log);
        ui.update(bar, |b| {
            let a = b.set_value(fraction);
            let c = b.set_label(label.clone());
            a | c
        });
        if rows_changed {
            ui.update(list, |l| {
                let a = l.set_rows(rows);
                let b = l.set_value(last);
                a | b
            });
        }
        if let Some(output) = output {
            self.set_text(ui, out, output);
        }
        if let Some(done) = self.steps.done.clone() {
            self.cancel = None;
            let ok = done.is_ok();
            let (title, sub) = Screen::outcome(ok, self.env.dry_run);
            let (t, st) = (self.w.title, self.w.subtitle);
            self.set_text(ui, t, title);
            self.set_text(ui, st, sub);
            let (text, tone) = match done {
                Ok(_) => (String::new(), Tone::Normal),
                Err(e) => (e, Tone::Urgent),
            };
            ui.update(current, |l| {
                let a = l.set_text(text);
                let b = l.set_tone(tone);
                a | b
            });
            let note = format!(
                "A log of this installation is saved in {}.",
                self.env.log_path.display()
            );
            self.set_text(ui, log, note);
            ui.set_hidden(log, false);
            if !ok {
                self.details = true;
                self.apply_steps(ui);
            }
            let next = if ok && !self.env.dry_run {
                "Restart"
            } else {
                "Close"
            };
            let nb = self.w.next;
            ui.update(nb, |b| {
                let a = b.set_label(next);
                let c = b.set_style(ButtonStyle::Primary);
                a | c
            });
            ui.set_hidden(self.w.quit, true);
            ui.set_disabled(self.w.next, false);
            ui.set_focus(Some(nb.id()));
        } else {
            self.set_text(ui, current, label);
        }
    }

    fn reboot(&mut self, ui: &mut Ui) {
        let started = Cmd::tool("systemctl").and_then(|c| c.arg("reboot").detach());
        match started {
            Ok(_) => ui.quit(),
            Err(e) => self.fail(ui, format!("Rot could not restart the computer: {e:#}")),
        }
    }

    fn next(&mut self, ui: &mut Ui) {
        self.clear_error(ui);
        match self.screen {
            Screen::Welcome => {
                if self.model.is_some() {
                    self.go(ui, 1);
                }
            }
            Screen::Locale => {
                let l = &self.w.locale;
                match (
                    combo_text(ui, l.language),
                    combo_text(ui, l.keyboard),
                    combo_text(ui, l.zone),
                ) {
                    (Some(a), Some(b), Some(c)) => {
                        let keyboard = self.env.keyboard(&b, true);
                        let (s, u) = (self.w.storage.keyboard, self.w.user.keyboard);
                        self.set_text(ui, s, keyboard.clone());
                        self.set_text(ui, u, keyboard);
                        self.cfg.locale = a;
                        self.cfg.keymap = b;
                        self.cfg.timezone = c;
                        self.go(ui, 1);
                    }
                    _ => self.fail(ui, "Choose a language, keyboard and time zone."),
                }
            }
            Screen::Network => self.go(ui, 1),
            Screen::Kind => {
                if self.picks.group().is_some() {
                    self.go(ui, 1);
                } else {
                    self.fail(ui, "Choose how to install Rot.");
                }
            }
            Screen::Disk => match self.picks.target().map(|t: &Target| t.choice.clone()) {
                Some(c) => {
                    self.choice = Some(c);
                    self.go(ui, 1);
                }
                None => self.fail(ui, "Choose a disk."),
            },
            Screen::Storage => self.next_storage(ui),
            Screen::User => self.next_user(ui),
            Screen::Packages => {
                let Some(m) = &self.model else { return };
                match m.validate(&self.env, &self.cfg) {
                    Ok(cfg) => {
                        self.cfg = cfg;
                        self.go(ui, 1);
                    }
                    Err(e) => self.fail(ui, e),
                }
            }
            Screen::Review => {
                self.start_install(ui);
            }
            Screen::Progress => {
                if self.steps.done.is_none() {
                    if let Some(c) = &self.cancel {
                        c.cancel();
                    }
                    self.fail(ui, "Cancelling. The current step is being stopped…");
                } else if self.steps.done.as_ref().is_some_and(|d| d.is_ok()) && !self.env.dry_run {
                    self.reboot(ui);
                } else {
                    ui.quit();
                }
            }
        }
    }

    fn next_storage(&mut self, ui: &mut Ui) {
        self.storage_changed(ui);
        let c = match self.form.choice(self.choice.as_ref()) {
            Ok(c) => c,
            Err(e) => return self.fail(ui, e),
        };
        let planned = storage::preview(
            Ok(c.clone()),
            &self.ids,
            self.snap.as_deref(),
            &self.cfg.keymap,
        );
        if let Err(e) = planned {
            return self.fail(ui, format!("This choice cannot be used: {e}"));
        }
        if c.encrypt {
            let (a, b) = (
                secret_of(ui, self.w.storage.pass),
                secret_of(ui, self.w.storage.pass2),
            );
            if let Err(e) = storage::check_passphrase(&a, &b) {
                return self.fail(ui, e);
            }
            self.luks = a;
        }
        self.cfg.security = self.form.security(&self.env.facts.firmware);
        self.choice = Some(c);
        self.go(ui, 1);
    }

    fn next_user(&mut self, ui: &mut Ui) {
        let u = &self.w.user;
        let name = text_of(ui, u.name);
        let full = user::full_name(&text_of(ui, u.full), &name);
        let host = text_of(ui, u.host);
        let (pass, pass2) = (secret_of(ui, u.pass), secret_of(ui, u.pass2));
        let (root, root2) = (secret_of(ui, u.root), secret_of(ui, u.root2));
        let admin = checked(ui, u.admin);
        let updates = checked(ui, u.updates);
        let r = user::check(&Account {
            full_name: &full,
            name: &name,
            host: &host,
            pass: &pass,
            pass2: &pass2,
            admin,
            root: &root,
            root2: &root2,
        });
        if let Err(e) = r {
            return self.fail(ui, e);
        }
        self.cfg.user.full_name = full;
        self.cfg.user.name = name;
        self.cfg.user.admin = admin;
        self.cfg.hostname = host;
        self.cfg.update_check = updates;
        self.pass = pass;
        self.root = root;
        self.go(ui, 1);
    }

    fn toggled(&mut self, ui: &mut Ui, w: rot_ui::WidgetId, on: bool) {
        if w == self.w.storage.encrypt.id() || w == self.w.storage.size_auto.id() {
            self.storage_changed(ui);
        } else if w == self.w.user.admin.id() {
            for id in self.w.user.root_rows.clone() {
                ui.set_hidden(id, on);
            }
        } else if w == self.w.packages.multilib.id() {
            if let Some(m) = &mut self.model {
                m.multilib = on;
            }
            self.refresh_packages(ui);
        } else if let Some(id) = self
            .groups
            .iter()
            .find(|(_, c)| c.id() == w)
            .map(|(id, _)| id.clone())
        {
            let env = self.env.clone();
            let Some(m) = &mut self.model else { return };
            let now = env.catalog.group(&id).is_some_and(|g| m.is_on(g));
            if now != on
                && let Err(e) = m.toggle_group(&env, &id)
            {
                self.fail(ui, e);
            }
            self.refresh_packages(ui);
        }
    }

    fn selected(&mut self, ui: &mut Ui, w: rot_ui::WidgetId, i: usize) {
        let env = self.env.clone();
        if w == self.w.storage.fs.id() || w == self.w.storage.swap.id() {
            self.storage_changed(ui);
        } else if w == self.w.packages.profile.id() {
            if let Some(m) = &mut self.model {
                m.set_profile(&env, i);
            }
            self.refresh_packages(ui);
        } else if w == self.w.packages.desktop.id() {
            if let Some(m) = &mut self.model {
                m.desktop = i;
            }
            self.refresh_packages(ui);
        }
    }
}

impl App for Installer {
    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        if !self.component.owns(&texts) {
            return;
        }
        let animate = self
            .component
            .reload::<Config>(&texts)
            .value
            .install
            .animation;
        ui.update(self.w.canvas, |c| {
            c.update(|a| a.set_animate(animate));
            true
        });
    }

    fn start(&mut self, _ui: &mut Ui, waker: Waker) {
        self.waker = Some(waker);
        self.start_probe();
    }

    fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> bool {
        if k.mods.alt && !k.mods.ctrl {
            match k.key {
                Key::Right => {
                    self.next(ui);
                    return true;
                }
                Key::Left if !matches!(self.screen, Screen::Welcome | Screen::Progress) => {
                    self.go(ui, -1);
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let Ok(m) = msg.downcast::<Msg>() else { return };
        match *m {
            Msg::Probe(p) => self.probed(ui, *p),
            Msg::Disks(d) => self.disks_read(ui, *d),
            Msg::Net(s) => self.net_status(ui, s),
            Msg::Wifi(l) => self.wifi_list(ui, l),
            Msg::Joined(r) => {
                if let Err(e) = r {
                    self.fail(ui, e);
                }
                self.enter_network();
            }
            Msg::Prepared(g, r) => self.prepared(ui, g, r),
            Msg::Progress(batch) => self.progress(ui, batch),
        }
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.quit(ui),
            Event::Cancel => {
                if !matches!(self.screen, Screen::Welcome | Screen::Progress) {
                    self.go(ui, -1);
                }
            }
            Event::Clicked(w) => {
                if w == self.w.next.id() {
                    self.next(ui);
                } else if w == self.w.back.id() {
                    self.go(ui, -1);
                } else if w == self.w.quit.id() {
                    self.quit(ui);
                } else if w == self.w.network.connect.id() {
                    self.connect(ui);
                } else if w == self.w.disk.plan.more.toggle.id()
                    || w == self.w.storage.advanced.id()
                    || w == self.w.review.more.toggle.id()
                    || w == self.w.progress.toggle.id()
                {
                    self.toggle_details(ui);
                } else if w == self.w.network.refresh.id() {
                    self.enter_network();
                } else {
                    self.select_card(ui, w);
                }
            }
            Event::Toggled(w, on) => self.toggled(ui, w, on),
            Event::SelectionChanged(w, i) => self.selected(ui, w, i),
            Event::Changed(w) => {
                if w == self.w.review.confirm.id() {
                    self.confirm_changed(ui);
                } else if w == self.w.storage.size.id() {
                    self.storage_changed(ui);
                }
            }
            Event::Submitted(w) => {
                if w == self.w.review.confirm.id() {
                    self.next(ui);
                } else {
                    ui.focus_next(true);
                }
            }
            _ => {}
        }
    }
}
