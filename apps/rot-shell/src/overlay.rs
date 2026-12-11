use std::collections::HashMap;

use rot_ui::Elide;
use rot_ui::{
    Align, Anchor, Button, ButtonStyle, Container, Edge, Extent, Icon, Id, KeyboardMode, Label,
    Layer, LayerSpec, Layout, LookOverride, Metrics, Progress, Separator, Space, TextRole, Tone,
    Ui, WidgetId,
};

use crate::bar::{self, fill};
use crate::config;
use crate::notes;
use crate::notify::Queue;
use crate::wmlink::{MenuOpen, Switch, WinInfo};

pub use rot_desktop::wm::POPUP_NAMESPACE as POPUP;

pub(crate) fn spec(
    namespace: &str,
    layer: Layer,
    anchor: Anchor,
    width: Extent,
    height: Extent,
    keyboard: KeyboardMode,
) -> LayerSpec {
    LayerSpec {
        namespace: namespace.into(),
        layer,
        anchor,
        width,
        height,
        margin_top: Extent::Px(0),
        margin_right: 0,
        margin_bottom: 0,
        margin_left: 0,
        keyboard,
        exclusive_zone: 0,
        opaque: false,
    }
}

fn corner(top: bool, left: bool) -> Anchor {
    Anchor {
        top,
        bottom: !top,
        left,
        right: !left,
    }
}

pub(crate) fn frame_root(ui: &mut Ui, layout: Layout) {
    let colors = ui.theme().tokens.colors.clone();
    let root = ui.root();
    ui.set_layout(root, layout);
    ui.set_look(
        root,
        LookOverride {
            bg: Some(Some(colors.surface)),
            edge: Some(Edge::Border),
            border: Some(colors.separator),
            ..LookOverride::default()
        },
    );
}

pub struct MenuSpot {
    pub x: i32,
    pub y: i32,
}

pub fn menu_spec(m: &Metrics, spot: &MenuSpot) -> LayerSpec {
    LayerSpec {
        margin_top: Extent::Px(u32::try_from(spot.y).unwrap_or(0)),
        margin_left: spot.x,
        ..spec(
            POPUP,
            Layer::Overlay,
            corner(true, true),
            Extent::Px(bar::logical_u32(m.search_w)),
            Extent::Content { max: u32::MAX },
            KeyboardMode::Exclusive,
        )
    }
}

pub fn build_menu(ui: &mut Ui, m: &MenuOpen) -> Vec<(WidgetId, String)> {
    frame_root(ui, Layout::column().pad(Space::Xs));
    let w: &WinInfo = &m.window;
    let root = ui.root();
    let mut items: Vec<(WidgetId, String)> = Vec::new();
    let mut entry = |ui: &mut Ui, label: String, action: String| {
        let b = ui.add(
            root,
            Button::new(label).style(ButtonStyle::Compact),
            Layout::default(),
        );
        items.push((b.id(), action));
    };
    entry(ui, "Move".into(), "grab move".into());
    entry(ui, "Resize".into(), "grab resize".into());
    entry(ui, "Minimize".into(), "minimize".into());
    entry(
        ui,
        if w.maximized { "Restore" } else { "Maximize" }.into(),
        "maximize".into(),
    );
    entry(
        ui,
        if w.above {
            "Normal stacking"
        } else {
            "Always on top"
        }
        .into(),
        "toggle_above".into(),
    );
    entry(
        ui,
        if w.sticky {
            "Only on this workspace"
        } else {
            "On all workspaces"
        }
        .into(),
        "toggle_sticky".into(),
    );
    ui.add(root, Separator::horizontal(), Layout::default());
    for (i, name) in m.tags.iter().enumerate() {
        entry(
            ui,
            format!("Move to workspace {name}"),
            format!("move_to_tag {}", i + 1),
        );
    }
    let others: Vec<&String> = m
        .outputs
        .iter()
        .filter(|o| **o != m.output && !o.contains(char::is_whitespace))
        .collect();
    if !others.is_empty() {
        ui.add(root, Separator::horizontal(), Layout::default());
    }
    for o in others {
        entry(ui, format!("Move to {o}"), format!("move_to_output {o}"));
    }
    ui.add(root, Separator::horizontal(), Layout::default());
    entry(ui, "Close".into(), "close".into());
    items
}

pub fn switcher_spec(m: &Metrics, cfg: &config::Switcher) -> LayerSpec {
    spec(
        "rot-shell-switcher",
        Layer::Overlay,
        Anchor::default(),
        Extent::Output {
            fraction: f32::from(u16::try_from(cfg.width).unwrap_or(100)) / 100.0,
            min: bar::logical_u32(m.search_w),
            max: u32::MAX,
        },
        Extent::Content { max: u32::MAX },
        KeyboardMode::None,
    )
}

const ICON_CACHE_BYTES: usize = 32 << 10;

pub struct IconNames(rot_base::Lru<String, String>);

impl Default for IconNames {
    fn default() -> IconNames {
        IconNames(rot_base::Lru::new(ICON_CACHE_BYTES))
    }
}

impl IconNames {
    pub fn of(&mut self, app_id: &str) -> String {
        if let Some(name) = self.0.get(&app_id.to_string()) {
            return name.clone();
        }
        let name = rot_desktop::load_id(&format!("{app_id}.desktop"))
            .and_then(|e| e.icon)
            .unwrap_or_else(|| app_id.to_string());
        let cost = app_id.len() + name.len();
        self.0.insert(app_id.to_string(), name.clone(), cost);
        name
    }
}

pub fn preview_box(m: &Metrics) -> f32 {
    m.search_w - 2.0 * m.sm
}

