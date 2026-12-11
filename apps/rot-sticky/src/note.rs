use rot_ui::{
    Align, Anchor, Container, Edge, Elide, Extent, FormatBar, Id, KeyboardMode, Label, Layer,
    LayerSpec, Layout, LookOverride, Metrics, Paper, PointerArea, Space, SurfaceId, TextArea,
    TextRole, Tokens, Tone, Ui, WidgetId, WindowSpec,
};

use crate::store::{Note, Place};

pub const TAG_STRIP: u64 = 1;
pub const TAG_GRIP: u64 = 2;

const NAMESPACE: &str = "rot-sticky";

pub struct View {
    pub surface: SurfaceId,
    pub output: String,
    pub place: Place,
    pub text: Id<TextArea>,
    pub bar: FormatBar,
    pub bar_shown: bool,
    strip: Id<Container>,
    title: Id<Label>,
    body: Id<Container>,
}

pub struct Parts {
    text: Id<TextArea>,
    bar: FormatBar,
    strip: Id<Container>,
    title: Id<Label>,
    body: Id<Container>,
}

pub fn strip_px(m: &Metrics) -> u32 {
    rot_base::px(m.bar_h, 1.0).max(1) as u32
}

pub fn default_place(m: &Metrics, index: usize) -> Place {
    let step = rot_base::px(m.bar_h, 1.0) * i32::try_from(index % 8).unwrap_or_default();
    let edge = rot_base::px(m.xxl, 1.0);
    Place {
        x: edge + step,
        y: edge + step,
        w: rot_base::px(m.note.0, 1.0).max(1) as u32,
        h: rot_base::px(m.note.1, 1.0).max(1) as u32,
    }
}

pub fn min_size(m: &Metrics) -> (u32, u32) {
    let side = rot_base::px(m.control_h * 3.0, 1.0).max(1) as u32;
    (side, side + strip_px(m))
}

pub fn layer(m: &Metrics, note: &Note, place: Place) -> LayerSpec {
    LayerSpec {
        namespace: NAMESPACE.into(),
        layer: if note.float {
            Layer::Top
        } else {
            Layer::Bottom
        },
        anchor: Anchor {
            top: true,
            left: true,
            bottom: false,
            right: false,
        },
        width: Extent::Px(place.w),
        height: Extent::Px(if note.collapsed { strip_px(m) } else { place.h }),
        margin_top: Extent::Px(u32::try_from(place.y).unwrap_or_default()),
        margin_right: 0,
        margin_bottom: 0,
        margin_left: place.x,
        keyboard: KeyboardMode::OnDemand,
        exclusive_zone: 0,
        opaque: false,
    }
}

pub fn window(m: &Metrics, note: &Note, place: Place) -> WindowSpec {
    WindowSpec::layer("Note", layer(m, note, place))
}

pub fn build(tokens: &Tokens, note: &Note) -> (Ui, Parts) {
    let mut ui = Ui::new(tokens);
    let root = ui.root();
    ui.set_layout(root, Layout::column());
    let strip_h = ui.theme().metrics.bar_h;
    let area = ui.add(
        root,
        PointerArea::new(TAG_STRIP).claim_left(true),
        Layout::column().height(strip_h),
    );
    let strip = ui.add(
        area,
        Container::with_background(),
        Layout::row()
            .grow(1.0)
            .align(Align::Center)
            .pad_xy(Space::Sm, Space::None),
    );
    let title = ui.add(
        strip,
        Label::new(note.title()).elide(Elide::End).tone(Tone::Muted),
        Layout::default().grow(1.0),
    );
    ui.set_look(
        title,
        LookOverride {
            text: Some(TextRole::Caption),
            ..LookOverride::default()
        },
    );
    let body = ui.add(root, Container::new(), Layout::column().grow(1.0));
    let text = ui.add(
        body,
        TextArea::new()
            .rich(true)
            .mono(false)
            .wrap(true)
            .highlight_line(false)
            .auto_indent(false)
            .label("Note"),
        Layout::default().grow(1.0),
    );
    ui.update(text, |t| t.set_rich_text(&note.body));
    let state = ui.get(text).map(TextArea::format_state).unwrap_or_default();
    let bar = FormatBar::new(&mut ui, body, &state);
    ui.set_hidden(bar.id(), true);
    let foot = ui.add(body, Container::new(), Layout::row().height(strip_h));
    ui.add(foot, Container::new(), Layout::default().grow(1.0));
    ui.add(
        foot,
        PointerArea::new(TAG_GRIP).claim_left(true),
        Layout::default().width(strip_h),
    );
    ui.set_focus(Some(text.into()));
    (
        ui,
        Parts {
            text,
            bar,
            strip,
            title,
            body,
        },
    )
}

impl Parts {
    pub fn into_view(self, surface: SurfaceId, output: String, place: Place) -> View {
        View {
            surface,
            output,
            place,
            text: self.text,
            bar: self.bar,
            bar_shown: false,
            strip: self.strip,
            title: self.title,
            body: self.body,
        }
    }
}

pub fn style(ui: &mut Ui, v: &View, paper: Paper, translucent: bool) {
    ui.set_app_style(move |t| {
        let ink = t.tokens.paper(paper);
        let bg = if translucent { ink.glass } else { ink.paper };
        t.window.bg = Some(bg);
        t.window.fg = ink.text;
        t.window.muted = ink.muted;
        t.label.fg = ink.text;
        t.label.muted = ink.muted;
        t.editor.bg = None;
        t.editor.fg = ink.text;
        t.editor.muted = ink.muted;
        t.editor.selection_soft = ink.selection;
        t.editor.selection_quiet = ink.selection_quiet;
    });
    let ink = ui.theme().tokens.paper(paper);
    let root = ui.root();
    ui.set_look(
        root,
        LookOverride {
            bg: Some(Some(if translucent { ink.glass } else { ink.paper })),
            edge: Some(Edge::Border),
            border: Some(ink.strip),
            ..LookOverride::default()
        },
    );
    ui.set_look(
        v.strip,
        LookOverride {
            bg: Some(Some(ink.strip)),
            ..LookOverride::default()
        },
    );
}

impl View {
    pub fn show_state(&self, ui: &mut Ui, note: &Note) {
        ui.set_hidden(self.body, note.collapsed);
        ui.set_hidden(self.title, !note.collapsed);
        let title = note.title();
        ui.update(self.title, |l| l.set_text(title));
    }

    pub fn set_bar(&mut self, ui: &mut Ui, shown: bool) {
        self.bar_shown = shown;
        ui.set_hidden(self.bar.id(), !shown);
        if shown {
            self.sync_bar(ui);
        }
    }

    pub fn sync_bar(&self, ui: &mut Ui) {
        if !self.bar_shown {
            return;
        }
        let state = ui
            .get(self.text)
            .map(TextArea::format_state)
            .unwrap_or_default();
        self.bar.sync(ui, &state);
    }

    pub fn owns(&self, w: WidgetId) -> bool {
        w == self.text
    }
}
