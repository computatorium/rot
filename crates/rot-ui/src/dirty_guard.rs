use crate::dialog::{DISCARD_DISCARD, DISCARD_SAVE, DialogId, DialogResult, confirm_discard};
use crate::ui::Ui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Save,
    Discard,
}

pub struct DirtyGuard<T> {
    pending: Vec<(DialogId, T)>,
}

impl<T> Default for DirtyGuard<T> {
    fn default() -> DirtyGuard<T> {
        DirtyGuard {
            pending: Vec::new(),
        }
    }
}

impl<T> DirtyGuard<T> {
    pub fn new() -> DirtyGuard<T> {
        DirtyGuard::default()
    }

    pub fn ask(&mut self, ui: &mut Ui, names: &[String], then: T) {
        let id = ui.open_dialog(confirm_discard(names));
        self.pending.push((id, then));
    }

    pub fn answer(&mut self, id: DialogId, result: &DialogResult) -> Option<(Option<Verdict>, T)> {
        let at = self.pending.iter().position(|(d, _)| *d == id)?;
        let (_, then) = self.pending.remove(at);
        let verdict = if result.is(DISCARD_SAVE) {
            Some(Verdict::Save)
        } else if result.is(DISCARD_DISCARD) {
            Some(Verdict::Discard)
        } else {
            None
        };
        Some((verdict, then))
    }
}
