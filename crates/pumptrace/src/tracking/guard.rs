use super::Tracker;
use crate::{Trace, storage::Store};

// A callback may yield before the pre-event snapshot is registered, or
// after removing it for comparison. Keep overlapping replays out of both gaps.
pub(super) struct Sampling<'a> {
    trace: &'a Trace,
    stores: &'a [Store],
}

impl Drop for Sampling<'_> {
    fn drop(&mut self) {
        self.trace.lock().tracker.release(self.stores);
    }
}

impl Tracker {
    pub(crate) fn protect(&mut self, id: &str, delay: u8) {
        self.protected.insert(id.to_owned(), delay);
    }

    fn reserve(&mut self, stores: &[Store]) {
        for store in stores {
            *self.sampling.entry(store.clone()).or_default() += 1;
        }
    }

    pub(super) fn reserve_for<'a>(
        &mut self,
        trace: &'a Trace,
        stores: &'a [Store],
    ) -> Sampling<'a> {
        self.reserve(stores);
        Sampling { trace, stores }
    }

    fn release(&mut self, stores: &[Store]) {
        for store in stores {
            if let Some(count) = self.sampling.get_mut(store) {
                *count -= 1;
                if *count == 0 {
                    self.sampling.remove(store);
                }
            }
        }
    }

    fn protected(&self, store: &Store) -> bool {
        self.replay.contains(store)
            || matches!(store, Store::Player(id) | Store::Ender(id) if self.held.contains(id))
            || matches!(store, Store::Ground(id) if self.protected.contains_key(id))
    }
}

impl Trace {
    pub(super) fn reserve_samples<'a>(&'a self, stores: &'a [Store]) -> Option<Sampling<'a>> {
        let mut rt = self.lock();
        if stores.iter().any(|s| rt.tracker.protected(s)) {
            return None;
        }
        Some(rt.tracker.reserve_for(self, stores))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Location;

    #[test]
    fn nested_hopper_snapshots_block_replay_until_the_last_read() {
        let mut tracker = Tracker::default();
        let ground = Store::Ground("drop".into());
        let hopper = Store::Container(
            Location {
                world: "world".into(),
                xyz: [1, 2, 3],
            },
            "minecraft:hopper".into(),
        );
        let pickup = [ground.clone(), hopper.clone()];
        let export = std::slice::from_ref(&hopper);
        tracker.reserve(&pickup);
        tracker.reserve(export);
        tracker.release(&pickup);
        assert!(tracker.in_use(&hopper));
        assert!(!tracker.in_use(&ground));
        tracker.release(export);
        assert!(!tracker.in_use(&hopper));
    }
}
