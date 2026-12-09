//! Appearance: theme tokens → resolved looks per widget family.
//!
//! Every visual value comes from `rot_theme::Tokens`. A [`Theme`] holds one
//! [`Look`] per widget family plus density [`Metrics`]; widgets read their
//! family's look and the node's [`LookOverride`] (per instance). Apps
//! restyle globally with [`crate::Ui::set_app_style`], which runs after
//! every token change. Behaviour never reads colours, so restyling never
//! touches it.

use crate::geom::px;
use std::sync::Arc;

use rot_text::TextStyle;
use rot_theme::{Rgba, TextRole, Tokens, Typography};

pub use rot_core::appearance::{builtin_tokens, load_tokens, load_tokens_or_builtin};

/// Share of the text colour mixed into a background on hover.
pub const HOVER_MIX: f64 = 0.06;
/// Share of the text colour mixed into a background while pressed.
pub const PRESS_MIX: f64 = 0.12;

/// Spacing and sizes in logical pixels, from the density preset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
    /// Empty-state blocks and first-run pages.
    pub xxl: f32,
    /// Height of buttons, entries and list rows.
    pub control_h: f32,
    /// Border and focus ring width (snapped to whole physical px, ≥ 1).
    pub border: f32,
    /// Bevel width (1 px precision bevel).
    pub bevel: f32,
    /// Width of the scroll indicator.
    pub scrollbar: f32,
    /// Thickness of progress bars, meters, sliders and chart strips.
    pub bar_h: f32,
    /// Side of check and radio indicators.
    pub mark: f32,
    /// Heights in the date grid: weekday names (compact), day numbers and
    /// day chips; width of a colour swatch.
    pub names_h: f32,
    pub number_h: f32,
    pub chip_h: f32,
    pub swatch_w: f32,
    /// Height of tab and stack headers.
    pub header_h: f32,
    /// Height of a toolbar strip.
    pub toolbar_h: f32,
    /// Width of a sidebar.
    pub sidebar_w: f32,
    /// Width of the label column of a form row.
    pub form_label_w: f32,
    /// Width of the control column of a form row.
    pub form_control_w: f32,
    /// Width of a search field in a toolbar and of a short value label.
    pub search_w: f32,
    pub value_w: f32,
    /// Dialog widths: a prompt, a form, a preview or a table.
    pub dialog_narrow: f32,
    pub dialog_normal: f32,
    pub dialog_wide: f32,
    /// Default width and minimum width of a table column that sets none,
    /// and the widest a table asks for by itself.
    pub column_w: f32,
    pub column_min_w: f32,
    pub table_w: f32,
    /// Icon sizes: icon themes ship these, so they do not follow density.
    pub icon_sm: f32,
    pub icon_md: f32,
    pub icon_lg: f32,
    pub icon_xl: f32,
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
            names_h: whole(control_h * 0.8),
            number_h: whole(control_h * 0.9),
            chip_h: whole(control_h * 0.7),
            swatch_w: whole(control_h * 1.5),
            header_h: f32::from(s.control_height.saturating_sub(s.sm)),
            toolbar_h: f32::from(s.control_height + 2 * s.xs),
            sidebar_w: 48.0 * u,
            form_label_w: 50.0 * u,
            form_control_w: 75.0 * u,
            search_w: 50.0 * u,
            value_w: 30.0 * u,
            dialog_narrow: 100.0 * u,
            dialog_normal: 140.0 * u,
            dialog_wide: 195.0 * u,
            column_w: 40.0 * u,
            column_min_w: control_h * 1.5,
            table_w: 210.0 * u,
            icon_sm: 16.0,
            icon_md: 24.0,
            icon_lg: 48.0,
            icon_xl: 64.0,
        }
    }

    /// Icon size for list, table and menu rows: 16 px, or 24 px when rows
    /// are tall enough (comfortable density).
    pub fn row_icon(&self) -> f32 {
        if self.control_h < 32.0 {
            self.icon_sm
        } else {
            self.icon_md
        }
    }
}

