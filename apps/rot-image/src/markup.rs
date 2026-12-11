use rot_ui::marks::{Redaction, Tool};
use rot_ui::{
    Align, Checkbox, ColorButton, Container, FontPicker, Id, Label, Layout, MarkStyle,
    Rgba, Space, SpinBox, ToolItem, Toolbar, Ui, WidgetId,
};

const SIZE_MAX: f64 = 2000.0;
const SIZE_DIVISOR: u32 = 200;
const HIGHLIGHT_ALPHA: u8 = 140;

pub struct Bar {
    row: Id<Container>,
    tools: Id<Toolbar>,
    stroke: Id<ColorButton>,
    fill: Id<ColorButton>,
    size: Id<SpinBox>,
    font: Id<FontPicker>,
    pixelate: Id<Checkbox>,
}

pub fn command(tool: Tool) -> &'static str {
    match tool {
        Tool::Select => "tool_select",
        Tool::Arrow => "tool_arrow",
        Tool::Line => "tool_line",
        Tool::Rect => "tool_rect",
        Tool::Ellipse => "tool_ellipse",
        Tool::Pen => "tool_pen",
        Tool::Text => "tool_text",
        Tool::Highlight => "tool_highlight",
        Tool::Redact => "tool_redact",
    }
}

pub fn tool_of(cmd: &str) -> Option<Tool> {
    Tool::ALL.into_iter().find(|t| command(*t) == cmd)
}

fn icon(tool: Tool) -> &'static str {
    match tool {
        Tool::Select => "edit-select",
        Tool::Arrow => "go-up-right",
        Tool::Line => "draw-line",
        Tool::Rect => "draw-rectangle",
        Tool::Ellipse => "draw-ellipse",
        Tool::Pen => "draw-freehand",
        Tool::Text => "draw-text",
        Tool::Highlight => "format-text-highlight",
        Tool::Redact => "applications-graphics",
    }
}

pub fn default_size(w: u32, h: u32) -> f32 {
    (w.max(h) / SIZE_DIVISOR).max(2) as f32
}

impl Bar {
    pub fn build(ui: &mut Ui, parent: impl Into<WidgetId>) -> Bar {
        let c = ui.theme().tokens.colors.clone();
        let row = ui.add(
            parent,
            Container::new(),
            Layout::row()
                .gap(Space::Sm)
                .pad(Space::Sm)
                .align(Align::Center),
        );
        let items = Tool::ALL
            .into_iter()
            .map(|t| {
                ToolItem::new(command(t), t.label())
                    .icon(icon(t))
                    .tooltip(t.label())
                    .toggle(t == Tool::Select)
            })
            .collect();
        let tools = ui.add(row, Toolbar::new(items), Layout::default());
        ui.add(row, Label::new("Colour"), Layout::default());
        let stroke = ui.add(row, ColorButton::new(c.urgent).alpha(true), Layout::default());
        ui.add(row, Label::new("Fill"), Layout::default());
        let clear = Rgba { a: 0, ..c.urgent };
        let fill = ui.add(row, ColorButton::new(clear).alpha(true), Layout::default());
        ui.add(row, Label::new("Size"), Layout::default());
        let size = ui.add(
            row,
            SpinBox::new(1.0, SIZE_MAX, 4.0).step(1.0).suffix(" px"),
            Layout::default(),
        );
        let font = ui.add(row, FontPicker::new(""), Layout::default());
        let pixelate = ui.add(row, Checkbox::new("Pixelate", true), Layout::default());
        ui.set_hidden(row, true);
        Bar {
            row,
            tools,
            stroke,
            fill,
            size,
            font,
            pixelate,
        }
    }

    pub fn owns(&self, w: WidgetId) -> bool {
        [
            self.stroke.id(),
            self.fill.id(),
            self.size.id(),
            self.font.id(),
            self.pixelate.id(),
        ]
        .contains(&w)
    }

    pub fn style(&self, ui: &Ui) -> MarkStyle {
        let stroke = ui
            .get(self.stroke)
            .map_or(ui.theme().tokens.colors.urgent, ColorButton::value);
        let fill = ui
            .get(self.fill)
            .map(ColorButton::value)
            .filter(|c| c.a > 0);
        MarkStyle {
            stroke,
            fill,
            size: ui.get(self.size).map_or(2.0, |s| s.value() as f32),
            font: ui
                .get(self.font)
                .map_or_else(String::new, |f| f.value().to_string()),
            redaction: if ui.get(self.pixelate).is_none_or(Checkbox::value) {
                Redaction::Pixelate
            } else {
                Redaction::Blur
            },
        }
    }

    pub fn show_style(&self, ui: &mut Ui, s: &MarkStyle) {
        ui.update(self.stroke, |b| b.set_value(s.stroke));
        let none = Rgba { a: 0, ..s.stroke };
        ui.update(self.fill, |b| b.set_value(s.fill.unwrap_or(none)));
        ui.update(self.size, |b| b.set_value(f64::from(s.size)));
        ui.update(self.font, |f| f.set_value(&s.font));
        ui.update(self.pixelate, |c| {
            c.set_value(s.redaction == Redaction::Pixelate)
        });
    }

    pub fn show_tool(&self, ui: &mut Ui, tool: Tool) {
        for t in Tool::ALL {
            ui.update(self.tools, |b| b.set_checked(command(t), t == tool));
        }
    }

    pub fn pick_tool(&self, ui: &mut Ui, tool: Tool) {
        self.show_tool(ui, tool);
        if tool == Tool::Select {
            return;
        }
        let (warning, ink) = {
            let c = &ui.theme().tokens.colors;
            (c.warning, c.urgent)
        };
        let highlight = Rgba {
            a: HIGHLIGHT_ALPHA,
            ..warning
        };
        let current = ui.get(self.stroke).map(ColorButton::value);
        if tool == Tool::Highlight && current == Some(ink) {
            ui.update(self.stroke, |b| b.set_value(highlight));
        } else if tool != Tool::Highlight && current == Some(highlight) {
            ui.update(self.stroke, |b| b.set_value(ink));
        }
    }

    pub fn open(&self, ui: &mut Ui, size: f32) {
        ui.update(self.size, |s| s.set_value(f64::from(size)));
        ui.set_hidden(self.row, false);
    }

    pub fn close(&self, ui: &mut Ui) {
        ui.set_hidden(self.row, true);
    }
}
