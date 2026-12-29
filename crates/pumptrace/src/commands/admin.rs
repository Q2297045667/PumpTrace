use super::Session;
use anyhow::Result;

impl Session<'_> {
    pub(super) fn help(&self) -> i32 {
        self.send("help", &[]);
        1
    }

    pub(super) fn status(&self) -> Result<i32> {
        let ((total, pending, queued, offline), lost, failed) = {
            let rt = self.trace.lock();
            (rt.db.stats()?, rt.capture.lost.total(), rt.capture.failed)
        };
        self.send(
            "status",
            &[
                (
                    "database",
                    self.trace.settings().config.database.label().into(),
                ),
                ("version", env!("CARGO_PKG_VERSION").into()),
                ("count", total.to_string()),
                ("pending", (pending - queued).to_string()),
                ("queued", queued.to_string()),
                ("offline", offline.to_string()),
                ("lost", lost.to_string()),
            ],
        );
        if failed {
            return Ok(self.fail("error"));
        }

        Ok(1)
    }

    pub(super) fn reload(&self) -> i32 {
        match self.trace.reload() {
            Ok(count) => {
                let language = self.language();
                language.send(self.sender, "reload.done", &[]);
                language.send(
                    self.sender,
                    "reload.languages",
                    &[("count", count.to_string())],
                );
                1
            }
            Err(error) => {
                crate::warn(format!("reload failed: {error:#}"));
                self.fail("reload.failed")
            }
        }
    }

    pub(super) fn consumer(&self, input: &str) -> i32 {
        let pause = match input {
            "pause" | "resume" if !self.sender.is_console() => {
                return self.fail("consumer.console");
            }
            "pause" => Some(true),
            "resume" => Some(false),
            "" | "status" | "flush" => None,
            _ => return self.fail("consumer.usage"),
        };
        let flush = matches!(input, "flush" | "resume");
        let (count, ready, pending, lost, failed, paused, disk, writes) = {
            let mut rt = self.trace.lock();
            if let Some(paused) = pause {
                rt.paused = paused;
            }
            let (count, _) = rt.capture.backlog();
            let failures = rt.capture.writes.failures;
            if flush {
                // A running writer will finish the queue on subsequent ticks.
                // During an explicit pause no background task can take over.
                let drain = rt.paused;
                rt.save(drain);
            }
            let (ready, pending) = rt.capture.backlog();
            (
                count,
                ready,
                pending,
                rt.capture.lost,
                if flush {
                    rt.capture.writes.failures != failures
                } else {
                    rt.capture.failed
                },
                rt.paused,
                rt.capture.on_disk(),
                rt.capture.writes,
            )
        };
        self.send(
            if paused {
                "consumer.paused"
            } else {
                "consumer.running"
            },
            &[],
        );
        self.send(
            "consumer.status",
            &[
                ("ready", ready.to_string()),
                ("pending", pending.to_string()),
                ("lost", lost.total().to_string()),
            ],
        );
        if lost.total() > 0 {
            self.send(
                "consumer.losses",
                &[
                    ("full", lost.full_queue.to_string()),
                    ("unloaded", lost.unloaded.to_string()),
                    ("inventory", lost.inventory.to_string()),
                    ("explosion", lost.explosion_limit.to_string()),
                    ("piston", lost.piston_limit.to_string()),
                ],
            );
        }
        self.send(
            "consumer.writes",
            &[
                ("disk", disk.to_string()),
                ("peak", writes.peak.to_string()),
                ("batches", writes.batches.to_string()),
                ("failed", writes.failures.to_string()),
                (
                    "slowest",
                    format!("{:.2}", writes.slowest.as_secs_f64() * 1000.0),
                ),
            ],
        );
        if failed {
            return self.fail("error");
        }
        if flush {
            if ready == 0 {
                self.send("consumer.flushed", &[("count", count.to_string())]);
            } else {
                self.send("consumer.draining", &[("ready", ready.to_string())]);
            }
        }
        1
    }
}
