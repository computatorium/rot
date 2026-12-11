use std::path::{Path, PathBuf};

use rot_core::config::{LayerTexts, Loaded};
use rot_ui::standard::Component;
use rot_ui::{
    Choice, DialogResult, Event, FILE_OK, FILTER_KEY, FileDialog, Filter, Host, Message, MultiApp,
    SurfaceId, Tokens, Ui, Waker, choice_key,
};

use crate::Config;
use crate::portal::{self, Answer, Ask, Kind, Options, Outcome, PortalFilter};
use crate::shortcuts::{self, Consent, Shared, Want};

const PROGRAM: &str = "rot-file-chooser";
const GLOB: u32 = 0;
const MIME: u32 = 1;

pub enum Msg {
    Ask(Box<Ask>),
    Consent(Box<Consent>),
    Close(String),
}

struct Asking {
    surface: SurfaceId,
    handle: String,
    wanted: Vec<Want>,
    reply: async_channel::Sender<Option<Vec<(String, String)>>>,
}

struct Pending {
    surface: SurfaceId,
    handle: String,
    filters: Vec<PortalFilter>,
    choices: Vec<String>,
    reply: async_channel::Sender<Outcome>,
}

pub struct Chooser {
    component: Component,
    tokens: Tokens,
    show_hidden: bool,
    pending: Vec<Pending>,
    asking: Vec<Asking>,
}

fn filter_of(f: &PortalFilter) -> Filter {
    f.1.iter().fold(
        Filter::new(f.0.clone(), &[]),
        |acc, (kind, rule)| match *kind {
            GLOB => acc.glob(rule.clone()),
            MIME => acc.mime(rule.clone()),
            _ => acc,
        },
    )
}

fn name_of(p: &Path) -> Option<String> {
    p.file_name().map(|n| n.to_string_lossy().into_owned())
}

fn filters(o: &mut Options) -> (Vec<PortalFilter>, usize) {
    let mut list = std::mem::take(&mut o.filters);
    let current = o.current_filter.take();
    let at = match current {
        Some(c) => match list.iter().position(|f| *f == c) {
            Some(i) => i,
            None => {
                list.insert(0, c);
                0
            }
        },
        None => 0,
    };
    (list, at)
}

fn dialog(ask: &mut Ask, show_hidden: bool) -> (FileDialog, Vec<PortalFilter>, Vec<String>) {
    let o = &mut ask.options;
    let start: Option<PathBuf> = o.current_folder.clone().or_else(|| {
        o.current_file
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    });
    let mut d = match ask.kind {
        Kind::Open if o.directory => FileDialog::folder().multiple(o.multiple),
        Kind::Open => FileDialog::open().multiple(o.multiple),
        Kind::Save => FileDialog::save(
            o.current_name
                .clone()
                .or_else(|| o.current_file.as_deref().and_then(name_of))
                .unwrap_or_default(),
        ),
        Kind::SaveFiles => {
            FileDialog::save_into(o.files.iter().filter_map(|p| name_of(p)).collect())
        }
    };
    if let Some(s) = start {
        d = d.start(s);
    }
    if !ask.title.is_empty() {
        d = d.title(ask.title.clone());
    }
    if let Some(l) = o.accept_label.take() {
        d = d.accept_label(l);
    }
    let (list, at) = if ask.kind == Kind::SaveFiles {
        (Vec::new(), 0)
    } else {
        filters(o)
    };
    for f in &list {
        d = d.add_filter(filter_of(f));
    }
    let mut ids = Vec::new();
    for (id, label, options, initial) in std::mem::take(&mut o.choices) {
        ids.push(id.clone());
        d = d.choice(Choice {
            id,
            label,
            options,
            initial,
        });
    }
    (d.current_filter(at).show_hidden(show_hidden), list, ids)
}

fn answer(p: &Pending, r: &DialogResult) -> Outcome {
    let paths = r.paths();
    if !r.is(FILE_OK) || paths.is_empty() {
        return Outcome::Cancelled;
    }
    Outcome::Chosen(Answer {
        paths,
        filter: r.index(FILTER_KEY).and_then(|i| p.filters.get(i).cloned()),
        choices: p
            .choices
            .iter()
            .filter_map(|id| r.text(&choice_key(id)).map(|v| (id.clone(), v.to_string())))
            .collect(),
    })
}

