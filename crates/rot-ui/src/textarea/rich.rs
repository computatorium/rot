use std::ops::Range;
use std::rc::Rc;

use rot_text::Align;
use rot_theme::Rgba;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SizeStep {
    Small,
    #[default]
    Normal,
    Large,
    Larger,
    Huge,
}

const SIZE_RATIO: f32 = 1.2;

impl SizeStep {
    pub const ALL: [SizeStep; 5] = [
        SizeStep::Small,
        SizeStep::Normal,
        SizeStep::Large,
        SizeStep::Larger,
        SizeStep::Huge,
    ];

    pub fn factor(self) -> f32 {
        SIZE_RATIO.powi(match self {
            SizeStep::Small => -1,
            SizeStep::Normal => 0,
            SizeStep::Large => 1,
            SizeStep::Larger => 2,
            SizeStep::Huge => 3,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            SizeStep::Small => "Small",
            SizeStep::Normal => "Normal",
            SizeStep::Large => "Large",
            SizeStep::Larger => "Larger",
            SizeStep::Huge => "Huge",
        }
    }

    pub(crate) fn class(self) -> Option<&'static str> {
        match self {
            SizeStep::Small => Some("small"),
            SizeStep::Normal => None,
            SizeStep::Large => Some("large"),
            SizeStep::Larger => Some("larger"),
            SizeStep::Huge => Some("huge"),
        }
    }

