use rot_ui::StatusReport;
use std::time::Duration;

use rot_kdbx::{Association, AutoType};
use rot_ui::{
    Align, Button, ButtonStyle, Checkbox, Container, Id, Layout, Space, TextInput, Ui, WidgetId,
};
use rot_vault::autotype::DEFAULT_SEQUENCE;

use super::Secrets;
use super::keyform::caption;
use crate::worker::Req;

const ICON_ADD: &str = "list-add-symbolic;list-add";
const ICON_REMOVE: &str = "list-remove-symbolic;edit-delete-symbolic";
const ICON_HELP: &str = "dialog-information-symbolic;help-about-symbolic";
const HELP: &str = "Type text as written. Placeholders: {USERNAME} {PASSWORD} {TOTP} {URL} {TITLE} {NOTES} {TAB} {ENTER} {SPACE} {DELAY 500} {CLEARFIELD}. Leave this empty to use the folder's sequence or the default.";

struct AssociationRow {
    row: Id<Container>,
    window: Id<TextInput>,
    sequence: Id<TextInput>,
    remove: Id<Button>,
}

pub struct AutotypeForm {
    enable: Id<Checkbox>,
    sequence: Id<TextInput>,
    rows: Id<Container>,
    add: Id<Button>,
    items: Vec<AssociationRow>,
    base: AutoType,
}

fn row_layout() -> Layout {
    Layout::row().gap(Space::Sm).align(Align::Center)
}

fn text_of(ui: &Ui, id: Id<TextInput>) -> String {
    ui.get(id)
        .map(|t| t.value().trim().to_string())
        .unwrap_or_default()
}

impl AutotypeForm {
    pub fn build(ui: &mut Ui, body: Id<Container>) -> AutotypeForm {
        caption(ui, body, "Auto-type");
        let enable = ui.add(
            body,
            Checkbox::new("Allow typing this item into other windows", true),
            Layout::default(),
        );
        let line = ui.add(body, Container::new(), row_layout());
        let sequence = ui.add(
            line,
            TextInput::new().placeholder(DEFAULT_SEQUENCE),
            Layout::default().grow(1.0),
        );
        ui.add(
            line,
            Button::icon(ICON_HELP)
                .style(ButtonStyle::Compact)
                .tooltip(HELP),
            Layout::default(),
        );
        caption(ui, body, "Windows that use a different sequence");
        let rows = ui.add(
            body,
            Container::new(),
            Layout::column().gap(Space::Sm).align(Align::Stretch),
        );
        let add = ui.add(
            body,
            Button::icon(ICON_ADD)
                .caption("Add window")
                .style(ButtonStyle::Compact),
            Layout::default().align_self(Align::Start),
        );
        AutotypeForm {
            enable,
            sequence,
            rows,
            add,
            items: Vec::new(),
            base: AutoType::default(),
        }
    }

    fn add_row(&mut self, ui: &mut Ui, a: &Association) {
        let row = ui.add(self.rows, Container::new(), row_layout());
        let window = ui.add(
            row,
            TextInput::new()
                .with_value(a.window.as_str())
                .placeholder("Window title, * matches anything"),
            Layout::default().grow(1.0),
        );
        let sequence = ui.add(
            row,
            TextInput::new()
                .with_value(a.sequence.as_str())
                .placeholder("Sequence"),
            Layout::default().grow(1.0),
        );
        let remove = ui.add(
            row,
            Button::icon(ICON_REMOVE)
                .style(ButtonStyle::Compact)
                .tooltip("Remove window"),
            Layout::default(),
        );
        self.items.push(AssociationRow {
            row,
            window,
            sequence,
            remove,
        });
    }

    pub fn fill(&mut self, ui: &mut Ui, at: &AutoType) {
        ui.update(self.enable, |c| c.set_value(at.enabled));
        ui.update(self.sequence, |t| t.set_value(at.default_sequence.clone()));
        for item in self.items.drain(..) {
            ui.remove(item.row);
        }
        for a in &at.associations {
            self.add_row(ui, a);
        }
        self.base = at.clone();
    }

    pub fn collect(&self, ui: &Ui) -> AutoType {
        let mut at = self.base.clone();
        at.enabled = ui.get(self.enable).is_some_and(Checkbox::value);
        at.default_sequence = text_of(ui, self.sequence);
        at.associations = self
            .items
            .iter()
            .map(|i| Association {
                window: text_of(ui, i.window),
                sequence: text_of(ui, i.sequence),
            })
            .filter(|a| !a.window.is_empty())
            .collect();
        at
    }

    pub fn click(&mut self, ui: &mut Ui, w: WidgetId) -> bool {
        if w == self.add.id() {
            self.add_row(ui, &Association::default());
            return true;
        }
        match self.items.iter().position(|i| i.remove.id() == w) {
            Some(i) => {
                let item = self.items.remove(i);
                ui.remove(item.row);
                true
            }
            None => false,
        }
    }

    pub fn clear(&mut self, ui: &mut Ui) {
        self.fill(ui, &AutoType::default());
    }
}

impl Secrets {
    pub(crate) fn autotype_selected(&mut self, ui: &mut Ui) {
        if !self.vault_ready(ui) {
            return;
        }
        let Some(id) = self.vault.selected else {
            self.say(ui, "Select an item to type first.");
            return;
        };
        let delay = Duration::from_millis(u64::from(self.config.autotype.delay_ms));
        self.vault_send(ui, Req::AutoType { id, delay });
    }
}
