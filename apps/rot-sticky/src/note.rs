use rot_ui::{
    Align, Container, Edge, FormatBar, Id, Layout, LookOverride, Metrics, Paper, PointerArea,
    Space, SurfaceId, TextArea, Tokens, Ui, WidgetId, WindowSpec,
};

use crate::store::Note;

pub const TAG_STRIP: u64 = 1;
pub const TAG_GRIP: u64 = 2;

pub struct View {
    pub surface: SurfaceId,
    pub text: Id<TextArea>,
    pub bar: FormatBar,
    pub bar_shown: bool,
    strip: Id<Container>,
}

pub struct Parts {
    text: Id<TextArea>,
    bar: FormatBar,
    strip: Id<Container>,
}

pub fn window(m: &Metrics, note: &Note, app_id: &str) -> WindowSpec {
    let px = |v: f32| u32::try_from(rot_base::px(v, 1.0).max(1)).unwrap_or(1);
    WindowSpec::toplevel("Note", app_id, px(m.note.0), px(m.note.1)).tagged(note.tag())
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
    (ui, Parts { text, bar, strip })
}

impl Parts {
    pub fn into_view(self, surface: SurfaceId) -> View {
        View {
            surface,
            text: self.text,
            bar: self.bar,
            bar_shown: false,
            strip: self.strip,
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
        t.editor.bg = Some(bg);
        t.editor.edge = Edge::Flat;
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
