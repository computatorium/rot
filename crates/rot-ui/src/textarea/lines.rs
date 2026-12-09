//! One shaped line of a text area and the tab expansion it needs.
//!
//! A line is shaped from its *display* text: tabs become spaces up to the
//! next tab stop (parley has no tab stops), so byte offsets in the layout
//! differ from the offsets in the document; [`TabMap`] converts.

use std::ops::Range;

use rot_text::TextLayout;

use crate::theme::SynRole;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tab {
    /// Byte of the tab in the source line.
    src: usize,
    /// First of its spaces in the display text.
    disp: usize,
    /// Number of spaces.
    width: usize,
}

/// Source ↔ display offsets of one line with tabs expanded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TabMap {
    tabs: Vec<Tab>,
}

/// The line with every tab replaced by spaces to the next multiple of
/// `tab_width` columns (a column is one `char`), and the offset map.
pub(crate) fn expand_tabs(text: &str, tab_width: usize) -> (String, TabMap) {
    if !text.contains('\t') {
        return (text.to_string(), TabMap::default());
    }
    let tw = tab_width.max(1);
    let mut out = String::with_capacity(text.len() + 8);
    let mut tabs = Vec::new();
    let mut col = 0;
    for (src, c) in text.char_indices() {
        if c == '\t' {
            let width = tw - col % tw;
            tabs.push(Tab {
                src,
                disp: out.len(),
                width,
            });
            out.extend(std::iter::repeat_n(' ', width));
            col += width;
        } else {
            out.push(c);
            col += 1;
        }
    }
    (out, TabMap { tabs })
}

impl TabMap {
    pub(crate) fn to_disp(&self, src: usize) -> usize {
        src + self
            .tabs
            .iter()
            .take_while(|t| t.src < src)
            .map(|t| t.width - 1)
            .sum::<usize>()
    }

    /// Source offset of display offset `disp`; inside a tab's spaces the
    /// nearer side of the tab.
    pub(crate) fn to_src(&self, disp: usize) -> usize {
        let mut shift = 0;
        for t in &self.tabs {
            if disp < t.disp {
                break;
            }
            if disp < t.disp + t.width {
                return if (disp - t.disp) * 2 > t.width {
                    t.src + 1
                } else {
                    t.src
                };
            }
            shift += t.width - 1;
        }
        disp - shift
    }

    /// `(first display byte, width)` of every expanded tab.
    pub(crate) fn cells(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.tabs.iter().map(|t| (t.disp, t.width))
    }
}

/// Colour, weight and slant applied to the syntax roles of a line, resolved
/// from the theme once per theme change.
pub(crate) type SynStyles = [(rot_theme::Rgba, bool, bool); ROLES.len()];

/// Every role in declaration order: `role as usize` indexes [`SynStyles`].
pub(crate) const ROLES: [SynRole; 15] = [
    SynRole::Plain,
    SynRole::Keyword,
    SynRole::Type,
    SynRole::Function,
    SynRole::String,
    SynRole::Number,
    SynRole::Constant,
    SynRole::Comment,
    SynRole::Operator,
    SynRole::Punctuation,
    SynRole::Variable,
    SynRole::Attribute,
    SynRole::Tag,
    SynRole::Escape,
    SynRole::Error,
];

/// A shaped line and what was needed to shape it.
pub(crate) struct Line {
    pub(crate) layout: TextLayout,
    /// The same text without colours, for the inverted selection (built on
    /// first use, only for highlighted lines).
    pub(crate) plain: Option<TextLayout>,
    /// The line number, right-aligned by the gutter.
    pub(crate) number: Option<TextLayout>,
    /// The right-aligned virtual text.
    pub(crate) note: Option<TextLayout>,
    pub(crate) tabs: TabMap,
    /// What the highlighter returned (source offsets), to tell a changed
    /// highlight from an unchanged one.
    pub(crate) spans: Vec<(Range<usize>, SynRole)>,
    /// Display text the layout was shaped from.
    pub(crate) disp: String,
    /// Visual rows (more than one only when wrapped).
    pub(crate) rows: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_expand_to_the_next_stop() {
        let (d, m) = expand_tabs("a\tb\t\tc", 4);
        assert_eq!(d, "a   b       c");
        assert_eq!(m.to_disp(0), 0);
        assert_eq!(m.to_disp(1), 1);
        assert_eq!(m.to_disp(2), 4, "after the first tab");
        assert_eq!(m.to_disp(3), 5, "the second tab starts after b");
        assert_eq!(m.to_disp(4), 8);
        assert_eq!(m.to_disp(5), 12);
        assert_eq!(d.len(), 13);
    }

    #[test]
    fn display_offsets_map_back_and_snap_inside_tabs() {
        let (_, m) = expand_tabs("a\tb", 4);
        assert_eq!(m.to_src(0), 0);
        assert_eq!(m.to_src(1), 1, "start of the tab");
        assert_eq!(m.to_src(2), 1, "nearer the tab start");
        assert_eq!(m.to_src(3), 2, "nearer the tab end");
        assert_eq!(m.to_src(4), 2);
        assert_eq!(m.to_src(5), 3);
        for src in 0.."a\tb".len() + 1 {
            assert_eq!(m.to_src(m.to_disp(src)), src);
        }
    }

    #[test]
    fn roles_are_listed_in_declaration_order() {
        for (i, r) in ROLES.iter().enumerate() {
            assert_eq!(*r as usize, i);
        }
    }

    #[test]
    fn lines_without_tabs_are_untouched() {
        let (d, m) = expand_tabs("héllo", 8);
        assert_eq!(d, "héllo");
        assert_eq!(m.cells().count(), 0);
        assert_eq!((m.to_disp(3), m.to_src(3)), (3, 3));
    }

    #[test]
    fn tab_stops_count_chars_not_bytes() {
        let (d, _) = expand_tabs("é\tx", 4);
        assert_eq!(d, "é   x");
    }
}