/// Edge treatment of a control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    /// Flat: no bevel, no border.
    #[default]
    Flat,
    /// 1 px border in `border` colour.
    Border,
    /// Raised precision bevel (recessed while pressed).
    Raised,
    /// Recessed bevel (entries, check boxes).
    Sunken,
}

/// A semantic colour role for text and marks (table cells, status bar
/// messages, meters). Resolved against the current theme when painting, so
/// a live theme change never leaves stale colours behind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tone {
    /// The look's own foreground.
    #[default]
    Normal,
    /// Secondary text.
    Muted,
    Accent,
    Success,
    Warning,
    /// Errors and failures.
    Urgent,
    Info,
}

/// Resolved appearance of one widget family.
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
    /// Focus ring (the accent marks focus only).
    pub focus: Rgba,
    pub selection: Rgba,
    pub selection_text: Rgba,
    pub pad_x: f32,
    pub pad_y: f32,
    /// Type scale step: size, weight and family come from the tokens.
    pub text: TextRole,
    /// A complete face for this instance ([`LookOverride::font`]): replaces
    /// the role's family, size, weight, slope and features. Shared, so
    /// cloning a `Look` never allocates.
    pub face: Option<Arc<TextStyle>>,
    /// Scrollbars: draw only the thumb, over the content, instead of a
    /// track in a strip of its own.
    pub overlay: bool,
    /// Tables: shading of every second row (`None` = off; selection is
    /// the inversion cue, so stripes are opt-in).
    pub stripe: Option<Rgba>,
}

/// Per-instance changes to a [`Look`]; unset fields keep the theme value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookOverride {
    pub bg: Option<Option<Rgba>>,
    pub fg: Option<Rgba>,
    pub border: Option<Rgba>,
    pub edge: Option<Edge>,
    pub pad_x: Option<f32>,
    pub pad_y: Option<f32>,
    pub text: Option<TextRole>,
    /// See [`Look::face`].
    pub face: Option<Arc<TextStyle>>,
    pub overlay: Option<bool>,
    pub stripe: Option<Option<Rgba>>,
}

impl LookOverride {
    /// This instance draws its text in `face` (family, weight, slope,
    /// features, size): the one way to show a
    /// specific font, for applications whose subject is fonts.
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

/// Everything the widgets read to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub tokens: Tokens,
    pub metrics: Metrics,
    /// Window / container background.
    pub window: Look,
    pub label: Look,
    pub button: Look,
    pub input: Look,
    pub checkbox: Look,
    pub list: Look,
    /// Table and tree column headers (raised cells; `bg` fills them).
    pub header: Look,
    pub separator: Look,
    /// Popup menus: `bg` panel, `border` frame, `selection` highlight.
    pub menu: Look,
    /// Scrollbars: `bg` track, `bg_hover` thumb, `bg_pressed` thumb while
    /// dragged, `edge` the thumb's bevel.
    pub scrollbar: Look,
    /// Tooltips: a framed panel.
    pub tooltip: Look,
    /// Progress bars, level meters, sparklines and charts: `bg` trough,
    /// `border` frame and grid lines, `selection` the normal fill (text
    /// over a fill is `selection_text`: inversion).
    pub meter: Look,
    /// Toolbar and breadcrumb buttons: flat until hovered (`bg_hover`),
    /// `bg_pressed` + a sunken bevel while pressed or checked.
    pub toolbar: Look,
    /// Status bar: `bg` strip, `border` the line above it and between
    /// fields.
    pub status: Look,
    /// Multi-line editor ([`crate::TextArea`]): like `input`, in the
    /// monospace face; the gutter, current-line band and match marks are
    /// derived from `bg`, `fg` and the tone colours.
    pub editor: Look,
    /// One resolved [`TextStyle`] per [`TextRole`]. Invariant: always
    /// derived from `tokens.typography` (built by [`Theme::from_tokens`],
    /// rebuilt by [`Theme::refresh_text_styles`] after anyone edits the
    /// tokens).
    role_styles: RoleStyles,
}

/// What a highlighted range of source text is, independent of the
/// language; colours come from [`Theme::syntax`].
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

