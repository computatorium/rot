use rot_sys::secret::Secret;
use rot_ui::{
    Button, ButtonRole, Checkbox, ComboBox, DialogButton, DialogLogic, DialogResult, DialogSpec,
    DialogWidth, Event, Finish, Id, Label, Layout, LogicOut, SpinBox, TextInput, Tone, Ui, Value,
    WidgetId, form_field,
};
use rot_vault::otp::{self, Algorithm, Spec};
use rot_vault::view::OTP;

use super::keyform::{caption, column};
use super::{Pending, Secrets};
use crate::dialogs;

pub const URI: &str = "otp";
const DIGITS_MIN: f64 = 4.0;
const DIGITS_MAX: f64 = 10.0;
const DIGITS_DEFAULT: f64 = 6.0;
const PERIOD_MIN: f64 = 1.0;
const PERIOD_MAX: f64 = 3600.0;
const PERIOD_DEFAULT: f64 = 30.0;
const STEAM_DIGITS: f64 = 5.0;

pub fn parse(text: &str) -> Option<Spec> {
    let text = text.trim();
    otp::parse(&[(OTP.to_string(), text)]).or_else(|| {
        otp::decode_base32(text)
            .filter(|b| !b.is_empty())
            .map(Spec::new)
    })
}

pub fn summary(text: &str) -> String {
    match parse(text) {
        Some(s) if s.steam => "Set (Steam Guard)".to_string(),
        Some(s) => format!(
            "Set ({}, {} digits, {} s)",
            s.algorithm.name(),
            s.digits,
            s.period
        ),
        None => "Set".to_string(),
    }
}

struct Controls {
    input: Id<TextInput>,
    algorithm: Id<ComboBox>,
    digits: Id<SpinBox>,
    period: Id<SpinBox>,
    steam: Id<Checkbox>,
    preview: Id<Label>,
    error: Id<Label>,
}

struct Setup {
    initial: String,
    base: Option<Spec>,
    controls: Option<Controls>,
}

impl Setup {
    fn adopt(&mut self, ui: &mut Ui, c: &Controls) {
        let text = ui
            .get(c.input)
            .map(|t| t.value().to_string())
            .unwrap_or_default();
        self.base = parse(&text);
        if let Some(s) = &self.base {
            let at = Algorithm::ALL.iter().position(|a| *a == s.algorithm);
            ui.update(c.algorithm, |w| w.set_value(at));
            ui.update(c.digits, |w| w.set_value(f64::from(s.digits)));
            ui.update(c.period, |w| w.set_value(f64::from(s.period)));
            ui.update(c.steam, |w| w.set_value(s.steam));
        }
        self.sync(ui, c);
    }

    fn current(&self, ui: &Ui, c: &Controls) -> Option<Spec> {
        let mut spec = self.base.clone()?;
        spec.algorithm = ui
            .get(c.algorithm)
            .and_then(ComboBox::value)
            .and_then(|i| Algorithm::ALL.get(i))
            .copied()
            .unwrap_or(spec.algorithm);
        spec.steam = ui.get(c.steam).is_some_and(Checkbox::value);
        spec.digits = if spec.steam {
            STEAM_DIGITS as u32
        } else {
            ui.get(c.digits).map_or(DIGITS_DEFAULT, SpinBox::value) as u32
        };
        spec.period = ui.get(c.period).map_or(PERIOD_DEFAULT, SpinBox::value) as u32;
        Some(spec)
    }

    fn sync(&self, ui: &mut Ui, c: &Controls) {
        let steam = ui.get(c.steam).is_some_and(Checkbox::value);
        ui.set_disabled(c.algorithm, steam);
        ui.set_disabled(c.digits, steam);
        let (text, tone) = match self.current(ui, c) {
            Some(spec) => {
                let code = otp::code(&spec, rot_core::fmt::now()).code;
                let n = code.chars().count();
                let half = n.div_ceil(2);
                let (a, b): (String, String) = (
                    code.chars().take(half).collect(),
                    code.chars().skip(half).collect(),
                );
                (format!("{a} {b}"), Tone::Normal)
            }
            None => (
                "Paste an otpauth link or a secret key.".to_string(),
                Tone::Muted,
            ),
        };
        ui.update(c.preview, |l| {
            let a = l.set_text(text);
            let b = l.set_tone(tone);
            a || b
        });
    }
}

