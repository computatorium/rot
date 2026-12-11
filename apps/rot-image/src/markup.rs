use crate::cmd::Command;
use rot_ui::marks::{Mark, Redaction, Shape, Tool};
use rot_ui::{
    Align, ColorButton, ComboBox, Container, FontPicker, Id, Label, Layout, MarkStyle, Rgba, Space,
    SpinBox, ToolItem, Toolbar, Ui, WidgetId,
};

const REDACTIONS: [(Redaction, &str); 3] = [
    (Redaction::Solid, "Solid"),
    (Redaction::Pixelate, "Pixelate"),
    (Redaction::Blur, "Blur"),
];
const SIZE_MAX: f64 = 2000.0;
const SIZE_DIVISOR: u32 = 200;
const HIGHLIGHT_ALPHA: u8 = 140;

pub struct Bar {
    row: Id<Container>,
    tools: Id<Toolbar>,
    stroke: Id<ColorButton>,
    fill: Id<ColorButton>,
    size: Id<SpinBox>,
    font_label: Id<Label>,
    font: Id<FontPicker>,
    redaction_label: Id<Label>,
    redaction: Id<ComboBox>,
}

fn command(tool: Tool) -> Command {
    match tool {
        Tool::Select => Command::ToolSelect,
        Tool::Arrow => Command::ToolArrow,
        Tool::Line => Command::ToolLine,
        Tool::Rect => Command::ToolRect,
        Tool::Ellipse => Command::ToolEllipse,
        Tool::Pen => Command::ToolPen,
        Tool::Text => Command::ToolText,
        Tool::Highlight => Command::ToolHighlight,
        Tool::Redact => Command::ToolRedact,
    }
}

fn icon(tool: Tool) -> &'static str {
    match tool {
        Tool::Select => "edit-select-symbolic",
        Tool::Arrow => "go-up-right-symbolic",
        Tool::Line => "draw-line-symbolic",
        Tool::Rect => "draw-rectangle-symbolic",
        Tool::Ellipse => "draw-ellipse-symbolic",
        Tool::Pen => "draw-freehand-symbolic",
        Tool::Text => "draw-text-symbolic",
        Tool::Highlight => "format-text-highlight-symbolic",
        Tool::Redact => "applications-graphics",
    }
}

fn shape_tool(shape: &Shape) -> Tool {
    match shape {
        Shape::Arrow(_) => Tool::Arrow,
        Shape::Line(_) => Tool::Line,
        Shape::Rect(_) => Tool::Rect,
        Shape::Ellipse(_) => Tool::Ellipse,
        Shape::Pen(_) => Tool::Pen,
        Shape::Text(_) => Tool::Text,
        Shape::Highlight(_) => Tool::Highlight,
        Shape::Redact(..) => Tool::Redact,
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
        let stroke = ui.add(
            row,
            ColorButton::new(c.urgent).alpha(true),
            Layout::default(),
        );
        ui.add(row, Label::new("Fill"), Layout::default());
        let clear = Rgba { a: 0, ..c.urgent };
        let fill = ui.add(row, ColorButton::new(clear).alpha(true), Layout::default());
        ui.add(row, Label::new("Size"), Layout::default());
        let size = ui.add(
            row,
            SpinBox::new(1.0, SIZE_MAX, 4.0).step(1.0).suffix(" px"),
            Layout::default(),
        );
        let font_label = ui.add(row, Label::new("Font"), Layout::default());
        let font = ui.add(row, FontPicker::new(""), Layout::default());
        let redaction_label = ui.add(row, Label::new("Style"), Layout::default());
        let redaction = ui.add(
            row,
            ComboBox::new(REDACTIONS.map(|r| r.1), Some(0)),
            Layout::default(),
        );
        ui.set_hidden(row, true);
        let bar = Bar {
            row,
            tools,
            stroke,
            fill,
            size,
            font_label,
            font,
            redaction_label,
            redaction,
        };
        bar.show_options(ui, Tool::Select);
        bar
    }

    pub fn owns(&self, w: WidgetId) -> bool {
        [
            self.stroke.id(),
            self.fill.id(),
            self.size.id(),
            self.font.id(),
            self.redaction.id(),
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
            redaction: ui
                .get(self.redaction)
                .and_then(ComboBox::value)
                .and_then(|i| REDACTIONS.get(i))
                .map_or(Redaction::Solid, |r| r.0),
        }
    }

    fn show_options(&self, ui: &mut Ui, tool: Tool) {
        let text = tool == Tool::Text;
        let redact = tool == Tool::Redact;
        ui.set_hidden(self.font_label, !text);
        ui.set_hidden(self.font, !text);
        ui.set_hidden(self.redaction_label, !redact);
        ui.set_hidden(self.redaction, !redact);
    }

    pub fn show_mark(&self, ui: &mut Ui, mark: &Mark) {
        self.show_options(ui, shape_tool(&mark.shape));
    }

    pub fn show_style(&self, ui: &mut Ui, s: &MarkStyle) {
        ui.update(self.stroke, |b| b.set_value(s.stroke));
        let none = Rgba { a: 0, ..s.stroke };
        ui.update(self.fill, |b| b.set_value(s.fill.unwrap_or(none)));
        ui.update(self.size, |b| b.set_value(f64::from(s.size)));
        ui.update(self.font, |f| f.set_value(&s.font));
        let at = REDACTIONS.iter().position(|r| r.0 == s.redaction);
        ui.update(self.redaction, |c| c.set_value(at));
    }

    pub fn show_tool(&self, ui: &mut Ui, tool: Tool) {
        self.show_options(ui, tool);
        for t in Tool::ALL {
            ui.update(self.tools, |b| b.set_checked(command(t).name(), t == tool));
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
