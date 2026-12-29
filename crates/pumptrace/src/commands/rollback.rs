use super::{Session, query::Query};
use crate::{filter::Filter, now, presentation::history::age, rollback::Targets};
use anyhow::Result;

impl Session<'_> {
    pub(super) fn batches(&self) -> Result<i32> {
        let trace = self.trace;
        let batches = trace.lock().db.recent(trace.settings().config.page_size)?;
        if batches.is_empty() {
            self.send("empty", &[])
        }
        let language = self.language();
        for b in batches {
            let action = b.source.map_or_else(
                || language.text("rollback", &[]),
                |id| format!("{} #{id}", language.text("restore", &[])),
            );
            language.send(
                self.sender,
                if b.queued { "batch.queued" } else { "batch" },
                &[
                    ("id", b.id.to_string()),
                    ("age", age(b.time)),
                    ("who", b.operator),
                    ("action", action),
                    ("done", b.done.to_string()),
                    ("skipped", b.skipped.to_string()),
                    ("pending", b.pending.to_string()),
                ],
            );
        }

        Ok(1)
    }

    pub(super) async fn filtered_preview(&self, input: &str, kind: Query) -> Result<i32> {
        let mut filter = match self.criteria(kind, input) {
            Ok(query) => query.filter,
            Err(key) => return Ok(self.fail(key)),
        };
        if !self.authorize_filter(&mut filter).await {
            return Ok(self.fail("denied"));
        }
        let restore = kind == Query::Restore;
        let limit = self.trace.settings().config.max_edits;
        let rows = if restore {
            self.trace.lock().db.rolled(&filter, limit)?
        } else {
            self.trace
                .lock()
                .db
                .select(&filter, now(), limit, true, None)?
        };
        if let Some(first) = rows.first() {
            if let Some(users) = &filter.user {
                for name in users.split(',') {
                    let mut matched = rows.iter().filter(|e| e.player.eq_ignore_ascii_case(name));
                    if let Some(one) = matched.next()
                        && matched.any(|e| e.uuid != one.uuid)
                    {
                        return Ok(self.fail("ambiguous"));
                    }
                }
            }
            if restore && rows.iter().any(|e| e.rolled_by != first.rolled_by) {
                return Ok(self.fail("restore.multiple"));
            }
        }
        let source = rows.first().and_then(|e| e.rolled_by);
        self.preview(rows, source).await
    }

    pub(super) async fn restore(&self, input: &str) -> Result<i32> {
        let trace = self.trace;
        if input.contains(':') {
            return self.filtered_preview(input, Query::Restore).await;
        }
        let mut terms = input.split_whitespace();
        let id = terms.next().and_then(|v| v.parse::<i64>().ok());
        if terms.any(|v| !matches!(v, "#preview" | "#silent" | "#verbose")) {
            return Ok(self.fail("restore.usage"));
        }
        let Some(id) = id.filter(|id| *id > 0) else {
            return Ok(self.fail("restore.usage"));
        };
        let waiting = trace.lock().db.queued(id)?;
        if let Some(uuid) = waiting {
            self.send(
                "queue.cancel.preview",
                &[("batch", id.to_string()), ("uuid", uuid)],
            );
            return Ok(self.offer(Targets::Cancel(id), Some(id)));
        }
        let rows = trace.lock().db.select(
            &Filter {
                sensitive: true,
                ..Filter::default()
            },
            now(),
            trace.settings().config.max_edits,
            false,
            Some(id),
        )?;
        self.preview(rows, Some(id)).await
    }

    pub(super) async fn undo(&self) -> Result<i32> {
        let limit = self.trace.settings().config.max_edits;
        let last = self.trace.lock().db.last_batch(&self.owner)?;
        let Some((batch, restored)) = last else {
            return Ok(self.fail("undo.empty"));
        };
        // A restore may have skipped entries. Undo exactly its successful members.
        let source = (!restored).then_some(batch);
        let edits = self.trace.lock().db.successful_members(batch, limit)?;
        if edits.iter().any(|e| e.rolled_by != source) {
            return Ok(self.fail("undo.empty"));
        }
        self.send(
            if restored {
                "undo.rollback"
            } else {
                "undo.preview"
            },
            &[("batch", batch.to_string())],
        );
        self.preview(edits, source).await
    }
}
