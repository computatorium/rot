#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Undo<T> {
    done: Vec<T>,
    undone: Vec<T>,
}

impl<T> Default for Undo<T> {
    fn default() -> Undo<T> {
        Undo {
            done: Vec::new(),
            undone: Vec::new(),
        }
    }
}

impl<T> Undo<T> {
    pub fn record(&mut self, item: T) {
        self.undone.clear();
        self.done.push(item);
    }

    pub fn undo(&mut self) -> Option<&T> {
        let item = self.done.pop()?;
        self.undone.push(item);
        self.undone.last()
    }

    pub fn redo(&mut self) -> Option<&T> {
        let item = self.undone.pop()?;
        self.done.push(item);
        self.done.last()
    }

    pub fn done(&self) -> &[T] {
        &self.done
    }

    pub fn next_redo(&self) -> Option<&T> {
        self.undone.last()
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    pub fn clear(&mut self) {
        self.done.clear();
        self.undone.clear();
    }
}
