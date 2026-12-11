use crate::geom::px;
use std::sync::Arc;

use rot_text::TextStyle;
use rot_theme::{Rgba, TextRole, Tokens, Typography};

pub use rot_core::appearance::{builtin_tokens, load_tokens, load_tokens_or_builtin};

pub const HOVER_MIX: f64 = 0.06;

pub const PRESS_MIX: f64 = 0.12;

const LABEL_LINE: f32 = 1.4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,

    pub xxl: f32,

    pub control_h: f32,

    pub border: f32,

    pub bevel: f32,

    pub scrollbar: f32,

    pub bar_h: f32,

    pub mark: f32,

    pub switch_h: f32,

    pub names_h: f32,
    pub number_h: f32,
    pub chip_h: f32,
    pub spin_w: f32,
    pub swatch_w: f32,

    pub header_h: f32,

    pub toolbar_h: f32,

    pub line_h: f32,

    pub sidebar_w: f32,

    pub sidebar_min_w: f32,

    pub pane_min_w: f32,

    pub compact_w: f32,

    pub narrow_w: f32,

    pub form_label_w: f32,

    pub form_control_w: f32,

    pub search_w: f32,
    pub value_w: f32,

    pub dialog_narrow: f32,
    pub dialog_normal: f32,
    pub dialog_wide: f32,

    pub windows: [(f32, f32); 4],

    pub note: (f32, f32),

    pub column_w: f32,
    pub column_min_w: f32,
    pub table_w: f32,

    pub icon_sm: f32,
    pub icon_md: f32,
    pub icon_lg: f32,
    pub icon_xl: f32,
    pub icon_xl2: f32,
    pub icon_xl3: f32,
    pub icon_hero: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WidthClass {
    Narrow,
    Compact,
    #[default]
    Regular,
}

impl Metrics {
    pub fn from_tokens(t: &Tokens) -> Metrics {
        let s = t.spacing;
        let u = f32::from(s.unit);
        let control_h = f32::from(s.control_height);
        let whole = |v: f32| px(v, 1.0) as f32;
        Metrics {
            xs: f32::from(s.xs),
            sm: f32::from(s.sm),
            md: f32::from(s.md),
            lg: f32::from(s.lg),
            xl: f32::from(s.xl),
            xxl: f32::from(s.xxl),
            control_h,
            border: 1.0,
            bevel: 1.0,
            scrollbar: f32::from(s.sm),
            bar_h: whole(control_h * 0.6),
            mark: whole(control_h * 0.55),
            switch_h: whole(control_h * 0.75),
            names_h: whole(control_h * 0.8),
            number_h: whole(control_h * 0.9),
            chip_h: whole(control_h * 0.7),
            spin_w: control_h * 0.7,
            swatch_w: whole(control_h * 1.5),
            header_h: f32::from(s.control_height.saturating_sub(s.sm)),
            toolbar_h: f32::from(s.control_height + 2 * s.xs),
            line_h: whole(t.typography.ui_size_px * LABEL_LINE),
            sidebar_w: 48.0 * u,
            sidebar_min_w: 24.0 * u,
            pane_min_w: 60.0 * u,
            compact_w: 160.0 * u,
            narrow_w: 100.0 * u,
            form_label_w: 50.0 * u,
            form_control_w: 75.0 * u,
            search_w: 50.0 * u,
            value_w: 30.0 * u,
            dialog_narrow: 100.0 * u,
            dialog_normal: 140.0 * u,
            dialog_wide: 195.0 * u,
            windows: [
                (190.0 * u, 160.0 * u),
                (250.0 * u, 165.0 * u),
                (275.0 * u, 190.0 * u),
                (295.0 * u, 195.0 * u),
            ],
            note: (f32::from(s.note()), f32::from(s.note())),
            column_w: 40.0 * u,
            column_min_w: control_h * 1.5,
            table_w: 210.0 * u,
            icon_sm: 16.0,
            icon_md: 24.0,
            icon_lg: 48.0,
            icon_xl: 64.0,
            icon_xl2: 128.0,
            icon_xl3: 192.0,
            icon_hero: 256.0,
        }
    }

