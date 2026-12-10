use crate::dialog::{ButtonRole, DialogButton, DialogLogic, DialogSpec, Finish, LogicOut};
use crate::layout::{Align, Layout, Space};
use crate::ui::Ui;
use crate::widget::{Event, Id, WidgetId};
use crate::widgets::{Button, ButtonStyle, Icon, Label};
use crate::{Container, Span, TextRole, Tone};

#[derive(Clone, Copy, Debug)]
pub struct About {
    pub name: &'static str,
    pub icon: &'static str,
    pub version: &'static str,
    pub licence: &'static str,
    pub website: &'static str,
    pub description: &'static str,
    pub authors: &'static str,
}

#[macro_export]
macro_rules! about {
    ($name:expr, $icon:expr) => {
        $crate::About {
            name: $name,
            icon: $icon,
            version: env!("CARGO_PKG_VERSION"),
            licence: env!("CARGO_PKG_LICENSE"),
            website: env!("CARGO_PKG_REPOSITORY"),
            description: env!("CARGO_PKG_DESCRIPTION"),
            authors: env!("CARGO_PKG_AUTHORS"),
        }
    };
}

const CLOSE: u32 = 0;

struct AboutLogic {
    about: About,
    site: Option<Id<Button>>,
}

impl DialogLogic for AboutLogic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let a = self.about;
        let m = ui.theme().metrics;
        let heading = ui.theme().role_style(TextRole::Heading).clone();
        let column = ui.add(
            body,
            Container::new(),
            Layout::column().gap(Space::Sm).align(Align::Center),
        );
        ui.add(column, Icon::named(a.icon, m.icon_xl2), Layout::default());
        ui.add(
            column,
            Label::new(a.name).spans(vec![
                Span::new(0..a.name.len())
                    .size(heading.size)
                    .weight(heading.weight),
            ]),
            Layout::default(),
        );
        ui.add(
            column,
            Label::new(format!("Version {}", a.version)).tone(Tone::Muted),
            Layout::default(),
        );
        ui.add(
            column,
            Label::new(a.description)
                .wrap(true)
                .align(rot_text::Align::Center),
            Layout::default(),
        );
        ui.add(
            column,
            Label::new(format!("Licensed under {}", a.licence)).tone(Tone::Muted),
            Layout::default(),
        );
        self.site = Some(ui.add(
            column,
            Button::new(a.website).style(ButtonStyle::Compact),
            Layout::default(),
        ));
        let credits = a.authors.replace(':', ", ");
        if !credits.is_empty() {
            ui.add(
                column,
                Label::new(format!("Created by {credits}"))
                    .tone(Tone::Muted)
                    .wrap(true)
                    .align(rot_text::Align::Center),
                Layout::default(),
            );
        }
    }

    fn event(&mut self, _ui: &mut Ui, e: &Event) -> LogicOut {
        match e {
            Event::Clicked(w) if self.site.is_some_and(|s| s.id() == *w) => {
                if let Err(err) = rot_desktop::launch::open_uri(self.about.website) {
                    eprintln!("rot: {err:#}");
                }
                LogicOut::Handled
            }
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, _ui: &mut Ui, _button: u32) -> Finish {
        Finish::Close(Vec::new())
    }
}

pub fn about_dialog(about: &About) -> DialogSpec {
    DialogSpec::with_logic(
        format!("About {}", about.name),
        Box::new(AboutLogic {
            about: *about,
            site: None,
        }),
    )
    .button(DialogButton::new(CLOSE, "Close", ButtonRole::Cancel))
}
