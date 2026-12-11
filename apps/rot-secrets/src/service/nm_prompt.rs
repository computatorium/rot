use std::collections::VecDeque;

use rot_sys::secret::Secret;
use rot_ui::{
    Align, Button, ButtonStyle, Checkbox, Container, Edge, Event, Host, Id, Key, KeyPress, Label,
    Layout, LookOverride, Space, SurfaceId, TextInput, TextRole, Tokens, Tone, Ui, WindowSpec,
};

use super::approve;

const NAMESPACE: &str = "rot-secrets-network";

pub struct Field {
    pub key: String,
    pub label: String,
}

pub struct Answer {
    pub values: Vec<(String, Secret)>,
    pub save: bool,
}

pub struct Request {
    pub id: u64,
    pub title: String,
    pub text: String,
    pub fields: Vec<Field>,
    pub can_save: bool,
    pub reply: async_channel::Sender<Option<Answer>>,
}

pub struct Close(pub u64);

struct Active {
    surface: SurfaceId,
    id: u64,
    inputs: Vec<(String, Id<TextInput>)>,
    save: Option<Id<Checkbox>>,
    connect: Id<Button>,
    cancel: Id<Button>,
    reply: async_channel::Sender<Option<Answer>>,
}

#[derive(Default)]
pub struct Prompts {
    active: Option<Active>,
    queue: VecDeque<Request>,
}

struct Built {
    inputs: Vec<(String, Id<TextInput>)>,
    save: Option<Id<Checkbox>>,
    connect: Id<Button>,
    cancel: Id<Button>,
}

fn build(ui: &mut Ui, request: &Request) -> Built {
    let colors = ui.theme().tokens.colors.clone();
    let root = ui.root();
    ui.set_layout(
        root,
        Layout::column()
            .align(Align::Stretch)
            .pad(Space::Lg)
            .gap(Space::Md),
    );
    ui.set_look(
        root,
        LookOverride {
            bg: Some(Some(colors.surface)),
            edge: Some(Edge::Border),
            border: Some(colors.separator),
            ..LookOverride::default()
        },
    );
    let title = ui.add(root, Label::new(request.title.clone()), Layout::default());
    ui.set_look(
        title,
        LookOverride {
            text: Some(TextRole::Title),
            ..LookOverride::default()
        },
    );
    ui.add(
        root,
        Label::new(request.text.clone()).tone(Tone::Muted).wrap(true),
        Layout::default(),
    );
    let mut inputs = Vec::new();
    for f in &request.fields {
        ui.add(root, Label::new(f.label.clone()), Layout::default());
        let input = ui.add(root, TextInput::password(), Layout::default());
        inputs.push((f.key.clone(), input));
    }
    let save = request.can_save.then(|| {
        ui.add(
            root,
            Checkbox::new("Keep in the Secrets vault", true),
            Layout::default(),
        )
    });
    let foot = ui.add(root, Container::new(), Layout::row().gap(Space::Sm));
    ui.add(foot, Container::new(), Layout::default().grow(1.0));
    let cancel = ui.add(foot, Button::new("Cancel"), Layout::default());
    let connect = ui.add(
        foot,
        Button::new("Connect").style(ButtonStyle::Primary),
        Layout::default(),
    );
    if let Some((_, first)) = inputs.first() {
        ui.set_focus(Some(first.id()));
    }
    Built {
        inputs,
        save,
        connect,
        cancel,
    }
}

impl Prompts {
    pub fn owns(&self, surface: SurfaceId) -> bool {
        self.active.as_ref().is_some_and(|a| a.surface == surface)
    }

    pub fn push(&mut self, host: &mut Host<'_>, tokens: &Tokens, request: Request) {
        if !approve::protected() {
            eprintln!(
                "rot-secrets: network sign-ins are refused because Secrets is not running as rot-secrets.service, so the compositor cannot protect them"
            );
            let _ = request.reply.try_send(None);
            return;
        }
        self.queue.push_back(request);
        self.next(host, tokens);
    }

    fn next(&mut self, host: &mut Host<'_>, tokens: &Tokens) {
        while self.active.is_none() {
            let Some(request) = self.queue.pop_front() else {
                return;
            };
            let mut ui = Ui::new(tokens);
            let built = build(&mut ui, &request);
            match host.open(
                WindowSpec::layer("Network sign-in", approve::layer(tokens, NAMESPACE)),
                None,
                ui,
            ) {
                Ok(surface) => {
                    self.active = Some(Active {
                        surface,
                        id: request.id,
                        inputs: built.inputs,
                        save: built.save,
                        connect: built.connect,
                        cancel: built.cancel,
                        reply: request.reply,
                    });
                }
                Err(e) => {
                    eprintln!("rot-secrets: cannot show the network sign-in: {e:#}");
                    let _ = request.reply.try_send(None);
                }
            }
        }
    }

    fn finish(&mut self, host: &mut Host<'_>, tokens: &Tokens, accept: bool) {
        let Some(active) = self.active.take() else {
            return;
        };
        let answer = accept
            .then(|| {
                let ui = host.ui(active.surface)?;
                let values: Vec<(String, Secret)> = active
                    .inputs
                    .iter()
                    .filter_map(|(k, id)| {
                        let v = ui.get(*id)?.value().to_string();
                        Some((k.clone(), Secret::new(v)))
                    })
                    .filter(|(_, s)| !s.is_empty())
                    .collect();
                let save = active
                    .save
                    .and_then(|id| ui.get(id))
                    .is_some_and(Checkbox::value);
                for (_, id) in &active.inputs {
                    ui.update(*id, |w: &mut TextInput| w.set_value(""));
                }
                Some(Answer { values, save })
            })
            .flatten();
        let _ = active.reply.try_send(answer);
        host.close(active.surface);
        self.next(host, tokens);
    }

    pub fn close(&mut self, host: &mut Host<'_>, tokens: &Tokens, id: u64) {
        self.queue.retain(|r| {
            let keep = r.id != id;
            if !keep {
                let _ = r.reply.try_send(None);
            }
            keep
        });
        if self.active.as_ref().is_some_and(|a| a.id == id) {
            self.finish(host, tokens, false);
        }
    }

    pub fn key(&mut self, host: &mut Host<'_>, tokens: &Tokens, k: &KeyPress) {
        if k.key == Key::Escape {
            self.finish(host, tokens, false);
        }
    }

    pub fn event(&mut self, host: &mut Host<'_>, tokens: &Tokens, e: &Event) {
        let Some(active) = &self.active else { return };
        match e {
            Event::Clicked(w) if *w == active.connect.id() => self.finish(host, tokens, true),
            Event::Submitted(_) => self.finish(host, tokens, true),
            Event::Clicked(w) if *w == active.cancel.id() => self.finish(host, tokens, false),
            Event::Cancel | Event::CloseRequested => self.finish(host, tokens, false),
            _ => {}
        }
    }

    pub fn surface_closed(&mut self, host: &mut Host<'_>, tokens: &Tokens, surface: SurfaceId) {
        if self.owns(surface)
            && let Some(active) = self.active.take()
        {
            let _ = active.reply.try_send(None);
            self.next(host, tokens);
        }
    }
}