/// The resolved [`TextStyle`] of every [`TextRole`] (a struct, not an
/// indexed array, so a lookup is total).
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
                edge: Edge::Sunken,
                pad_x: m.sm,
                ..base.clone()
            },
            checkbox: Look {
                bg: Some(c.sunken),
                bg_hover: Some(c.sunken.mix(&c.text, HOVER_MIX)),
                bg_pressed: Some(c.sunken),
                edge: Edge::Sunken,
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

    /// The colour of `tone` as text or a mark on `look`'s background.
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

    /// Colour, bold and italic of a syntax role: the palette's ANSI colours,
    /// `muted` for comments and punctuation, `urgent` for errors. Every
    /// colour is a token, so a palette change restyles code too.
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

    /// Text style for a look: its face override, else the precomputed size,
    /// weight and family of its role. A borrow: `.clone()` it to change it.
    pub fn text_style<'a>(&'a self, l: &'a Look) -> &'a TextStyle {
        match &l.face {
            Some(face) => face,
            None => self.role_style(l.text),
        }
    }

    /// The text style of a type-scale step.
    pub fn role_style(&self, role: TextRole) -> &TextStyle {
        self.role_styles.get(role)
    }

    /// Rebuild the per-role styles after `tokens.typography` was edited
    /// (an app-style hook may do that).
    pub fn refresh_text_styles(&mut self) {
        self.role_styles = RoleStyles::new(&self.tokens.typography);
    }

    /// The built-in `rot` palette, dark, default settings.
    pub fn builtin() -> Theme {
        Theme::from_tokens(&builtin_tokens())
    }
}

/// Steps of the motion duration a pointer must rest before a tooltip shows
/// (90 ms tokens give about half a second).
const TOOLTIP_DELAY_STEPS: u32 = 6;

/// How long the pointer rests on a widget before its tooltip appears. Comes
/// from the motion token (not zeroed when animation is switched off:
/// tooltips are not animation, only waiting).
pub fn tooltip_delay_ms(t: &Tokens) -> u32 {
    u32::from(t.motion.duration_ms).max(1) * TOOLTIP_DELAY_STEPS
}

#[cfg(test)]
mod tests {
    use super::*;
    use rot_theme::Density;

    fn metrics(d: Density) -> Metrics {
        let mut t = builtin_tokens();
        t.spacing = d.spacing();
        Metrics::from_tokens(&t)
    }

    #[test]
    fn metrics_follow_design_section_2_for_every_density() {
        let n = metrics(Density::Normal);
        assert_eq!(
            (n.xs, n.sm, n.md, n.lg, n.xl, n.xxl),
            (4.0, 8.0, 12.0, 16.0, 24.0, 32.0)
        );
        assert_eq!((n.control_h, n.bar_h, n.mark), (28.0, 17.0, 15.0));
        assert_eq!((n.header_h, n.toolbar_h), (20.0, 36.0));
        assert_eq!(
            (n.sidebar_w, n.form_label_w, n.form_control_w),
            (192.0, 200.0, 300.0)
        );
        assert_eq!(
            (n.dialog_narrow, n.dialog_normal, n.dialog_wide),
            (400.0, 560.0, 780.0)
        );
        assert_eq!(
            (n.icon_sm, n.icon_md, n.icon_lg, n.icon_xl),
            (16.0, 24.0, 48.0, 64.0)
        );
        assert_eq!(n.row_icon(), 16.0);

        let c = metrics(Density::Compact);
        assert_eq!((c.xs, c.xxl, c.control_h), (3.0, 24.0, 24.0));
        assert_eq!(
            (c.bar_h, c.mark, c.header_h, c.toolbar_h),
            (14.0, 13.0, 18.0, 30.0)
        );
        assert_eq!(
            (c.sidebar_w, c.form_label_w, c.form_control_w),
            (144.0, 150.0, 225.0)
        );
        assert_eq!(
            (c.dialog_narrow, c.dialog_normal, c.dialog_wide),
            (300.0, 420.0, 585.0)
        );
        assert_eq!(c.row_icon(), 16.0);

        let w = metrics(Density::Comfortable);
        assert_eq!((w.xs, w.xxl, w.control_h), (5.0, 40.0, 34.0));
        assert_eq!(
            (w.bar_h, w.mark, w.header_h, w.toolbar_h),
            (20.0, 19.0, 24.0, 44.0)
        );
        assert_eq!(
            (w.sidebar_w, w.form_label_w, w.form_control_w),
            (240.0, 250.0, 375.0)
        );
        assert_eq!(
            (w.dialog_narrow, w.dialog_normal, w.dialog_wide),
            (500.0, 700.0, 975.0)
        );
        assert_eq!((w.icon_sm, w.icon_xl), (16.0, 64.0));
        assert_eq!(w.row_icon(), 24.0);
    }

