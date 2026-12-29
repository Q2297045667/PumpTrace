//! Checkpoint verified history before committing it. Recovery only writes
//! history and logout snapshots, never inventory or world operations.

mod profiles;
#[cfg(test)]
mod tests;
mod writer;

use super::Edit;
use crate::storage::Journal;
use anyhow::{Context, Result, ensure};
use std::{
    collections::VecDeque,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const WRITE_LIMIT: usize = 256;
const MAX_FILES: usize = 2048;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Backlog {
    dir: PathBuf,
    database: String,
    files: VecDeque<Chunk>,
    profiles: std::collections::BTreeSet<String>,
    checkpoint_failed: bool,
    recovered_profile: bool,
    pub(super) count: usize,
}

struct Chunk {
    path: PathBuf,
    sequence: u64,
    count: usize,
    receipt: String,
}

impl Backlog {
    fn open(dir: &Path, database: String) -> Result<Self> {
        let dir = dir.join("pending");
        fs::create_dir_all(&dir)?;
        let mut backlog = Self {
            dir,
            database,
            ..Self::default()
        };
        for file in fs::read_dir(&backlog.dir)? {
            let path = file?.path();
            if path.extension().is_some_and(|ext| ext == "profile") {
                backlog.open_profile(&path)?;
                continue;
            }
            if path.extension().is_none_or(|s| s != "json") {
                continue;
            }
            ensure!(
                backlog.files.len() + backlog.profiles.len() < MAX_FILES,
                "too many pending history files"
            );
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .context("invalid pending file")?;
            let mut parts = stem.split('_');
            ensure!(
                parts.next() == Some(backlog.database.as_str()),
                "pending history belongs to a different database"
            );
            let sequence = parts.next().context("missing sequence")?.parse()?;
            let rows: usize = parts.next().context("missing edit count")?.parse()?;
            let key = parts.next().context("missing receipt")?.to_owned();
            ensure!(
                (1..=WRITE_LIMIT).contains(&rows)
                    && crate::filter::is_uuid(&key)
                    && parts.next().is_none(),
                "invalid pending history file"
            );
            backlog.count += rows;
            backlog.files.push_back(Chunk {
                path,
                sequence,
                count: rows,
                receipt: key,
            });
        }
        backlog
            .files
            .make_contiguous()
            .sort_unstable_by_key(|c| c.sequence);
        Ok(backlog)
    }

    fn store(&mut self, edits: &[Edit], key: String) -> Result<()> {
        ensure!(
            self.files.len() + self.profiles.len() < MAX_FILES,
            "pending history storage full"
        );
        let sequence = self.files.back().map_or(Ok(0), |f| {
            f.sequence
                .checked_add(1)
                .context("pending sequence overflow")
        })?;
        let path = self.dir.join(format!(
            "{}_{sequence}_{}_{key}.json",
            self.database,
            edits.len()
        ));
        let temp = path.with_extension("part");
        let mut out = std::io::BufWriter::with_capacity(64 * 1024, fs::File::create(&temp)?);
        let mut remaining = MAX_FILE_BYTES;
        for (index, edit) in edits.iter().enumerate() {
            let bytes = serde_json::to_vec(edit)?;
            remaining = remaining
                .checked_sub(bytes.len() as u64 + 1)
                .context("pending batch too large")?;
            out.write_all(if index == 0 { b"[" } else { b"," })?;
            out.write_all(&bytes)?;
        }
        ensure!(remaining > 0, "pending batch too large");
        out.write_all(b"]")?;
        out.flush()?;
        out.get_ref().sync_all()?;
        drop(out);
        fs::rename(temp, &path)?;
        self.files.push_back(Chunk {
            path,
            sequence,
            count: edits.len(),
            receipt: key,
        });
        self.count += edits.len();
        Ok(())
    }

    fn recover(&mut self, db: &mut Journal) -> Result<()> {
        // A stream of disconnects must not starve history replay.
        if !self.profiles.is_empty() && (!self.recovered_profile || self.files.is_empty()) {
            self.recovered_profile = true;
            return self.recover_profile(db);
        }
        self.recovered_profile = false;
        let Some(first) = self.files.front() else {
            return Ok(());
        };
        if db.received(&first.receipt)? {
            return self.remove_first();
        }

        // Several small tick files can share a transaction. Each keeps its
        // own receipt so any suffix left by a crash can be safely retried.
        const MAX_CHUNKS: usize = 8;
        let mut edits = Vec::new();
        let mut receipts = Vec::new();
        let mut room = MAX_FILE_BYTES;
        for chunk in self.files.iter().take(MAX_CHUNKS) {
            if edits.len() + chunk.count > WRITE_LIMIT {
                break;
            }
            if !edits.is_empty()
                && (fs::metadata(&chunk.path)?.len() > room
                    || receipts.iter().any(|&(_, key)| key == chunk.receipt)
                    || db.received(&chunk.receipt)?)
            {
                break;
            }
            let mut bytes = Vec::new();
            fs::File::open(&chunk.path)?
                .take(room + 1)
                .read_to_end(&mut bytes)?;
            room = room
                .checked_sub(bytes.len() as u64)
                .context("pending batch too large")?;
            let batch: Vec<Edit> = serde_json::from_slice(&bytes)?;
            ensure!(batch.len() == chunk.count, "pending history count mismatch");
            receipts.push((edits.len(), chunk.receipt.as_str()));
            edits.extend(batch);
        }
        db.append_batches(&edits, &receipts)?;
        for _ in 0..receipts.len() {
            self.remove_first()?;
        }
        Ok(())
    }

    fn remove_first(&mut self) -> Result<()> {
        let first = self.files.front().context("missing history batch")?;
        fs::remove_file(&first.path)?;
        self.count -= first.count;
        self.files.pop_front();
        Ok(())
    }
}
