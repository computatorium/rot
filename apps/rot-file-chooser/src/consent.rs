use rot_ui::{
    Button, ButtonRole, DialogButton, DialogLogic, DialogResult, DialogSpec, DialogWidth, Event,
    Finish, FormFill, Id, KeyCapture, Label, Layout, LogicOut, Scope, Shortcuts, Ui, Value,
    WidgetId, form_row,
};

use crate::shortcuts::{Consent, Want};

pub const ALLOW: u32 = 1;
const DENY: u32 = 0;

fn field(i: usize) -> String {
    format!("key:{i}")
}

struct Logic {
    app: String,
    wanted: Vec<Want>,
    taken: Shortcuts,
    fields: Vec<Id<KeyCapture>>,
}

impl DialogLogic for Logic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let who = rot_core::shortcuts::app_label(&self.app);
        ui.add(
            body,
            Label::new(format!(
                "{who} asks for keys that work while you use any app. Choose a key for each, or leave it not set."
            ))
            .wrap(true),
            Layout::default(),
        );
        for w in &self.wanted {
            let row = form_row(ui, body, FormFill::Control);
            let name = if w.description.is_empty() {
                w.id.clone()
            } else {
                w.description.clone()
            };
            ui.add(row.label, Label::new(name), Layout::default());
            let owner = rot_ui::Chord::parse(&w.keys)
                .ok()
                .and_then(|c| self.taken.owner_of(&c).map(str::to_string));
            let keys = if owner.is_some() { "" } else { w.keys.as_str() };
            let k = ui.add(
                row.control,
                KeyCapture::new(keys)
                    .command(w.id.clone())
                    .registry(self.taken.clone()),
                Layout::default().grow(1.0),
            );
            self.fields.push(k);
            if let Some(o) = owner {
                ui.add(
                    body,
                    Label::new(format!(
                        "{} is already used by {o}. Choose another key.",
                        w.keys
                    ))
                    .wrap(true)
                    .tone(rot_ui::Tone::Warning),
                    Layout::default(),
                );
            }
        }
        ui.add(
            body,
            Label::new(
                "Settings › Keyboard & shortcuts and the rot shortcuts command take them back.",
            )
            .wrap(true)
            .tone(rot_ui::Tone::Muted),
            Layout::default(),
        );
    }

    fn event(&mut self, _ui: &mut Ui, _e: &Event) -> LogicOut {
        LogicOut::Pass
    }

    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish {
        if button != ALLOW {
            return Finish::Close(Vec::new());
        }
        Finish::Close(
            self.fields
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let keys = ui
                        .get(*f)
                        .filter(|k| k.conflict().is_none())
                        .map(|k| k.value().to_string())
                        .unwrap_or_default();
                    (field(i), Value::Text(keys))
                })
                .collect(),
        )
    }
}

pub fn spec(ask: &Consent) -> DialogSpec {
    let mut taken = Shortcuts::default();
    for t in &ask.taken {
        let _ = taken.bind(&t.owner, &t.keys, Scope::Global);
    }
    let logic = Logic {
        app: ask.app.clone(),
        wanted: ask.wanted.clone(),
        taken,
        fields: Vec::new(),
    };
    DialogSpec::with_logic("Keyboard shortcuts for an app", Box::new(logic))
        .width(DialogWidth::Normal)
        .button(DialogButton::new(DENY, "Don't allow", ButtonRole::Cancel))
        .button(DialogButton::new(ALLOW, "Allow", ButtonRole::Primary))
}

pub fn answer(wanted: &[Want], r: &DialogResult) -> Option<Vec<(String, String)>> {
    if !r.is(ALLOW) {
        return None;
    }
    Some(
        wanted
            .iter()
            .enumerate()
            .map(|(i, w)| (w.id.clone(), r.text(&field(i)).unwrap_or("").to_string()))
            .collect(),
    )
}
