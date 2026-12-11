use rot_sys::secret::Secret;
use rot_ui::{
    ButtonRole, DialogBody, DialogButton, DialogId, DialogSpec, Event, Host, Metrics, SurfaceId,
    Tokens, Ui, WindowSpec,
};

const ANSWER: u32 = 1;
const CANCEL: u32 = 0;
const SAVE: &str = "save";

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

struct Open {
    surface: SurfaceId,
    dialog: DialogId,
    id: u64,
    keys: Vec<String>,
    reply: async_channel::Sender<Option<Answer>>,
}

#[derive(Default)]
pub struct Prompts {
    open: Vec<Open>,
}

impl Prompts {
    pub fn owns(&self, surface: SurfaceId) -> bool {
        self.open.iter().any(|o| o.surface == surface)
    }

    pub fn push(&mut self, host: &mut Host<'_>, tokens: &Tokens, request: Request) {
        let m = Metrics::from_tokens(tokens);
        let side = u32::try_from(rot_ui::geom::px(m.dialog_normal + 2.0 * m.lg, 1.0)).unwrap_or(0);
        let mut spec = DialogSpec::new(request.title, DialogBody::Text(request.text));
        for f in &request.fields {
            spec = spec.password_field(f.key.clone(), f.label.clone());
        }
        if request.can_save {
            spec = spec.check_field(SAVE, "Keep in the Secrets vault", true);
        }
        let spec = spec
            .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(ANSWER, "Connect", ButtonRole::Primary));
        let mut ui = Ui::new(tokens);
        let dialog = ui.open_dialog(spec);
        match host.open(
            WindowSpec::toplevel("Network sign-in", "org.rot.Secrets.Network", side, side),
            None,
            ui,
        ) {
            Ok(surface) => self.open.push(Open {
                surface,
                dialog,
                id: request.id,
                keys: request.fields.into_iter().map(|f| f.key).collect(),
                reply: request.reply,
            }),
            Err(e) => {
                eprintln!("rot-secrets: cannot show the network sign-in: {e:#}");
                let _ = request.reply.try_send(None);
            }
        }
    }

    pub fn close(&mut self, host: &mut Host<'_>, id: u64) {
        if let Some(i) = self.open.iter().position(|o| o.id == id) {
            let o = self.open.swap_remove(i);
            host.close(o.surface);
        }
    }

    pub fn event(&mut self, host: &mut Host<'_>, surface: SurfaceId, e: Event) {
        let Event::DialogClosed(id, mut result) = e else {
            return;
        };
        let Some(i) = self
            .open
            .iter()
            .position(|o| o.surface == surface && o.dialog == id)
        else {
            return;
        };
        let o = self.open.swap_remove(i);
        let answer = result.is(ANSWER).then(|| Answer {
            values: o
                .keys
                .iter()
                .filter_map(|k| Some((k.clone(), Secret::new(result.take_text(k)?))))
                .filter(|(_, s)| !s.is_empty())
                .collect(),
            save: result.bool(SAVE).unwrap_or(false),
        });
        let _ = o.reply.try_send(answer);
        host.close(o.surface);
    }

    pub fn surface_closed(&mut self, surface: SurfaceId) {
        if let Some(i) = self.open.iter().position(|o| o.surface == surface) {
            let o = self.open.swap_remove(i);
            let _ = o.reply.try_send(None);
        }
    }
}