impl Chooser {
    pub fn new(loaded: Loaded<Config>, component: Component, tokens: Tokens) -> Chooser {
        for p in &loaded.problems {
            eprintln!("{PROGRAM}: {p}");
        }
        Chooser {
            component,
            tokens,
            show_hidden: loaded.value.file_chooser.show_hidden,
            pending: Vec::new(),
            asking: Vec::new(),
        }
    }

    fn ask(&mut self, host: &mut Host<'_>, mut ask: Ask) {
        let (d, filters, choices) = dialog(&mut ask, self.show_hidden);
        let ui = Ui::new(&self.tokens);
        match host.open_dialog(d.into_spec(), ui, ask.parent.take()) {
            Ok(surface) => self.pending.push(Pending {
                surface,
                handle: ask.handle,
                filters,
                choices,
                reply: ask.reply,
            }),
            Err(e) => {
                eprintln!("{PROGRAM}: cannot show the dialog: {e:#}");
                let _ = ask.reply.try_send(Outcome::Failed);
            }
        }
    }

    fn consent(&mut self, host: &mut Host<'_>, mut ask: Consent) {
        let spec = crate::consent::spec(&ask);
        let ui = Ui::new(&self.tokens);
        match host.open_dialog(spec, ui, ask.parent.take()) {
            Ok(surface) => self.asking.push(Asking {
                surface,
                handle: ask.handle,
                wanted: ask.wanted,
                reply: ask.reply,
            }),
            Err(e) => {
                eprintln!("{PROGRAM}: cannot ask about shortcuts: {e:#}");
                let _ = ask.reply.try_send(None);
            }
        }
    }

    fn close(&mut self, host: &mut Host<'_>, handle: &str) {
        if let Some(i) = self.asking.iter().position(|a| a.handle == handle) {
            let a = self.asking.swap_remove(i);
            host.close(a.surface);
            let _ = a.reply.try_send(None);
        }
        let Some(i) = self.pending.iter().position(|p| p.handle == handle) else {
            return;
        };
        let p = self.pending.swap_remove(i);
        host.close(p.surface);
        let _ = p.reply.try_send(Outcome::Cancelled);
    }
}

fn watch_bus(waker: Waker) {
    let (shared, fired) = Shared::new();
    let spawned = std::thread::Builder::new()
        .name("rot-file-chooser-bus".into())
        .spawn(move || {
            let own = shared.clone();
            async_io::block_on(rot_desktop::abus::supervise_bus(
                PROGRAM,
                portal::NAME,
                false,
                move |b| portal::setup(b, waker.clone(), own.clone()),
                |_| true,
                |conn| shortcuts::forward(conn, shared.clone(), fired.clone()),
            ));
        });
    if let Err(e) = spawned {
        eprintln!("{PROGRAM}: cannot start the D-Bus worker: {e}");
    }
}

impl MultiApp for Chooser {
    fn start(&mut self, _host: &mut Host<'_>, waker: Waker) {
        watch_bus(waker);
    }

    fn event(&mut self, _host: &mut Host<'_>, surface: SurfaceId, e: Event) {
        let Event::DialogClosed(_, r) = e else {
            return;
        };
        if let Some(i) = self.asking.iter().position(|a| a.surface == surface) {
            let a = self.asking.swap_remove(i);
            let _ = a.reply.try_send(crate::consent::answer(&a.wanted, &r));
            return;
        }
        let Some(i) = self.pending.iter().position(|p| p.surface == surface) else {
            return;
        };
        let p = self.pending.swap_remove(i);
        let _ = p.reply.try_send(answer(&p, &r));
    }

    fn message(&mut self, host: &mut Host<'_>, msg: Message) {
        let Ok(m) = msg.downcast::<Msg>() else {
            return;
        };
        match *m {
            Msg::Ask(a) => self.ask(host, *a),
            Msg::Consent(c) => self.consent(host, *c),
            Msg::Close(handle) => self.close(host, &handle),
        }
    }

    fn theme_changed(&mut self, host: &mut Host<'_>, tokens: &Tokens) {
        self.tokens = tokens.clone();
        for p in &self.pending {
            if let Some(ui) = host.ui(p.surface) {
                ui.set_tokens(tokens);
            }
        }
    }

    fn config_changed(&mut self, _host: &mut Host<'_>, texts: LayerTexts) {
        if self.component.owns(&texts) {
            self.show_hidden = self
                .component
                .reload::<Config>(&texts)
                .value
                .file_chooser
                .show_hidden;
        }
    }
}
