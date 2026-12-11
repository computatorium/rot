use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColumnWidth {
    Chars(f32),

    Fr(f32),

    Auto,
}

pub(super) const AUTO_ROWS: usize = 64;

pub(super) const ADVANCE_SAMPLE: &str = "etaoinshrdlucmfwypvbgkjqxz0123456789 ";

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub title: String,
    pub align: Align,

    pub spec: Option<ColumnWidth>,

    pub min_chars: Option<f32>,
    pub width: f32,
    pub min_w: f32,
    pub max_w: f32,

    pub user_sized: bool,
    pub resizable: bool,
    pub sortable: bool,

    pub numeric: bool,
    pub visible: bool,

    pub editable: bool,

    pub edit_stem: bool,
}

impl Column {
    pub fn new(title: impl Into<String>) -> Column {
        Column {
            title: title.into(),
            align: Align::Start,
            spec: None,
            min_chars: None,
            width: 0.0,
            min_w: 0.0,
            max_w: f32::INFINITY,
            user_sized: false,
            resizable: true,
            sortable: false,
            numeric: false,
            visible: true,
            editable: false,
            edit_stem: false,
        }
    }
    pub fn width(mut self, w: ColumnWidth) -> Column {
        self.spec = Some(w);
        self
    }

    pub fn chars(self, n: f32) -> Column {
        self.width(ColumnWidth::Chars(n))
    }

    pub fn min_chars(mut self, n: f32) -> Column {
        self.min_chars = Some(n);
        self
    }
    pub fn align(mut self, a: Align) -> Column {
        self.align = a;
        self
    }

    pub fn numeric(mut self, n: bool) -> Column {
        self.numeric = n;
        self.align = if n { Align::End } else { Align::Start };
        self
    }
    pub fn sortable(mut self, s: bool) -> Column {
        self.sortable = s;
        self
    }
    pub fn resizable(mut self, r: bool) -> Column {
        self.resizable = r;
        self
    }
    pub fn visible(mut self, v: bool) -> Column {
        self.visible = v;
        self
    }

    pub fn editable(mut self, e: bool, stem: bool) -> Column {
        self.editable = e;
        self.edit_stem = stem;
        self
    }
}

pub(super) fn spans<'a>(
    columns: &'a [Column],
    order: &'a [usize],
    mut x: f32,
) -> impl Iterator<Item = (usize, &'a Column, f32, f32)> + 'a {
    order
        .iter()
        .filter_map(|i| columns.get(*i).map(|c| (*i, c)))
        .filter(|(_, c)| c.visible)
        .map(move |(i, c)| {
            let x0 = x;
            x += c.width;
            (i, c, x0, x)
        })
}

impl<M: TableModel> Table<M> {
    pub(super) fn char_advance(&mut self, cx: &mut MeasureCx<'_>, style: &TextStyle) -> f32 {
        let key = style.key();
        if let Some((k, a)) = self.advance
            && k == key
        {
            return a;
        }
        let n = ADVANCE_SAMPLE.chars().count().max(1) as f32;
        let a = cx
            .text
            .layout(ADVANCE_SAMPLE, style, None, cx.scale)
            .width()
            / n;
        self.advance = Some((key, a));
        a
    }

    pub(super) fn resolve_widths(
        &mut self,
        cx: &mut MeasureCx<'_>,
        look: &crate::Look,
        avail: f32,
    ) {
        let m = cx.theme.metrics;
        let style = cx.theme.text_style(look).clone();
        let adv = self.char_advance(cx, &style);
        let key = (style.key(), self.model.len());
        let auto_stale = self.auto_key != Some(key);
        self.auto_key = Some(key);
        let pad = 2.0 * look.pad_x + m.mark;
        for i in 0..self.columns.len() {
            let Some(c) = self.columns.get(i) else { break };
            let min_w = c.min_chars.map_or(m.column_min_w, |n| n * adv + pad);
            let sized = c.user_sized;
            let auto = !sized && c.spec == Some(ColumnWidth::Auto);
            let w = match (sized, c.spec) {
                (true, _) | (_, Some(ColumnWidth::Fr(_))) => c.width,
                (false, Some(ColumnWidth::Chars(n))) => n * adv + pad,
                (false, Some(ColumnWidth::Auto)) => c.width,
                (false, None) => m.column_w,
            };
            let content = (auto && (auto_stale || c.width <= 0.0))
                .then(|| self.auto_content(cx, &style, i, pad));
            if let Some(c) = self.columns.get_mut(i) {
                c.min_w = min_w;
                c.width = content.unwrap_or(w).clamp(min_w, c.max_w.max(min_w));
            }
        }
        self.share_remaining(avail);
    }

    pub(super) fn auto_content(
        &self,
        cx: &mut MeasureCx<'_>,
        style: &TextStyle,
        col: usize,
        pad: f32,
    ) -> f32 {
        let title = self.columns.get(col).map_or("", |c| c.title.as_str());
        let mut w = cx.text.layout_cached(title, style, None, cx.scale).width();
        for row in 0..self.model.len().min(AUTO_ROWS) {
            let cell = self.model.cell(row, col);
            w = w.max(
                cx.text
                    .layout_cached(&cell.text, style, None, cx.scale)
                    .width(),
            );
        }
        w + pad
    }

    pub(super) fn share_remaining(&mut self, avail: f32) {
        let fr = |c: &Column| match c.spec {
            Some(ColumnWidth::Fr(w)) if !c.user_sized && c.visible => Some(w.max(0.0)),
            _ => None,
        };
        let total: f32 = self.columns.iter().filter_map(fr).sum();
        if total <= 0.0 {
            return;
        }
        let taken: f32 = self
            .columns
            .iter()
            .filter(|c| c.visible && fr(c).is_none())
            .map(|c| c.width)
            .sum();
        let left = (avail - taken).max(0.0);
        for c in &mut self.columns {
            if let Some(w) = fr(c) {
                c.width = (left * w / total).clamp(c.min_w, c.max_w.max(c.min_w));
            }
        }
    }
}
