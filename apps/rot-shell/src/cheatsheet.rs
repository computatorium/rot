use rot_desktop::wm::BindingInfo;
use rot_ui::{
    Align, Anchor, Container, Elide, Event, Extent, Id, KeyboardMode, Label, Layer, LayerSpec,
    Layout, LookOverride, Metrics, Space, SurfaceId, TextInput, TextRole, Tone, Ui,
};

use crate::bar;
use crate::overlay::{frame_root, spec};

const MAX_SHORTCUTS: usize = 2048;
const MAX_TEXT: usize = 512;
const HEIGHT: f32 = 0.7;

pub type Shortcut = BindingInfo;

fn matches(s: &Shortcut, words: &[String]) -> bool {
    let hay = format!("{} {} {}", s.keys, s.about, s.action).to_lowercase();
    words.iter().all(|w| hay.contains(w.as_str()))
}

pub fn fetch() -> Result<Vec<Shortcut>, String> {
    let mut out: Vec<Shortcut> = rot_desktop::wm::bindings()
        .map_err(|e| e.to_string())?
        .into_iter()
        .take(MAX_SHORTCUTS)
        .filter(|b| {
            b.keys.len() <= MAX_TEXT && b.about.len() <= MAX_TEXT && b.action.len() <= MAX_TEXT
        })
        .collect();
    out.sort_by(|a, b| a.about.cmp(&b.about).then_with(|| a.keys.cmp(&b.keys)));
    Ok(out)
}

pub fn layer(m: &Metrics) -> LayerSpec {
    spec(
        crate::overlay::POPUP,
        Layer::Overlay,
        Anchor::default(),
        Extent::Px(bar::logical_u32(m.dialog_wide)),
        Extent::Output {
            fraction: HEIGHT,
            min: bar::logical_u32(m.dialog_narrow),
            max: u32::MAX,
        },
        KeyboardMode::Exclusive,
    )
}

pub struct Sheet {
    pub surface: SurfaceId,
    list: Vec<Shortcut>,
    search: Id<TextInput>,
    rows: Id<Container>,
}

impl Sheet {
    pub fn build(
        ui: &mut Ui,
        list: Vec<Shortcut>,
    ) -> (Id<TextInput>, Id<Container>, Vec<Shortcut>) {
        frame_root(
            ui,
            Layout::column()
                .pad(Space::Md)
                .gap(Space::Sm)
                .align(Align::Stretch),
        );
        let root = ui.root();
        let title = ui.add(root, Label::new("Keyboard shortcuts"), Layout::default());
        ui.set_look(
            title,
            LookOverride {
                text: Some(TextRole::Strong),
                ..LookOverride::default()
            },
        );
        let search = ui.add(
            root,
            TextInput::new().placeholder("Search shortcuts"),
            Layout::default(),
        );
        let scroll = ui.add(root, Container::new(), Layout::scroll().grow(1.0));
        let rows = ui.add(scroll, Container::new(), Layout::column().gap(Space::Xs));
        ui.set_focus(Some(search.id()));
        fill(ui, rows, &list, "");
        (search, rows, list)
    }

    pub fn new(surface: SurfaceId, parts: (Id<TextInput>, Id<Container>, Vec<Shortcut>)) -> Sheet {
        let (search, rows, list) = parts;
        Sheet {
            surface,
            list,
            search,
            rows,
        }
    }

    pub fn event(&self, ui: &mut Ui, e: &Event) {
        if let Event::Changed(w) = e
            && *w == self.search.id()
        {
            let query = ui
                .get(self.search)
                .map(|t| t.value().to_string())
                .unwrap_or_default();
            fill(ui, self.rows, &self.list, &query);
        }
    }
}

fn fill(ui: &mut Ui, rows: Id<Container>, list: &[Shortcut], query: &str) {
    for child in ui.children(rows).to_vec() {
        ui.remove(child);
    }
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let keys_w = ui.theme().metrics.form_label_w;
    let mut any = false;
    for s in list.iter().filter(|s| matches(s, &words)) {
        any = true;
        let line = ui.add(
            rows,
            Container::new(),
            Layout::row().gap(Space::Md).align(Align::Center),
        );
        let keys = ui.add(
            line,
            Label::new(s.keys.clone()).elide(Elide::End),
            Layout::default().width(keys_w).shrink(0.0),
        );
        ui.set_look(
            keys,
            LookOverride {
                text: Some(TextRole::Strong),
                ..LookOverride::default()
            },
        );
        ui.add(
            line,
            Label::new(s.about.clone()).elide(Elide::End),
            Layout::default().grow(1.0).shrink(1.0),
        );
    }
    if !any {
        ui.add(
            rows,
            Label::new("No shortcut matches.").tone(Tone::Muted),
            Layout::default(),
        );
    }
}
