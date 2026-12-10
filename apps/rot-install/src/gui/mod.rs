mod build;

use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::Result;
use rot_core::config::Loaded;
use rot_install::config::{InstallConfig, StorageChoice, User};
use rot_storage::{Ids, Snapshot};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;
use rot_ui::standard::{Component, problem_line};
use rot_ui::{App, Event, Key, KeyPress, ListRow, Message, Tone, Ui, Waker, WindowSpec, standard};
use serde::Deserialize;

use self::build::{PlanView, Widgets};
use crate::engine::{self, Env, Prepared, Progress, Secrets};
use crate::flow::Screen;
use crate::flow::disk::{self, Entry};
use crate::flow::network::{self, Wifi};
use crate::flow::packages::{Model, Row};
use crate::flow::steps::{self, Status, Steps};
use crate::flow::storage::{self, Form};
use crate::flow::user::{self, Account};

const SCHEMA: &str = include_str!("../../data/install.schema.toml");
const OUTPUT_LINES: usize = 8;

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

struct Probe {
    snap: Option<Arc<Snapshot>>,
    error: Option<String>,
    entries: Vec<Entry>,
    model: Model,
}

enum Msg {
    Probe(Box<Probe>),
    Net(network::Status),
    Wifi(Result<Vec<Wifi>, String>),
    Joined(Result<(), String>),
    Prepared(Result<Box<(Prepared, Vec<String>)>, String>),
    Progress(Progress),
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
    env: Arc<Env>,
    w: Widgets,
    cfg: InstallConfig,
    waker: Option<Waker>,
    screen: Screen,
    ids: Ids,
    snap: Option<Arc<Snapshot>>,
    entries: Vec<Entry>,
    rows: Vec<usize>,
    model: Option<Model>,
    groups: Vec<(String, rot_ui::Id<rot_ui::Checkbox>)>,
    choice: Option<StorageChoice>,
    form: Form,
    wifi: Vec<Wifi>,
    pass: Secret,
    root: Secret,
    luks: Secret,
    prepared: Option<Prepared>,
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
        _component: Component,
    ) -> Installer {
        let problem = problem_line(&loaded.problems);
        let cfg = initial();
        let w = build::build(ui, &env, &cfg, loaded.value.install.animation);
        let mut app = Installer {
            env,
            w,
            cfg,
            waker: None,
            screen: Screen::Welcome,
            ids,
            snap: None,
            entries: Vec::new(),
            rows: Vec::new(),
            model: None,
            groups: Vec::new(),
            choice: None,
            form: Form::default(),
            wifi: Vec::new(),
            pass: Secret::default(),
            root: Secret::default(),
            luks: Secret::default(),
            prepared: None,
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
            let (snap, error) = if env.firstboot {
                (None, None)
            } else {
                match env.snapshot() {
                    Ok(s) => (Some(Arc::new(s)), None),
                    Err(e) => (None, Some(format!("{e:#}"))),
                }
            };
            let entries = if env.firstboot {
                Vec::new()
            } else {
                disk::entries(snap.as_deref(), error.as_deref(), &ids)
            };
            let model = Model::new(&env, &cfg, &env.detected());
            Msg::Probe(Box::new(Probe {
                snap,
                error,
                entries,
                model,
            }))
        });
    }

    fn probed(&mut self, ui: &mut Ui, p: Probe) {
        self.snap = p.snap;
        self.entries = p.entries;
        let (status, note, busy) = (
            self.w.welcome.status,
            self.w.welcome.note,
            self.w.welcome.busy,
        );
        let platform = if self.env.facts.platform.is_empty() {
            "unknown"
        } else {
            &self.env.facts.platform
        };
        let footnote = format!(
            "Platform {platform}  ·  Log {}",
            self.env.log_path.display()
        );
        self.set_text(ui, note, footnote);
        match &p.error {
            Some(e) => {
                ui.update(status, |l| {
                    let a = l.set_text(format!("The disks could not be read: {e}"));
                    let b = l.set_tone(Tone::Urgent);
                    a | b
                });
            }
            None => {
                ui.set_hidden(status, true);
            }
        }
        ui.set_hidden(busy, true);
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
        let container = self.w.packages.groups;
        for r in model.rows(&env) {
            match r {
                Row::Category(name) => {
                    build::muted(ui, container, &name);
                }
                Row::Group(id) => {
                    let Some(g) = env.catalog.group(&id) else {
                        continue;
                    };
                    let mut label =
                        format!("{}  ·  {} packages", g.name, model.group_size(&env, g));
                    if model.recommended.contains(&id) {
                        label.push_str("  ·  recommended for this hardware");
                    }
                    if g.requires_multilib {
                        label.push_str("  ·  needs multilib");
                    }
                    let row = ui.add(
                        container,
                        rot_ui::Container::new(),
                        rot_ui::Layout::column().gap(rot_ui::Space::Xs),
                    );
                    let c = ui.add(
                        row,
                        rot_ui::Checkbox::new(label, model.is_on(g)),
                        rot_ui::Layout::default(),
                    );
                    build::muted(ui, row, &g.description);
                    ui.set_disabled(c, g.required);
                    self.groups.push((id, c));
                }
                Row::Profile | Row::Desktop | Row::Multilib => {}
            }
        }
    }

    fn refresh_packages(&mut self, ui: &mut Ui) {
        let Some(m) = &self.model else { return };
        let env = self.env.clone();
        let summary = format!(
            "{} packages selected. Hardware: {}.",
            m.count(&env, &self.cfg),
            m.hardware()
        );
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
        let title = screen.title();
        let step = format!(
            "{n} / {}{}",
            order.len(),
            if self.env.dry_run {
                "  ·  dry run"
            } else {
                ""
            }
        );
        let (t, s) = (self.w.title, self.w.step);
        self.set_text(ui, t, title);
        self.set_text(ui, s, step);
        ui.set_hidden(self.w.head, screen == Screen::Welcome);
        let installing = screen == Screen::Progress && self.steps.done.is_none();
        ui.set_hidden(
            self.w.back,
            matches!(screen, Screen::Welcome | Screen::Progress),
        );
        ui.set_hidden(self.w.quit, installing);
        ui.set_disabled(self.w.next, false);
        let label = match screen {
            Screen::Welcome => "Start",
            Screen::Review => "Install",
            Screen::Progress => "Cancel",
            _ => "Continue",
        };
        let next = self.w.next;
        ui.update(next, |b| b.set_label(label));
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
            Screen::Disk => {
                self.enter_disk(ui);
                self.w.disk.list.id()
            }
            Screen::Storage => {
                self.enter_storage(ui);
                self.w.storage.fs.id()
            }
            Screen::User => self.w.user.name.id(),
            Screen::Packages => self.w.packages.profile.id(),
            Screen::Review => {
                self.enter_review(ui);
                self.w.review.confirm.id()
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
            format!(
                "Connected ({}). Packages are downloaded from the Arch mirrors.",
                s.up.join(", ")
            )
        } else {
            "No network connection. The installer downloads packages. Wired networks connect by themselves; choose a Wi-Fi network below.".to_string()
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
                    "{}%{}{}",
                    n.signal,
                    if n.secured { "  ·  secured" } else { "" },
                    if n.active { "  ·  connected" } else { "" }
                ))
            })
            .collect();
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

    fn enter_disk(&mut self, ui: &mut Ui) {
        let mut rows = Vec::new();
        self.rows.clear();
        for (i, e) in self.entries.iter().enumerate() {
            if e.heading {
                continue;
            }
            rows.push(ListRow::new(e.title.clone()).caption(e.sub.clone()));
            self.rows.push(i);
        }
        let first = self
            .rows
            .iter()
            .position(|i| self.entries.get(*i).is_some_and(|e| e.choice.is_some()))
            .or((!rows.is_empty()).then_some(0));
        ui.update(self.w.disk.list, |l| {
            let a = l.set_rows(rows);
            let b = l.set_value(first);
            a | b
        });
        self.disk_detail(ui);
    }

    fn picked(&self, ui: &Ui) -> Option<&Entry> {
        let i = ui.get(self.w.disk.list)?.value()?;
        self.entries.get(*self.rows.get(i)?)
    }

    fn disk_detail(&mut self, ui: &mut Ui) {
        let (summary, warnings, detail) = match self.picked(ui) {
            Some(e) => match &e.reason {
                Some(r) => (r.clone(), String::new(), String::new()),
                None => (
                    e.summary.clone(),
                    e.warnings.join("\n"),
                    e.detail.join("\n"),
                ),
            },
            None => Default::default(),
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
        ui.set_hidden(v.toggle, detail.is_empty());
        self.set_text(ui, v.detail, detail);
        self.apply_details(ui, v);
    }

    fn apply_details(&mut self, ui: &mut Ui, v: PlanView) {
        ui.set_hidden(v.scroll, !self.details);
        let label = if self.details {
            "Hide details"
        } else {
            "Details"
        };
        ui.update(v.toggle, |b| b.set_label(label));
    }

    fn toggle_details(&mut self, ui: &mut Ui) {
        self.details = !self.details;
        let v = if self.screen == Screen::Storage {
            self.w.storage.plan
        } else {
            self.w.disk.plan
        };
        self.apply_details(ui, v);
    }

    fn enter_storage(&mut self, ui: &mut Ui) {
        if let Some(c) = &self.choice {
            self.form.adopt(c);
        }
        let (fs, i) = (self.w.storage.fs, self.form.fs);
        ui.update(fs, |c| c.set_value(Some(i)));
        self.storage_changed(ui);
    }

    fn storage_changed(&mut self, ui: &mut Ui) {
        let s = &self.w.storage;
        self.form.fs = combo_index(ui, s.fs).unwrap_or(0);
        self.form.swap = combo_index(ui, s.swap).unwrap_or(0);
        self.form.encrypt = checked(ui, s.encrypt);
        self.form.size = text_of(ui, s.size);
        let size_rows = s.size_rows.clone();
        let pass_rows = s.pass_rows.clone();
        let show_size = storage::takes_size(self.choice.as_ref());
        for id in size_rows {
            ui.set_hidden(id, !show_size);
        }
        for id in pass_rows {
            ui.set_hidden(id, !self.form.encrypt);
        }
        let plan = storage::preview(
            self.form.choice(self.choice.as_ref()),
            &self.ids,
            self.snap.as_deref(),
            &self.cfg.keymap,
        );
        let (summary, warnings, detail) = match plan {
            Ok(p) => (p.summary, p.warnings.join("\n"), p.detail.join("\n")),
            Err(e) => (format!("Not possible: {e}"), String::new(), String::new()),
        };
        self.show_plan(ui, self.w.storage.plan, summary, warnings, detail);
    }

    fn enter_review(&mut self, ui: &mut Ui) {
        self.prepared = None;
        let w = &self.w.review;
        let (text, digest, prompt, confirm) = (w.text, w.digest, w.prompt, w.confirm);
        self.set_text(ui, text, "Preparing the plan…");
        self.set_text(ui, digest, "");
        self.set_text(ui, prompt, "");
        ui.update(confirm, |t| t.set_value(""));
        ui.set_disabled(self.w.next, true);
        let mut cfg = self.cfg.clone();
        cfg.storage = self.choice.clone();
        let (env, snap) = (self.env.clone(), self.snap.clone());
        let Some(w) = &self.waker else { return };
        let _ = w.spawn_job("prepare", move || {
            Msg::Prepared(
                engine::prepare(&env, &cfg, snap.as_deref())
                    .and_then(|p| p.review(&env).map(|l| Box::new((p, l))))
                    .map_err(|e| format!("{e:#}")),
            )
        });
    }

    fn prepared(&mut self, ui: &mut Ui, r: Result<Box<(Prepared, Vec<String>)>, String>) {
        if self.screen != Screen::Review {
            return;
        }
        let w = &self.w.review;
        let (text, digest, prompt) = (w.text, w.digest, w.prompt);
        match r {
            Ok(b) => {
                let (p, lines) = *b;
                let word = p.confirm_word();
                self.set_text(ui, text, lines.join("\n"));
                let d = if p.digest.is_empty() {
                    String::new()
                } else {
                    format!("Plan digest {}", p.digest)
                };
                self.set_text(ui, digest, d);
                self.set_text(
                    ui,
                    prompt,
                    format!("Type “{word}” to start. Nothing has been changed yet."),
                );
                self.prepared = Some(p);
            }
            Err(e) => {
                self.set_text(ui, text, format!("Cannot install: {e}"));
                self.set_text(
                    ui,
                    prompt,
                    "Go back and change what the message above names.",
                );
            }
        }
    }

    fn confirm_changed(&mut self, ui: &mut Ui) {
        let ok = self
            .prepared
            .as_ref()
            .is_some_and(|p| text_of(ui, self.w.review.confirm).trim() == p.confirm_word());
        ui.set_disabled(self.w.next, !ok);
    }

    fn start_install(&mut self, ui: &mut Ui) {
        let Some(p) = self.prepared.clone() else {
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
                    while let Ok(p) = rx.recv() {
                        let end = matches!(p, Progress::Finished(_));
                        w.send(Msg::Progress(p));
                        if end {
                            break;
                        }
                    }
                });
        }
        self.show(ui, Screen::Progress);
    }

    fn progress(&mut self, ui: &mut Ui, p: Progress) {
        self.steps.ingest(p);
        let s = &self.steps;
        let rows: Vec<ListRow> = s
            .rows
            .iter()
            .map(|r| {
                ListRow::new(format!("{}  ·  {}", r.phase, r.label)).detail(match r.status {
                    Status::Planned => "planned",
                    Status::Running => "running",
                    Status::Ok => "done",
                    Status::Failed => "failed",
                })
            })
            .collect();
        let last = rows.len().checked_sub(1);
        let fraction = if s.done.as_ref().is_some_and(|d| d.is_ok()) {
            1.0
        } else {
            s.fraction()
        };
        let label = s.current().map(|r| r.label.clone()).unwrap_or_default();
        let output: Vec<&str> = s
            .output
            .iter()
            .rev()
            .take(OUTPUT_LINES)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let output = output.join("\n");
        let w = &self.w.progress;
        let (bar, current, list, out) = (w.bar, w.current, w.steps, w.output);
        ui.update(bar, |b| {
            let a = b.set_value(fraction);
            let c = b.set_label(label.clone());
            a | c
        });
        ui.update(list, |l| {
            let a = l.set_rows(rows);
            let b = l.set_value(last);
            a | b
        });
        self.set_text(ui, out, output);
        if let Some(done) = self.steps.done.clone() {
            self.cancel = None;
            let (text, tone) = match done {
                Ok(m) => (m, Tone::Success),
                Err(e) => (self.steps.failure.clone().unwrap_or(e), Tone::Urgent),
            };
            ui.update(current, |l| {
                let a = l.set_text(text);
                let b = l.set_tone(tone);
                a | b
            });
            let ok = self.steps.done.as_ref().is_some_and(|d| d.is_ok());
            let next = if ok && !self.env.dry_run {
                "Reboot"
            } else {
                "Close"
            };
            let nb = self.w.next;
            ui.update(nb, |b| b.set_label(next));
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
            Err(e) => self.fail(ui, format!("Cannot reboot: {e:#}")),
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
                        self.cfg.locale = a;
                        self.cfg.keymap = b;
                        self.cfg.timezone = c;
                        self.go(ui, 1);
                    }
                    _ => self.fail(ui, "Choose a language, a keyboard and a time zone."),
                }
            }
            Screen::Network => self.go(ui, 1),
            Screen::Disk => {
                let Some(e) = self.picked(ui) else {
                    self.fail(ui, "Choose where to install.");
                    return;
                };
                match e.choice.clone() {
                    Some(c) => {
                        self.choice = Some(c);
                        self.go(ui, 1);
                    }
                    None => {
                        let why = e.refusal();
                        self.fail(ui, why);
                    }
                }
            }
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
                if self.prepared.is_some() {
                    self.start_install(ui);
                }
            }
            Screen::Progress => {
                if self.steps.done.is_none() {
                    if let Some(c) = &self.cancel {
                        c.cancel();
                    }
                    self.fail(ui, "Cancelling: the running command is being stopped…");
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
            return self.fail(ui, format!("Not possible: {e}"));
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
        self.choice = Some(c);
        self.go(ui, 1);
    }

    fn next_user(&mut self, ui: &mut Ui) {
        let u = &self.w.user;
        let full = text_of(ui, u.full);
        let name = text_of(ui, u.name);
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
        self.cfg.user.full_name = full.trim().to_string();
        self.cfg.user.name = name;
        self.cfg.user.admin = admin;
        self.cfg.hostname = host;
        self.cfg.update_check = updates;
        self.pass = pass;
        self.root = root;
        self.go(ui, 1);
    }

    fn toggled(&mut self, ui: &mut Ui, w: rot_ui::WidgetId, on: bool) {
        if w == self.w.storage.encrypt.id() {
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
        if w == self.w.disk.list.id() {
            self.disk_detail(ui);
        } else if w == self.w.storage.fs.id() || w == self.w.storage.swap.id() {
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
            Msg::Net(s) => self.net_status(ui, s),
            Msg::Wifi(l) => self.wifi_list(ui, l),
            Msg::Joined(r) => {
                if let Err(e) = r {
                    self.fail(ui, e);
                }
                self.enter_network();
            }
            Msg::Prepared(r) => self.prepared(ui, r),
            Msg::Progress(p) => self.progress(ui, p),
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
                } else if w == self.w.disk.plan.toggle.id() || w == self.w.storage.plan.toggle.id()
                {
                    self.toggle_details(ui);
                } else if w == self.w.network.refresh.id() {
                    self.enter_network();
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
            Event::Activated(w, _) if w == self.w.disk.list.id() => self.next(ui),
            _ => {}
        }
    }
}
