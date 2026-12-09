use crate::layout::Layout;
use crate::popup::{KeyAction, PopupContent, PopupResult};
use crate::ui::Ui;
use crate::widget::{Event, Id, Key, KeyPress};
use crate::widgets::{List, ListRow};

const ROWS: usize = 8;

pub(crate) struct CompleteList {
    items: Vec<String>,
    list: Option<Id<List>>,
}

impl CompleteList {
    pub(crate) fn new(items: Vec<String>) -> CompleteList {
        CompleteList { items, list: None }
    }
}

impl PopupContent for CompleteList {
    fn build(&mut self, ui: &mut Ui) {
        let root = ui.root();
        let rows = self.items.iter().map(|w| ListRow::new(w.clone())).collect();
        let list = ui.add(
            root,
            List::new(rows)
                .visible_rows(self.items.len().clamp(1, ROWS))
                .activate_on_click(true),
            Layout::default().grow(1.0),
        );
        if let Some(l) = ui.get_mut(list) {
            l.set_value(Some(0));
        }
        self.list = Some(list);
        ui.set_focus(Some(list.id()));
    }

    fn event(&mut self, _ui: &mut Ui, e: Event) -> Option<PopupResult> {
        match e {
            Event::Activated(w, row) if self.list.is_some_and(|l| w == l) => {
                Some(PopupResult::Index(row))
            }
            _ => None,
        }
    }

    fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> KeyAction {
        let Some(list) = self.list else {
            return KeyAction::Pass;
        };
        let current = ui.get(list).and_then(List::value);
        let Some(l) = ui.get_mut(list) else {
            return KeyAction::Pass;
        };
        match k.key {
            Key::Down => l.move_selection(1),
            Key::Up => l.move_selection(-1),
            Key::PageDown => l.move_selection(ROWS as isize - 1),
            Key::PageUp => l.move_selection(1 - ROWS as isize),
            Key::Enter | Key::Tab => {
                return match current {
                    Some(i) => KeyAction::Close(PopupResult::Index(i)),
                    None => KeyAction::Close(PopupResult::Dismissed),
                };
            }
            _ => return KeyAction::Close(PopupResult::Dismissed),
        }
        KeyAction::Used
    }
}
