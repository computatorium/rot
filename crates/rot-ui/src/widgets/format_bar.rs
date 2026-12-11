use rot_text::Align;
use rot_theme::Rgba;

use crate::dialog::{ButtonRole, DialogButton, DialogSpec, DialogWidth};
use crate::layout::{Layout, Space};
use crate::textarea::{Format, FormatState, ListKind, SizeStep};
use crate::ui::Ui;
use crate::widget::{Container, Event, Id, WidgetId};

use super::{ColorButton, ComboBox, FontPicker, ToolItem, Toolbar};

const LINK_OK: u32 = 1;
const LINK_CANCEL: u32 = 2;
const LINK_KEY: &str = "url";

pub const FORMAT_COMMANDS: [(&str, &str); 13] = [
    ("bold", "Bold"),
    ("italic", "Italic"),
    ("underline", "Underline"),
    ("strike", "Strikethrough"),
    ("align_left", "Align left"),
    ("align_center", "Centre"),
    ("align_right", "Align right"),
    ("bullet_list", "Bulleted list"),
    ("number_list", "Numbered list"),
    ("check_list", "Checklist"),
    ("toggle_check", "Toggle check"),
    ("link", "Link\u{2026}"),
    ("clear_format", "Clear formatting"),
];

struct LinkTag;