pub fn build_switcher(
    ui: &mut Ui,
    sw: &Switch,
    icons: &mut IconNames,
    thumbs: &HashMap<u64, rot_ui::Image>,
) {
    for child in ui.children(ui.root()).to_vec() {
        ui.remove(child);
    }
    frame_root(ui, Layout::row().wrap().pad(Space::Md).gap(Space::Sm));
    let (icon, tile_w, preview) = {
        let m = Metrics::from_tokens(&ui.theme().tokens);
        (m.icon_lg, m.search_w, preview_box(&m))
    };
    let colors = ui.theme().tokens.colors.clone();
    let root = ui.root();
    for (i, w) in sw.windows.iter().enumerate() {
        let tile = ui.add(
            root,
            Container::new(),
            Layout::column()
                .align(Align::Center)
                .gap(Space::Xs)
                .pad(Space::Sm)
                .width(tile_w),
        );
        let picture = match thumbs.get(&w.id) {
            Some(img) => Icon::image(img.clone(), preview),
            None => Icon::named(icons.of(&w.app_id), icon),
        };
        ui.add(tile, picture, Layout::default());
        let title = if w.title.is_empty() {
            w.app_id.clone()
        } else {
            w.title.clone()
        };
        let tone = if w.minimized {
            Tone::Muted
        } else {
            Tone::Normal
        };
        let label = ui.add(
            tile,
            Label::new(title).tone(tone).elide(Elide::End),
            Layout::default(),
        );
        if i == sw.index {
            let look = fill(colors.selection, colors.selection_text);
            ui.set_look(tile, look.clone());
            ui.set_look(label, look);
        }
    }
}

pub fn osd_spec(m: &Metrics) -> LayerSpec {
    LayerSpec {
        margin_bottom: bar::logical(m.xxl),
        ..spec(
            "rot-shell-osd",
            Layer::Overlay,
            Anchor {
                bottom: true,
                ..Anchor::default()
            },
            Extent::Px(bar::logical_u32(m.form_control_w)),
            Extent::Content { max: u32::MAX },
            KeyboardMode::None,
        )
    }
}

pub struct OsdIds {
    pub label: Id<Label>,
    pub bar: Id<Progress>,
}

pub fn build_osd(ui: &mut Ui) -> OsdIds {
    frame_root(ui, Layout::column().pad(Space::Md).gap(Space::Sm));
    let root = ui.root();
    let label = ui.add(root, Label::new(""), Layout::default());
    let bar = ui.add(root, Progress::new(), Layout::default());
    OsdIds { label, bar }
}

pub fn set_osd(ui: &mut Ui, ids: &OsdIds, text: &str, fraction: f32, muted: bool) {
    let tone = if muted { Tone::Muted } else { Tone::Normal };
    ui.update(ids.label, |l| l.set_text(text));
    ui.update(ids.label, |l| l.set_tone(tone));
    ui.update(ids.bar, |p| p.set_value(fraction));
}

pub fn history_spec(
    m: &Metrics,
    cfg: &config::Notifications,
    bar_h: u32,
    bottom: bool,
) -> LayerSpec {
    let gap = bar::logical(m.sm);
    LayerSpec {
        margin_top: Extent::Px(if bottom { 0 } else { bar_h }),
        margin_bottom: if bottom {
            i32::try_from(bar_h).unwrap_or(0)
        } else {
            0
        },
        margin_right: gap,
        ..spec(
            POPUP,
            Layer::Overlay,
            Anchor {
                top: true,
                bottom: true,
                left: false,
                right: true,
            },
            Extent::Px(cfg.width),
            Extent::Px(0),
            KeyboardMode::Exclusive,
        )
    }
}

pub struct HistoryIds {
    pub dnd: WidgetId,
    pub clear: WidgetId,
}

pub fn build_history(ui: &mut Ui, queue: &Queue, cfg: &config::Notifications) -> HistoryIds {
    for child in ui.children(ui.root()).to_vec() {
        ui.remove(child);
    }
    frame_root(ui, Layout::column().pad(Space::Sm).gap(Space::Sm));
    let colors = ui.theme().tokens.colors.clone();
    let root = ui.root();
    let head = ui.add(
        root,
        Container::new(),
        Layout::row().gap(Space::Xs).align(Align::Center),
    );
    let title = ui.add(
        head,
        Label::new("Notifications").elide(Elide::End),
        Layout::default().grow(1.0),
    );
    ui.set_look(
        title,
        LookOverride {
            text: Some(TextRole::Strong),
            ..LookOverride::default()
        },
    );
    let dnd_label = if queue.dnd() {
        "Do not disturb: on"
    } else {
        "Do not disturb: off"
    };
    let dnd = ui.add(
        head,
        Button::new(dnd_label).style(ButtonStyle::Compact),
        Layout::default().shrink(0.0),
    );
    let clear = ui.add(
        head,
        Button::new("Clear").style(ButtonStyle::Compact),
        Layout::default().shrink(0.0),
    );
    ui.add(root, Separator::horizontal(), Layout::default());
    let scroll = ui.add(root, Container::new(), Layout::scroll());
    let list = ui.add(scroll, Container::new(), Layout::column().gap(Space::Xs));
    if queue.history().is_empty() {
        ui.add(
            list,
            Label::new("No notifications").tone(Tone::Muted),
            Layout::default(),
        );
    }
    for n in queue.history().iter().rev() {
        notes::card(ui, &colors, n, cfg, list.id(), false);
    }
    HistoryIds {
        dnd: dnd.id(),
        clear: clear.id(),
    }
}
