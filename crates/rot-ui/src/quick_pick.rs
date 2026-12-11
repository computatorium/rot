use crate::Container;
use crate::dialog::{
    ButtonRole, DialogButton, DialogLogic, DialogSpec, DialogWidth, Finish, LogicOut, Value,
};
use crate::finder::{Field, Finder};
use crate::layout::{Align, Layout, Space};
use crate::ui::Ui;
use crate::widget::{Event, Id, Key, WidgetId};
use crate::widgets::{Button, List, ListRow, SearchField};

pub const QUICK_KEY: &str = "quick";
pub const QUICK_CANCEL: u32 = 0;
pub const QUICK_OK: u32 = 1;

const VISIBLE_ROWS: usize = 10;

#[derive(Clone, Debug)]
pub struct QuickItem {
    pub label: String,
    pub detail: Option<String>,
}

impl QuickItem {
    pub fn new(label: impl Into<String>) -> QuickItem {
        QuickItem {
            label: label.into(),
            detail: None,
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> QuickItem {
        self.detail = Some(detail.into());
        self
    }
}

pub struct QuickPick {
    title: String,
    placeholder: String,
    items: Vec<QuickItem>,
    selected: Option<usize>,
    action: String,
}

impl QuickPick {
    pub fn new(title: impl Into<String>, items: Vec<QuickItem>) -> QuickPick {
        QuickPick {
            title: title.into(),
            placeholder: "Type to filter".into(),
            items,
            selected: None,
            action: "Go".into(),
        }
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> QuickPick {
        self.placeholder = text.into();
        self
    }

    pub fn action(mut self, label: impl Into<String>) -> QuickPick {
        self.action = label.into();
        self
    }

    pub fn selected(mut self, item: Option<usize>) -> QuickPick {
        self.selected = item;
        self
    }

    pub fn spec(self) -> DialogSpec {
        let mut finder = Finder::new();
        for item in &self.items {
            finder.add([(Field::Title, item.label.as_str())]);
        }
        let logic = Logic {
            shown: (0..self.items.len()).collect(),
            items: self.items,
            finder,
            placeholder: self.placeholder,
            start: self.selected,
            search: None,
            list: None,
        };
        DialogSpec::with_logic(self.title, Box::new(logic))
            .width(DialogWidth::Normal)
            .button(DialogButton::new(
                QUICK_CANCEL,
                "Cancel",
                ButtonRole::Cancel,
            ))
            .button(DialogButton::new(
                QUICK_OK,
                self.action,
                ButtonRole::Primary,
            ))
    }
}

struct Logic {
    items: Vec<QuickItem>,
    shown: Vec<usize>,
    finder: Finder,
    placeholder: String,
    start: Option<usize>,
    search: Option<Id<SearchField>>,
    list: Option<Id<List>>,
}

impl Logic {
    fn rows(&self) -> Vec<ListRow> {
        self.shown
            .iter()
            .filter_map(|i| self.items.get(*i))
            .map(|item| {
                let row = ListRow::new(item.label.as_str());
                match &item.detail {
                    Some(d) => row.detail(d.as_str()),
                    None => row,
                }
            })
            .collect()
    }

    fn refilter(&mut self, ui: &mut Ui) {
        let query = self
            .search
            .and_then(|s| ui.get(s))
            .map(|s| s.value().to_string())
            .unwrap_or_default();
        let found = self.finder.run(&query);
        self.shown = found.iter().map(|f| f.item).collect();
        let mut rows = self.rows();
        for (row, f) in rows.iter_mut().zip(&found) {
            row.marks = f.marks.clone();
        }
        let has = !rows.is_empty();
        if let Some(list) = self.list {
            ui.update(list, |l| {
                let changed = l.set_rows(rows);
                l.set_value(has.then_some(0)) | changed
            });
        }
    }
}

impl DialogLogic for Logic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let column = ui.add(
            body,
            Container::new(),
            Layout::column().gap(Space::Sm).align(Align::Stretch),
        );
        let search = ui.add(
            column,
            SearchField::new().placeholder(self.placeholder.as_str()),
            Layout::default(),
        );
        let list = ui.add(
            column,
            List::new(self.rows())
                .visible_rows(VISIBLE_ROWS)
                .activate_on_click(true),
            Layout::default().grow(1.0),
        );
        let first = self
            .start
            .and_then(|s| self.shown.iter().position(|i| *i == s))
            .or_else(|| (!self.shown.is_empty()).then_some(0));
        ui.update(list, |l| l.set_value(first));
        ui.set_focus(Some(search.id()));
        self.search = Some(search);
        self.list = Some(list);
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        match e {
            Event::Changed(w) if self.search.is_some_and(|s| s.id() == *w) => {
                self.refilter(ui);
                LogicOut::Handled
            }
            Event::Activated(w, _) if self.list.is_some_and(|l| l.id() == *w) => LogicOut::Accept,
            Event::Key(k) if matches!(k.key, Key::Up | Key::Down) => {
                let delta = if k.key == Key::Up { -1 } else { 1 };
                if let Some(list) = self.list {
                    ui.update(list, |l| {
                        l.move_selection(delta);
                        crate::widget::Change::Paint
                    });
                }
                LogicOut::Handled
            }
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish {
        if button != QUICK_OK {
            return Finish::Close(Vec::new());
        }
        let chosen = self
            .list
            .and_then(|l| ui.get(l))
            .and_then(List::value)
            .and_then(|row| self.shown.get(row).copied());
        match chosen {
            Some(item) => Finish::Close(vec![(QUICK_KEY.to_string(), Value::Index(Some(item)))]),
            None => Finish::Stay,
        }
    }
}
