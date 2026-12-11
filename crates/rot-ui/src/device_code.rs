use crate::Tone;
use crate::auth::text_role;
use crate::dialog::{
    ButtonRole, DialogButton, DialogLogic, DialogSpec, DialogWidth, Finish, LogicOut,
};
use crate::layout::{Align, Layout, Space};
use crate::ui::Ui;
use crate::widget::{Container, Event, Id, WidgetId};
use crate::widgets::{Button, Label};
use rot_theme::TextRole;

pub const DEVICE_CANCEL: u32 = 0;
const DEVICE_COPY: u32 = 1;
const DEVICE_BROWSER: u32 = 2;

pub struct DeviceCode {
    title: String,
    page: String,
    code: String,
    browser_url: Option<String>,
}

impl DeviceCode {
    pub fn new(
        title: impl Into<String>,
        page: impl Into<String>,
        code: impl Into<String>,
    ) -> DeviceCode {
        DeviceCode {
            title: title.into(),
            page: page.into(),
            code: code.into(),
            browser_url: None,
        }
    }

    pub fn browser(mut self, url: impl Into<String>) -> DeviceCode {
        self.browser_url = Some(url.into());
        self
    }

    pub fn spec(self) -> DialogSpec {
        let browser = self.browser_url.is_some();
        let logic = Logic {
            page: self.page,
            code: self.code,
            browser_url: self.browser_url,
            note: None,
        };
        let spec = DialogSpec::with_logic(self.title, Box::new(logic))
            .width(DialogWidth::Normal)
            .button(DialogButton::new(
                DEVICE_CANCEL,
                "Cancel",
                ButtonRole::Cancel,
            ))
            .button(DialogButton::new(
                DEVICE_COPY,
                "Copy code",
                ButtonRole::Secondary,
            ));
        if browser {
            spec.button(DialogButton::new(
                DEVICE_BROWSER,
                "Sign in with browser",
                ButtonRole::Primary,
            ))
        } else {
            spec
        }
    }
}

struct Logic {
    page: String,
    code: String,
    browser_url: Option<String>,
    note: Option<Id<Label>>,
}

impl DialogLogic for Logic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let column = ui.add(
            body,
            Container::new(),
            Layout::column().gap(Space::Md).align(Align::Center),
        );
        ui.add(
            column,
            Label::new(format!("Go to {} and enter this code", self.page)).wrap(true),
            Layout::default(),
        );
        let code = ui.add(column, Label::new(self.code.as_str()), Layout::default());
        text_role(ui, code, TextRole::Heading);
        let note = ui.add(
            column,
            Label::new("This window closes when you are signed in.").tone(Tone::Muted),
            Layout::default(),
        );
        self.note = Some(note);
    }

    fn event(&mut self, _ui: &mut Ui, _e: &Event) -> LogicOut {
        LogicOut::Pass
    }

    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish {
        match button {
            DEVICE_COPY => {
                ui.set_clipboard(crate::ClipData::text(self.code.as_str()));
                Finish::Stay
            }
            DEVICE_BROWSER => {
                if let Some(url) = &self.browser_url
                    && let Err(e) = rot_desktop::launch::open_uri(url)
                    && let Some(note) = self.note
                {
                    let text = format!("Cannot open the browser: {e}");
                    ui.update(note, |l| l.set_text(text));
                }
                Finish::Stay
            }
            _ => Finish::Close(Vec::new()),
        }
    }
}