    pub fn width_class(&self, w: f32) -> WidthClass {
        if w < self.narrow_w {
            WidthClass::Narrow
        } else if w < self.compact_w {
            WidthClass::Compact
        } else {
            WidthClass::Regular
        }
    }

    pub fn row_icon(&self) -> f32 {
        if self.control_h < 32.0 {
            self.icon_sm
        } else {
            self.icon_md
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    #[default]
    Flat,

    Border,

    Raised,

    Sunken,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tone {
    #[default]
    Normal,

    Muted,
    Accent,
    Success,
    Warning,

    Urgent,
    Info,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub bg: Option<Rgba>,
    pub bg_hover: Option<Rgba>,
    pub bg_pressed: Option<Rgba>,
    pub fg: Rgba,
    pub muted: Rgba,
    pub border: Rgba,
    pub edge: Edge,
    pub bevel_light: Rgba,
    pub bevel_dark: Rgba,

    pub focus: Rgba,
    pub selection: Rgba,
    pub selection_text: Rgba,
    pub selection_quiet: Rgba,
    pub selection_soft: Rgba,
    pub inverse: Rgba,
    pub inverse_text: Rgba,
    pub pad_x: f32,
    pub pad_y: f32,

    pub text: TextRole,

    pub face: Option<Arc<TextStyle>>,

    pub overlay: bool,

    pub stripe: Option<Rgba>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookOverride {
    pub bg: Option<Option<Rgba>>,
    pub fg: Option<Rgba>,
    pub border: Option<Rgba>,
    pub edge: Option<Edge>,
    pub pad_x: Option<f32>,
    pub pad_y: Option<f32>,
    pub text: Option<TextRole>,

    pub face: Option<Arc<TextStyle>>,
    pub overlay: Option<bool>,
    pub stripe: Option<Option<Rgba>>,
}

impl Look {
    pub fn selected(&self, active: bool) -> (Rgba, Rgba, Rgba) {
        if active {
            (self.selection, self.selection_text, self.selection_text)
        } else {
            (self.selection_quiet, self.fg, self.muted)
        }
    }

    pub fn text_selection(&self, active: bool) -> Rgba {
        if active {
            self.selection_soft
        } else {
            self.selection_quiet
        }
    }
}

impl LookOverride {
    pub fn font(face: TextStyle) -> LookOverride {
        LookOverride {
            face: Some(Arc::new(face)),
            ..LookOverride::default()
        }
    }

    pub fn apply(&self, l: &mut Look) {
        if let Some(v) = self.bg {
            l.bg = v;
            l.bg_hover = v;
            l.bg_pressed = v;
        }
        if let Some(v) = self.fg {
            l.fg = v;
        }
        if let Some(v) = self.border {
            l.border = v;
        }
        if let Some(v) = self.edge {
            l.edge = v;
        }
        if let Some(v) = self.pad_x {
            l.pad_x = v;
        }
        if let Some(v) = self.pad_y {
            l.pad_y = v;
        }
        if let Some(v) = self.text {
            l.text = v;
        }
        if let Some(v) = &self.face {
            l.face = Some(Arc::clone(v));
        }
        if let Some(v) = self.overlay {
            l.overlay = v;
        }
        if let Some(v) = self.stripe {
            l.stripe = v;
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub tokens: Tokens,
    pub metrics: Metrics,

    pub window: Look,
    pub label: Look,
    pub button: Look,
    pub input: Look,
    pub checkbox: Look,
    pub list: Look,

    pub header: Look,
    pub separator: Look,

    pub menu: Look,

    pub scrollbar: Look,

    pub tooltip: Look,

    pub meter: Look,

    pub toolbar: Look,

    pub status: Look,

    pub editor: Look,

    role_styles: RoleStyles,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SynRole {
    #[default]
    Plain,
    Keyword,
    Type,
    Function,
    String,
    Number,
    Constant,
    Comment,
    Operator,
    Punctuation,
    Variable,
    Attribute,
    Tag,
    Escape,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
struct RoleStyles {
    caption: TextStyle,
    body: TextStyle,
    strong: TextStyle,
    title: TextStyle,
    heading: TextStyle,
    mono: TextStyle,
}

impl RoleStyles {
    fn new(ty: &Typography) -> RoleStyles {
        let of = |role: TextRole| {
            let mut s = match role {
                TextRole::Mono => TextStyle::mono(ty),
                _ => TextStyle::ui(ty),
            };
            s.size = ty.size(role);
            s.weight = Typography::weight(role);
            s
        };
        RoleStyles {
            caption: of(TextRole::Caption),
            body: of(TextRole::Body),
            strong: of(TextRole::Strong),
            title: of(TextRole::Title),
            heading: of(TextRole::Heading),
            mono: of(TextRole::Mono),
        }
    }

    fn get(&self, role: TextRole) -> &TextStyle {
        match role {
            TextRole::Caption => &self.caption,
            TextRole::Body => &self.body,
            TextRole::Strong => &self.strong,
            TextRole::Title => &self.title,
            TextRole::Heading => &self.heading,
            TextRole::Mono => &self.mono,
        }
    }
}

impl Theme {
    pub fn from_tokens(t: &Tokens) -> Theme {
        let c = &t.colors;
        let m = Metrics::from_tokens(t);
        let base = Look {
            bg: None,
            bg_hover: None,
            bg_pressed: None,
            fg: c.text,
            muted: c.muted,
            border: c.separator,
            edge: Edge::Flat,
            bevel_light: c.bevel_light,
            bevel_dark: c.bevel_dark,
            focus: c.focused,
            selection: c.selection,
            selection_text: c.selection_text,
            selection_quiet: t.selection_quiet,
            selection_soft: t.selection_soft,
            inverse: c.text,
            inverse_text: c.background,
            pad_x: 0.0,
            pad_y: 0.0,
            text: TextRole::Body,
            face: None,
            overlay: false,
            stripe: None,
        };
        Theme {
            window: Look {
                bg: Some(c.background),
                bg_hover: Some(c.background),
                bg_pressed: Some(c.background),
                ..base.clone()
            },
            label: base.clone(),
            button: Look {
                bg: Some(c.raised),
                bg_hover: Some(c.raised.mix(&c.text, HOVER_MIX)),
                bg_pressed: Some(c.sunken),
                edge: Edge::Raised,
                pad_x: m.md,
                ..base.clone()
            },
            input: Look {
                bg: Some(c.sunken),
                bg_hover: Some(c.sunken),
                bg_pressed: Some(c.sunken),
                edge: Edge::Border,
                border: c.unfocused,
                pad_x: m.sm,
                ..base.clone()
            },
            checkbox: Look {
                bg: Some(c.sunken),
                bg_hover: Some(c.sunken.mix(&c.text, HOVER_MIX)),
                bg_pressed: Some(c.sunken),
                edge: Edge::Border,
                border: c.unfocused,
                pad_x: m.sm,
                ..base.clone()
            },
            list: Look {
                bg: Some(c.surface),
                bg_hover: Some(c.surface.mix(&c.text, HOVER_MIX)),
                bg_pressed: Some(c.surface),
                pad_x: m.sm,
                ..base.clone()
            },
            header: Look {
                bg: Some(c.raised),
                bg_hover: Some(c.raised.mix(&c.text, HOVER_MIX)),
                bg_pressed: Some(c.sunken),
                edge: Edge::Raised,
                pad_x: m.sm,
                ..base.clone()
            },
            menu: Look {
                bg: Some(c.surface),
                bg_hover: Some(c.surface),
                bg_pressed: Some(c.surface),
                edge: Edge::Border,
                pad_x: m.sm,
                ..base.clone()
            },
            scrollbar: Look {
                bg: Some(c.sunken),
                bg_hover: Some(c.raised),
                bg_pressed: Some(c.raised.mix(&c.text, PRESS_MIX)),
                edge: Edge::Raised,
                ..base.clone()
            },
            tooltip: Look {
                bg: Some(c.surface),
                bg_hover: Some(c.surface),
                bg_pressed: Some(c.surface),
                edge: Edge::Border,
                pad_x: m.sm,
                pad_y: m.xs,
                ..base.clone()
            },
            meter: Look {
                bg: Some(c.sunken),
                bg_hover: Some(c.sunken),
                bg_pressed: Some(c.sunken),
                edge: Edge::Border,
                pad_x: m.xs,
                ..base.clone()
            },
            toolbar: Look {
                bg: None,
                bg_hover: Some(c.background.mix(&c.text, HOVER_MIX)),
                bg_pressed: Some(c.sunken),
                edge: Edge::Sunken,
                pad_x: m.sm,
                ..base.clone()
            },
            status: Look {
                bg: Some(c.background),
                bg_hover: Some(c.background),
                bg_pressed: Some(c.background),
                pad_x: m.sm,
                ..base.clone()
            },
            editor: Look {
                bg: Some(c.sunken),
                bg_hover: Some(c.sunken),
                bg_pressed: Some(c.sunken),
                edge: Edge::Sunken,
                pad_x: m.sm,
                text: TextRole::Mono,
                ..base.clone()
            },
            separator: Look {
                bg: Some(c.separator),
                ..base
            },
            metrics: m,
            role_styles: RoleStyles::new(&t.typography),
            tokens: t.clone(),
        }
    }

    pub fn panel(&self) -> LookOverride {
        let c = &self.tokens.colors;
        LookOverride {
            bg: Some(Some(c.surface)),
            edge: Some(Edge::Border),
            border: Some(c.separator),
            ..LookOverride::default()
        }
    }

    pub fn tone(&self, look: &Look, tone: Tone) -> Rgba {
        let c = &self.tokens.colors;
        match tone {
            Tone::Normal => look.fg,
            Tone::Muted => look.muted,
            Tone::Accent => self.tokens.accent_fg,
            Tone::Success => c.success,
            Tone::Warning => c.warning,
            Tone::Urgent => c.urgent,
            Tone::Info => c.info,
        }
    }

    pub fn syntax(&self, role: SynRole) -> (Rgba, bool, bool) {
        let c = &self.tokens.colors;
        let a = &c.ansi;
        match role {
            SynRole::Plain | SynRole::Variable | SynRole::Operator => (c.text, false, false),
            SynRole::Keyword => (a[5], false, false),
            SynRole::Type => (a[3], false, false),
            SynRole::Function => (a[4], false, false),
            SynRole::String => (a[2], false, false),
            SynRole::Number => (a[9], false, false),
            SynRole::Constant => (a[6], false, false),
            SynRole::Comment => (c.muted, false, true),
            SynRole::Punctuation => (c.muted, false, false),
            SynRole::Attribute => (a[13], false, false),
            SynRole::Tag => (a[1], false, false),
            SynRole::Escape => (a[14], false, false),
            SynRole::Error => (c.urgent, true, false),
        }
    }

    pub fn text_style<'a>(&'a self, l: &'a Look) -> &'a TextStyle {
        match &l.face {
            Some(face) => face,
            None => self.role_style(l.text),
        }
    }

    pub fn role_style(&self, role: TextRole) -> &TextStyle {
        self.role_styles.get(role)
    }

    pub fn refresh_text_styles(&mut self) {
        self.role_styles = RoleStyles::new(&self.tokens.typography);
    }

    pub fn builtin() -> Theme {
        Theme::from_tokens(&builtin_tokens())
    }
}

const TOOLTIP_DELAY_STEPS: u32 = 6;

pub fn tooltip_delay_ms(t: &Tokens) -> u32 {
    u32::from(t.motion.duration_ms).max(1) * TOOLTIP_DELAY_STEPS
}