impl DialogLogic for Setup {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let col = column(ui, body);
        caption(ui, col, "Secret key or otpauth link");
        let input = ui.add(
            col,
            TextInput::password()
                .mono()
                .with_value(self.initial.clone())
                .placeholder("otpauth://totp/\u{2026} or a base32 key"),
            Layout::default(),
        );
        let grid = dialogs::form(ui, col);
        let control = form_field(ui, grid, "Algorithm");
        let algorithm = ui.add(
            control,
            ComboBox::new(Algorithm::ALL.iter().map(|a| a.name()), Some(0)),
            Layout::default().align_self(rot_ui::Align::Start),
        );
        let control = form_field(ui, grid, "Digits");
        let digits = ui.add(
            control,
            SpinBox::new(DIGITS_MIN, DIGITS_MAX, DIGITS_DEFAULT).step(1.0),
            Layout::default().align_self(rot_ui::Align::Start),
        );
        let control = form_field(ui, grid, "Period");
        let period = ui.add(
            control,
            SpinBox::new(PERIOD_MIN, PERIOD_MAX, PERIOD_DEFAULT)
                .step(1.0)
                .suffix(" s"),
            Layout::default().align_self(rot_ui::Align::Start),
        );
        let steam = ui.add(
            col,
            Checkbox::new("Steam Guard code", false),
            Layout::default(),
        );
        caption(ui, col, "Current code");
        let preview = ui.add(col, Label::new(""), Layout::default());
        let error = ui.add(
            col,
            Label::new("").tone(Tone::Urgent).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(error, true);
        ui.set_focus(Some(input.id()));
        let c = Controls {
            input,
            algorithm,
            digits,
            period,
            steam,
            preview,
            error,
        };
        self.adopt(ui, &c);
        self.controls = Some(c);
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        let Some(c) = self.controls.take() else {
            return LogicOut::Pass;
        };
        let out = match e {
            Event::Changed(w) if *w == c.input.id() => {
                self.adopt(ui, &c);
                LogicOut::Handled
            }
            Event::Changed(w) | Event::Toggled(w, _) | Event::SelectionChanged(w, _)
                if [c.algorithm.id(), c.digits.id(), c.period.id(), c.steam.id()].contains(w) =>
            {
                self.sync(ui, &c);
                LogicOut::Handled
            }
            _ => LogicOut::Pass,
        };
        self.controls = Some(c);
        out
    }

    fn finish(&mut self, ui: &mut Ui, _button: u32) -> Finish {
        let Some(c) = self.controls.as_ref() else {
            return Finish::Close(Vec::new());
        };
        match self.current(ui, c) {
            Some(spec) => {
                Finish::Close(vec![(URI.to_string(), Value::Text(otp::to_otpauth(&spec)))])
            }
            None => {
                ui.update(c.error, |l| {
                    l.set_text("That is not a valid one-time password secret.")
                });
                ui.set_hidden(c.error, false);
                Finish::Stay
            }
        }
    }
}

impl Secrets {
    pub(crate) fn totp_setup_open(&mut self, ui: &mut Ui, current: Option<&Secret>) {
        let logic = Setup {
            initial: current.map(|s| s.expose().to_string()).unwrap_or_default(),
            base: None,
            controls: None,
        };
        let spec = DialogSpec::with_logic("One-time password", Box::new(logic))
            .width(DialogWidth::Normal)
            .button(DialogButton::new(
                dialogs::CANCEL,
                "Cancel",
                ButtonRole::Cancel,
            ))
            .button(DialogButton::new(dialogs::OK, "Use", ButtonRole::Primary));
        self.open(ui, spec, Pending::TotpSetup);
    }

    pub(crate) fn totp_setup_done(&mut self, ui: &mut Ui, r: &mut DialogResult) {
        if r.is(dialogs::OK)
            && let Some(uri) = r.take_text(URI)
        {
            self.editor_set_otp(ui, Some(Secret::new(uri)));
        }
    }
}
