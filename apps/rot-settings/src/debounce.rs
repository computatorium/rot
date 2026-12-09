//! Trailing-edge debounce for continuous controls (spin box stepping, typed
//! values): the write happens once, after the value has been quiet for the
//! delay. Timer-free: the caller schedules a message carrying the
//! sequence number `touch` returned, and `due` accepts only the newest one.

/// Quiet time before a continuous control's value is written.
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
    /// Record the latest value for `key`; returns the sequence number to hand
    /// to [`Debounce::due`] when the quiet time has passed.
    pub fn touch(&mut self, key: &str, value: V) -> u64 {
        let seq = self.next;
        self.next += 1;
        match self.pending.iter_mut().find(|(k, ..)| k == key) {
            Some(p) => (p.1, p.2) = (seq, value),
            None => self.pending.push((key.to_string(), seq, value)),
        }
        seq
    }

    /// The value to write, if `seq` is still the newest touch of `key`.
    pub fn due(&mut self, key: &str, seq: u64) -> Option<V> {
        let i = self
            .pending
            .iter()
            .position(|(k, g, _)| k == key && *g == seq)?;
        Some(self.pending.remove(i).2)
    }

    /// Forget `key` (it was written or reset another way).
    pub fn cancel(&mut self, key: &str) {
        self.pending.retain(|(k, ..)| k != key);
    }

    /// Take the pending value of `key` now, if any.
    pub fn take(&mut self, key: &str) -> Option<V> {
        let i = self.pending.iter().position(|(k, ..)| k == key)?;
        Some(self.pending.remove(i).2)
    }

    /// Everything still waiting, oldest first (page change, quit).
    pub fn take_all(&mut self) -> Vec<(String, V)> {
        self.pending.drain(..).map(|(k, _, v)| (k, v)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_touch_fires() {
        let mut d = Debounce::default();
        let g1 = d.touch("gaps", 1);
        let g2 = d.touch("gaps", 2);
        let g3 = d.touch("gaps", 3);
        assert_eq!(d.due("gaps", g1), None);
        assert_eq!(d.due("gaps", g2), None);
        assert_eq!(d.due("gaps", g3), Some(3));
        assert_eq!(d.due("gaps", g3), None, "fires once");
        assert!(d.take_all().is_empty());
    }

    #[test]
    fn keys_are_independent_and_cancel_forgets() {
        let mut d = Debounce::default();
        let a = d.touch("a", 1);
        let b = d.touch("b", 2);
        assert_eq!(d.due("a", a), Some(1));
        d.cancel("b");
        assert_eq!(d.due("b", b), None);
    }

    #[test]
    fn take_all_flushes_in_touch_order() {
        let mut d = Debounce::default();
        d.touch("a", 1);
        d.touch("b", 2);
        d.touch("a", 3);
        assert_eq!(d.take_all(), vec![("a".into(), 3), ("b".into(), 2)]);
        assert!(d.take_all().is_empty());
    }
}
