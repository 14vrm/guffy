//! Track the first creation fence of each resolved texture view under Wine.
//! Adapted from skuza-oss/vodka PR #2424, da4549a (GPL-3.0-or-later).
use std::sync::Mutex;

type Words = [u32; 10];

#[derive(Default)]
pub(crate) struct ViewAges(Mutex<Vec<(Words, u64)>>);

impl ViewAges {
    pub(crate) fn stamp(&self, words: &Words) -> Option<u64> {
        let notes = self.0.try_lock().ok()?;
        notes.iter().find(|(w, _)| w == words).map(|(_, n)| *n)
    }

    pub(crate) fn record(&self, words: Words, started: u64) {
        // A missed record forces another preview. Never block a slot writer.
        if let Ok(mut notes) = self.0.try_lock()
            && !notes.iter().any(|(w, _)| *w == words)
        {
            notes.push((words, started));
        }
    }

    pub(crate) fn ready(&self, words: &Words, finished: u64) -> bool {
        self.stamp(words).is_some_and(|stamp| stamp <= finished)
    }

    pub(crate) fn drained(&self, finished: u64) -> bool {
        self.0
            .try_lock()
            .is_ok_and(|notes| notes.iter().all(|(_, stamp)| *stamp <= finished))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_creation_is_stable_across_rebinds_and_mip_changes() {
        let views = ViewAges::default();
        let a = [0; 10];
        let mut b = a;
        b[9] = 1;
        assert!(!views.ready(&a, 10));
        views.record(a, 3);
        views.record(a, 8);
        views.record(b, 5);
        assert!(!views.ready(&a, 2));
        assert!(views.ready(&a, 3));
        assert!(!views.ready(&b, 3));
        assert!(!views.drained(4));
        assert!(views.drained(5));
    }

    #[test]
    fn busy_history_defers_until_retry() {
        let views = ViewAges::default();
        let lock = views.0.lock().unwrap();
        views.record([0; 10], 3);
        assert!(!views.drained(9));
        drop(lock);
        assert!(!views.ready(&[0; 10], 9));
        views.record([0; 10], 9);
        assert!(views.ready(&[0; 10], 9));
    }
}