    pub(crate) fn from_class(c: &str) -> Option<SizeStep> {
        SizeStep::ALL.into_iter().find(|s| s.class() == Some(c))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CharStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Option<Rgba>,
    pub highlight: Option<Rgba>,
    pub family: Option<Rc<str>>,
    pub size: SizeStep,
    pub link: Option<Rc<str>>,
}

impl CharStyle {
    pub fn is_plain(&self) -> bool {
        *self == CharStyle::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListKind {
    #[default]
    None,
    Bullet,
    Number,
    Check {
        done: bool,
    },
}

impl ListKind {
    pub(crate) fn same_list(self, o: ListKind) -> bool {
        matches!(
            (self, o),
            (ListKind::Bullet, ListKind::Bullet)
                | (ListKind::Number, ListKind::Number)
                | (ListKind::Check { .. }, ListKind::Check { .. })
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Para {
    pub align: Align,
    pub list: ListKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichText {
    pub text: String,
    pub runs: Vec<(Range<usize>, CharStyle)>,
    pub paras: Vec<Para>,
}

impl RichText {
    pub fn plain(text: &str) -> RichText {
        RichText {
            text: text.to_string(),
            runs: Vec::new(),
            paras: vec![Para::default(); text.split('\n').count()],
        }
    }

    pub fn push_line(&mut self, other: RichText) {
        let base = self.text.len() + 1;
        self.text.push('\n');
        self.text.push_str(&other.text);
        self.runs.extend(
            other
                .runs
                .into_iter()
                .map(|(r, s)| (r.start + base..r.end + base, s)),
        );
        self.paras.extend(other.paras);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub(crate) range: Range<usize>,
    pub(crate) style: CharStyle,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Slice {
    pub(crate) runs: Vec<Run>,
    pub(crate) paras: Vec<Para>,
}

impl Slice {
    pub(crate) fn restyle(&mut self, len: usize, f: &dyn Fn(&mut CharStyle)) {
        let mut out = Vec::with_capacity(self.runs.len() * 2 + 1);
        let mut at = 0;
        for r in self.runs.drain(..) {
            if r.range.start > at {
                out.push(Run {
                    range: at..r.range.start,
                    style: CharStyle::default(),
                });
            }
            at = r.range.end;
            out.push(r);
        }
        if at < len {
            out.push(Run {
                range: at..len,
                style: CharStyle::default(),
            });
        }
        for r in &mut out {
            f(&mut r.style);
        }
        self.runs = out;
        tidy(&mut self.runs);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RichDelta {
    pub(crate) before: Slice,
    pub(crate) after: Slice,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rich {
    runs: Vec<Run>,
    paras: Vec<Para>,
}

pub(crate) struct Splice {
    pub(crate) at: usize,
    pub(crate) removed: usize,
    pub(crate) inserted: usize,
    pub(crate) first_line: usize,
    pub(crate) removed_lines: usize,
    pub(crate) inserted_lines: usize,
    pub(crate) line_start: bool,
}

fn tidy(runs: &mut Vec<Run>) {
    runs.retain(|r| r.range.start < r.range.end && !r.style.is_plain());
    let mut out: Vec<Run> = Vec::with_capacity(runs.len());
    for r in runs.drain(..) {
        match out.last_mut() {
            Some(p) if p.range.end == r.range.start && p.style == r.style => {
                p.range.end = r.range.end
            }
            _ => out.push(r),
        }
    }
    *runs = out;
}

impl Rich {
    pub(crate) fn new(lines: usize) -> Rich {
        Rich {
            runs: Vec::new(),
            paras: vec![Para::default(); lines.max(1)],
        }
    }

    pub(crate) fn from_text(t: &RichText, lines: usize) -> Rich {
        let mut runs: Vec<Run> = t
            .runs
            .iter()
            .filter(|(r, _)| r.end <= t.text.len())
            .map(|(r, s)| Run {
                range: r.clone(),
                style: s.clone(),
            })
            .collect();
        runs.sort_by_key(|r| r.range.start);
        let mut end = 0;
        for r in &mut runs {
            r.range.start = r.range.start.max(end);
            r.range.end = r.range.end.max(r.range.start);
            end = r.range.end;
        }
        tidy(&mut runs);
        let mut paras = t.paras.clone();
        paras.resize(lines.max(1), Para::default());
        Rich { runs, paras }
    }

    pub(crate) fn extract(&self, r: Range<usize>, lines: Range<usize>, text: String) -> RichText {
        let s = self.slice(r, lines);
        RichText {
            text,
            runs: s.runs.into_iter().map(|r| (r.range, r.style)).collect(),
            paras: s.paras,
        }
    }

    pub(crate) fn splice(&mut self, e: &Splice) {
        let end = e.at + e.removed;
        let del = |p: usize| {
            if p <= e.at {
                p
            } else if p >= end {
                p - e.removed
            } else {
                e.at
            }
        };
        let n = e.inserted;
        let mut grew = false;
        for r in &mut self.runs {
            let (s, t) = (del(r.range.start), del(r.range.end));
            let (s, t) = if s < e.at && t >= e.at && !(e.line_start && t == e.at) {
                grew = true;
                (s, t + n)
            } else if s >= e.at {
                (s + n, t + n)
            } else {
                (s, t)
            };
            r.range = s..t;
        }
        if !grew
            && e.line_start
            && n > 0
            && let Some(r) = self.runs.iter_mut().find(|r| r.range.start == e.at + n)
        {
            r.range.start = e.at;
        }
        tidy(&mut self.runs);
        let mut keep = self.paras.get(e.first_line).copied().unwrap_or_default();
        if let ListKind::Check { .. } = keep.list {
            keep.list = ListKind::Check { done: false };
        }
        let len = self.paras.len();
        let lo = (e.first_line + 1).min(len);
        let hi = (e.first_line + 1 + e.removed_lines).min(len);
        self.paras
            .splice(lo..hi, std::iter::repeat_n(keep, e.inserted_lines));
        if self.paras.is_empty() {
            self.paras.push(Para::default());
        }
    }

    pub(crate) fn slice(&self, r: Range<usize>, lines: Range<usize>) -> Slice {
        let runs = self
            .runs_in(r.start, r.end)
            .filter_map(|run| {
                let (s, t) = (run.range.start.max(r.start), run.range.end.min(r.end));
                (s < t).then(|| Run {
                    range: s - r.start..t - r.start,
                    style: run.style.clone(),
                })
            })
            .collect();
        let paras = self.paras.get(lines).unwrap_or_default().to_vec();
        Slice { runs, paras }
    }

    pub(crate) fn restore(&mut self, at: usize, len: usize, first_line: usize, s: &Slice) {
        let end = at + len;
        let mut out = Vec::with_capacity(self.runs.len() + s.runs.len() + 1);
        let mut placed = false;
        for r in self.runs.drain(..) {
            if r.range.end <= at {
                out.push(r);
                continue;
            }
            if r.range.start < at {
                out.push(Run {
                    range: r.range.start..at,
                    style: r.style.clone(),
                });
            }
            if !placed {
                placed = true;
                out.extend(s.runs.iter().map(|x| Run {
                    range: x.range.start + at..x.range.end + at,
                    style: x.style.clone(),
                }));
            }
            if r.range.end > end {
                out.push(Run {
                    range: r.range.start.max(end)..r.range.end,
                    style: r.style,
                });
            }
        }
        if !placed {
            out.extend(s.runs.iter().map(|x| Run {
                range: x.range.start + at..x.range.end + at,
                style: x.style.clone(),
            }));
        }
        self.runs = out;
        tidy(&mut self.runs);
        for (i, p) in s.paras.iter().enumerate() {
            if let Some(slot) = self.paras.get_mut(first_line + i) {
                *slot = *p;
            }
        }
    }

    pub(crate) fn runs_in(&self, lo: usize, hi: usize) -> impl Iterator<Item = &Run> {
        let first = self.runs.partition_point(|r| r.range.end <= lo);
        self.runs
            .get(first..)
            .unwrap_or_default()
            .iter()
            .take_while(move |r| r.range.start < hi)
    }

    pub(crate) fn style_at(&self, p: usize, line_start: bool) -> CharStyle {
        let probe = if line_start || p == 0 { p } else { p - 1 };
        self.runs_in(probe, probe + 1)
            .find(|r| r.range.start <= probe && probe < r.range.end)
            .map(|r| r.style.clone())
            .unwrap_or_default()
    }

    pub(crate) fn para(&self, line: usize) -> Para {
        self.paras.get(line).copied().unwrap_or_default()
    }

    pub(crate) fn number_of(&self, line: usize) -> usize {
        let before = self.paras.get(..line).unwrap_or_default();
        1 + before
            .iter()
            .rev()
            .take_while(|p| p.list == ListKind::Number)
            .count()
    }
}
