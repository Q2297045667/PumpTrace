use super::{Backlog, WRITE_LIMIT};
use crate::{events::Capture, new_uuid, storage::Journal, warn};
use anyhow::Result;
use std::{path::Path, time::Instant};

impl Capture {
    pub(crate) fn open(dir: &Path, db: &Journal) -> Result<Self> {
        let disk = Backlog::open(dir, db.identity(new_uuid)?)?;
        Ok(Self {
            writes: crate::events::WriteStats {
                peak: disk.count,
                ..Default::default()
            },
            failed: disk.count != 0,
            disk,
            ..Self::default()
        })
    }

    fn next_batch(&mut self) -> (String, usize) {
        if let Some(retry) = &self.retry {
            return retry.clone();
        }
        if std::mem::take(&mut self.needs_sort) {
            self.ready.sort_unstable_by_key(|e| e.id);
        }
        (new_uuid(), self.ready.len().min(WRITE_LIMIT))
    }

    fn dequeue(&mut self, n: usize) {
        self.ready.drain(..n);
        self.retry = None;
    }

    pub(in crate::events) fn spill_batch(&mut self) -> Result<()> {
        let (key, n) = self.next_batch();
        self.disk.store(&self.ready[..n], key)?;
        self.dequeue(n);
        Ok(())
    }

    fn spill(&mut self, drain: bool) {
        while !self.ready.is_empty() {
            if let Err(error) = self.spill_batch() {
                warn(format!("could not save pending history: {error:#}"));
                break;
            }
            if !drain {
                break;
            }
        }
    }

    fn persist(&mut self, db: &mut Journal) -> Result<()> {
        if self.disk.count > 0 {
            return self.disk.recover(db);
        }
        let (key, n) = self.next_batch();
        if self.retry.is_some() && db.received(&key)? {
            self.dequeue(n);
            return Ok(());
        }

        // A killed process cannot spill a transaction that is already in flight.
        // Keep the file until COMMIT succeeds, including on a lost reply.
        let edits = &self.ready[..n];
        match self.disk.store(edits, key.clone()) {
            Ok(()) => {
                self.disk.checkpoint_failed = false;
                let result = db.append_batches(edits, &[(0, &key)]);
                self.dequeue(n);
                result?;
                self.disk.remove_first()
            }
            Err(error) => {
                // A full local volume should not take down a working remote journal.
                if !self.disk.checkpoint_failed {
                    warn(format!(
                        "history checkpoint failed, writing directly: {error:#}"
                    ));
                    self.disk.checkpoint_failed = true;
                }
                self.retry = Some((key.clone(), n));
                db.append_batches(edits, &[(0, &key)])?;
                self.dequeue(n);
                Ok(())
            }
        }
    }
}

impl crate::Runtime {
    // Only the database retry waits. Checkpoint new observations while the
    // server is down and while older batches are still being imported.
    pub(in crate::events) fn write_tick(&mut self) {
        if self.paused {
            self.capture.spill(false);
            self.capture.failed |= self.capture.disk.count > 0;
            return;
        }
        if self.capture.retry_ticks > 1 {
            self.capture.retry_ticks -= 1;
            self.capture.spill(false);
            return;
        }
        self.save(false);
        if self.capture.failed && self.capture.retry_ticks == 0 {
            self.capture.spill(false);
        }
    }

    pub(crate) fn save(&mut self, drain: bool) {
        while self.capture.backlog().0 > 0 {
            let start = Instant::now();
            let result = self.capture.persist(&mut self.db);
            let writes = &mut self.capture.writes;
            writes.slowest = writes.slowest.max(start.elapsed());
            if let Err(error) = result {
                writes.failures = writes.failures.saturating_add(1);
                if self.capture.retry_ticks == 0 {
                    warn(format!("history write failed: {error:#}"));
                }
                self.capture.failed = true;
                const RETRY_TICKS: u8 = 20;
                self.capture.retry_ticks = RETRY_TICKS;
                self.capture.spill(drain);
                break;
            }
            writes.batches = writes.batches.saturating_add(1);
            self.capture.retry_ticks = 0;
            self.capture.failed = self.capture.disk.count > 0 || self.capture.retry.is_some();
            if !drain {
                break;
            }
        }
    }
}