    #[test]
    fn text_roles_drive_size_weight_and_family() {
        let th = Theme::builtin();
        let style = |role| {
            let mut l = th.label.clone();
            l.text = role;
            th.text_style(&l).clone()
        };
        assert_eq!(
            (style(TextRole::Body).size, style(TextRole::Body).weight),
            (14.0, 400.0)
        );
        assert_eq!(
            (
                style(TextRole::Caption).size,
                style(TextRole::Caption).weight
            ),
            (12.0, 400.0)
        );
        assert_eq!(
            (style(TextRole::Strong).size, style(TextRole::Strong).weight),
            (14.0, 600.0)
        );
        assert_eq!(
            (style(TextRole::Title).size, style(TextRole::Title).weight),
            (16.0, 600.0)
        );
        assert_eq!(
            (
                style(TextRole::Heading).size,
                style(TextRole::Heading).weight
            ),
            (20.0, 600.0)
        );
        let mono = style(TextRole::Mono);
        assert!(mono.monospace);
        assert_eq!(mono.size, th.tokens.typography.mono_size_px);
        assert!(!style(TextRole::Body).monospace);
        assert_eq!(th.editor.text, TextRole::Mono);
    }

    #[test]
    fn hover_and_press_mixes_are_the_two_constants() {
        let th = Theme::builtin();
        let c = &th.tokens.colors;
        assert_eq!(th.button.bg_hover, Some(c.raised.mix(&c.text, HOVER_MIX)));
        assert_eq!(
            th.toolbar.bg_hover,
            Some(c.background.mix(&c.text, HOVER_MIX))
        );
        assert_eq!(
            th.scrollbar.bg_pressed,
            Some(c.raised.mix(&c.text, PRESS_MIX))
        );
    }

    #[test]
    fn a_face_override_replaces_the_role_font() {
        use super::{LookOverride, Theme};
        let theme = Theme::builtin();
        let face = rot_text::TextStyle::ui(&theme.tokens.typography)
            .family("Some Family")
            .weight(300)
            .with_size(40.0);
        let mut look = theme.button.clone();
        LookOverride::font(face).apply(&mut look);
        let st = theme.text_style(&look);
        assert_eq!(st.families, ["Some Family"]);
        assert_eq!((st.weight, st.size), (300.0, 40.0));
    }

    #[test]
    fn builtin_palette_resolves() {
        let t = super::builtin_tokens();
        assert_eq!(t.palette_id, "rot");
    }

    #[test]
    fn syntax_roles_come_from_tokens_and_stay_legible() {
        use super::{SynRole::*, Theme};
        let th = Theme::builtin();
        let bg = th.editor.bg.unwrap_or(th.tokens.colors.background);
        let roles = [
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
        ];
        for r in roles {
            let (c, _, _) = th.syntax(r);
            assert!(c.contrast(&bg) >= 3.0, "{r:?} {c:?} on {bg:?}");
        }
        assert_eq!(th.syntax(Plain).0, th.tokens.colors.text);
        assert_eq!(th.syntax(Error).0, th.tokens.colors.urgent);
        let (cc, bold, italic) = th.syntax(Comment);
        assert_eq!(cc, th.tokens.colors.muted);
        assert!(italic && !bold);
        assert_ne!(th.syntax(Keyword).0, th.syntax(String).0);
    }
}
