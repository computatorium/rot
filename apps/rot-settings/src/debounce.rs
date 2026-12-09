pub const DELAY: std::time::Duration = std::time::Duration::from_millis(300);

#[derive(Debug)]
pub struct Debounce<V> {
    next: u64,
    pending: Vec<(String, u64, V)>,
}

impl<V> Default for Debounce<V> {
    fn default() -> Self {
        Debounce {
            next: 1,
            pending: Vec::new(),
        }
    }
}

impl<V> Debounce<V> {
    pub fn touch(&mut self, key: &str, value: V) -> u64 {
        let seq = self.next;
        self.next += 1;
        match self.pending.iter_mut().find(|(k, ..)| k == key) {
            Some(p) => (p.1, p.2) = (seq, value),
            None => self.pending.push((key.to_string(), seq, value)),
        }
        seq
    }

    pub fn due(&mut self, key: &str, seq: u64) -> Option<V> {
        let i = self
            .pending
            .iter()
            .position(|(k, g, _)| k == key && *g == seq)?;
        Some(self.pending.remove(i).2)
    }

    pub fn cancel(&mut self, key: &str) {
        self.pending.retain(|(k, ..)| k != key);
    }

    pub fn take(&mut self, key: &str) -> Option<V> {
        let i = self.pending.iter().position(|(k, ..)| k == key)?;
        Some(self.pending.remove(i).2)
    }

    pub fn take_all(&mut self) -> Vec<(String, V)> {
        self.pending.drain(..).map(|(k, _, v)| (k, v)).collect()
    }
}
