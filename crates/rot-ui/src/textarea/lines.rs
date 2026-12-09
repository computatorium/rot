use std::ops::Range;

use rot_text::TextLayout;

use crate::theme::SynRole;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tab {
    src: usize,

    disp: usize,

    width: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TabMap {
    tabs: Vec<Tab>,
}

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

    pub(crate) fn cells(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.tabs.iter().map(|t| (t.disp, t.width))
    }
}

pub(crate) type SynStyles = [(rot_theme::Rgba, bool, bool); ROLES.len()];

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

pub(crate) struct Line {
    pub(crate) layout: TextLayout,

    pub(crate) plain: Option<TextLayout>,

    pub(crate) number: Option<TextLayout>,

    pub(crate) note: Option<TextLayout>,
    pub(crate) tabs: TabMap,

    pub(crate) spans: Vec<(Range<usize>, SynRole)>,

    pub(crate) disp: String,

    pub(crate) rows: usize,
}