pub fn format_command(name: &str) -> Option<Format> {
    Some(match name {
        "bold" => Format::Bold,
        "italic" => Format::Italic,
        "underline" => Format::Underline,
        "strike" => Format::Strike,
        "align_left" => Format::Align(Align::Start),
        "align_center" => Format::Align(Align::Center),
        "align_right" => Format::Align(Align::End),
        "bullet_list" => Format::List(ListKind::Bullet),
        "number_list" => Format::List(ListKind::Number),
        "check_list" => Format::List(ListKind::Check { done: false }),
        "toggle_check" => Format::ToggleCheck,
        "clear_format" => Format::Clear,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug)]
pub struct FormatBar {
    row: Id<Container>,
    tools: Id<Toolbar>,
    font: Id<FontPicker>,
    size: Id<ComboBox>,
    color: Id<ColorButton>,
    highlight: Id<ColorButton>,
}

fn tool_items(s: &FormatState) -> Vec<ToolItem> {
    let st = &s.style;
    let item = |cmd: &str, label: &str, icon: &str, on: bool| {
        ToolItem::new(cmd, label)
            .icon(icon)
            .tooltip(label)
            .toggle(on)
    };
    vec![
        item("bold", "Bold", "format-text-bold", st.bold),
        item("italic", "Italic", "format-text-italic", st.italic),
        item(
            "underline",
            "Underline",
            "format-text-underline",
            st.underline,
        ),
        item(
            "strike",
            "Strikethrough",
            "format-text-strikethrough",
            st.strike,
        ),
        ToolItem::separator(),
        item(
            "align_left",
            "Align left",
            "format-justify-left",
            s.para.align == Align::Start,
        ),
        item(
            "align_center",
            "Centre",
            "format-justify-center",
            s.para.align == Align::Center,
        ),
        item(
            "align_right",
            "Align right",
            "format-justify-right",
            s.para.align == Align::End,
        ),
        ToolItem::separator(),
        item(
            "bullet_list",
            "Bulleted list",
            "view-list-bullet-symbolic",
            s.para.list == ListKind::Bullet,
        ),
        item(
            "number_list",
            "Numbered list",
            "view-list-ordered-symbolic",
            s.para.list == ListKind::Number,
        ),
        item(
            "check_list",
            "Checklist",
            "checkbox-checked-symbolic",
            matches!(s.para.list, ListKind::Check { .. }),
        ),
        ToolItem::separator(),
        ToolItem::new("link", "Link")
            .icon("insert-link")
            .tooltip("Link\u{2026}"),
        ToolItem::new("clear_format", "Clear")
            .icon("edit-clear")
            .tooltip("Clear formatting"),
    ]
}

fn size_index(s: SizeStep) -> usize {
    SizeStep::ALL
        .iter()
        .position(|x| *x == s)
        .unwrap_or_default()
}

impl FormatBar {
    pub fn new(ui: &mut Ui, parent: impl Into<WidgetId>, state: &FormatState) -> FormatBar {
        let row = ui.add(
            parent,
            Container::new(),
            Layout::row().wrap().gap(Space::Sm),
        );
        let tools = ui.add(row, Toolbar::new(tool_items(state)), Layout::default());
        let (family, fg, mark) = {
            let t = ui.theme();
            (
                t.tokens.typography.document_family.clone(),
                t.tokens.colors.text,
                t.tokens.colors.warning,
            )
        };
        let font = ui.add(row, FontPicker::new(family), Layout::default());
        let size = ui.add(
            row,
            ComboBox::new(
                SizeStep::ALL.iter().map(|s| s.label()),
                Some(size_index(state.style.size)),
            ),
            Layout::default(),
        );
        let color = ui.add(row, ColorButton::new(fg), Layout::default());
        let highlight = ui.add(row, ColorButton::new(mark), Layout::default());
        let bar = FormatBar {
            row,
            tools,
            font,
            size,
            color,
            highlight,
        };
        bar.sync(ui, state);
        bar
    }

    pub fn id(&self) -> Id<Container> {
        self.row
    }

    pub fn sync(&self, ui: &mut Ui, s: &FormatState) {
        let (doc_family, fg, mark) = {
            let t = ui.theme();
            (
                t.tokens.typography.document_family.clone(),
                t.tokens.colors.text,
                t.tokens.colors.warning,
            )
        };
        let items = tool_items(s);
        ui.update(self.tools, |t| {
            if t.items() == items.as_slice() {
                false
            } else {
                t.set_items(items)
            }
        });
        let family = s.style.family.as_deref().unwrap_or(&doc_family).to_string();
        ui.update(self.font, |f| f.set_value(&family));
        ui.update(self.size, |c| c.set_value(Some(size_index(s.style.size))));
        ui.update(self.color, |c| c.set_value(s.style.color.unwrap_or(fg)));
        ui.update(self.highlight, |c| {
            c.set_value(s.style.highlight.unwrap_or(mark))
        });
    }

    pub fn link_dialog(&self, ui: &mut Ui, current: Option<&str>) {
        let spec = DialogSpec::new("Link", crate::dialog::DialogBody::Text(String::new()))
            .text_field(LINK_KEY, "Address", current.unwrap_or_default())
            .button(DialogButton::new(LINK_CANCEL, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(LINK_OK, "Set link", ButtonRole::Primary))
            .width(DialogWidth::Normal);
        ui.open_dialog_tagged(spec, LinkTag);
    }

    pub fn event(&self, ui: &mut Ui, e: &Event, link: Option<&str>) -> Option<Format> {
        match e {
            Event::Command(c) if c == "link" => {
                self.link_dialog(ui, link);
                None
            }
            Event::Command(c) => format_command(c),
            Event::DialogClosed(id, r) => {
                ui.take_dialog_tag::<LinkTag>(*id)?;
                r.is(LINK_OK).then(|| {
                    let url = r.text(LINK_KEY).unwrap_or_default().trim().to_string();
                    Format::Link((!url.is_empty()).then_some(url))
                })
            }
            Event::Changed(w) if *w == self.font.id => {
                let doc = ui.theme().tokens.typography.document_family.clone();
                let v = ui.get(self.font)?.value().to_string();
                Some(Format::Family((v != doc).then_some(v)))
            }
            Event::Changed(w) if *w == self.color.id => {
                let fg = ui.theme().tokens.colors.text;
                let c = ui.get(self.color)?.value();
                Some(Format::Color(colour_or_none(c, fg)))
            }
            Event::Changed(w) if *w == self.highlight.id => {
                Some(Format::Highlight(Some(ui.get(self.highlight)?.value())))
            }
            Event::SelectionChanged(w, i) if *w == self.size.id => {
                SizeStep::ALL.get(*i).copied().map(Format::Size)
            }
            _ => None,
        }
    }
}

fn colour_or_none(c: Rgba, base: Rgba) -> Option<Rgba> {
    (c != base).then_some(c)
}
