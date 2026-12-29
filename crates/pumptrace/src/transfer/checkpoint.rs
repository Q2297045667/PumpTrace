//! Publish a bounded player snapshot only while Pumpkin is writing player files.
//! A separate, read-only preflight can prove a file was actually cut short.
mod budget;
pub(super) use budget::Budget;

use super::{Endpoint, Updates, custody};
use crate::{
    Trace,
    items::{self, Slots, Stack},
    storage::{Hold, Journal, MAX_OWNERS, Store},
    warn,
};
use anyhow::{Context, Result, ensure};
use pumpkin_plugin_api::{Player, Server};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io::Read, path::Path};

const LIMIT: u64 = 16 * 1024 * 1024;
// Allow room for UUID keys and JSON separators in a wave of 64 owners.
pub(super) const SNAPSHOT_BUDGET: usize = LIMIT as usize - 4096;
const SAVE: &str = "checkpoint.json";
const EVIDENCE: &str = "truncated.json";

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    pub token: String,
    pub delivering: bool,
    pub inventory: Slots,
    pub ender: Slots,
}

impl Snapshot {
    pub(super) fn valid(&self) -> bool {
        self.inventory.len() == items::CURSOR + 1
            && self.inventory[items::CURSOR].is_none()
            && !self
                .inventory
                .iter()
                .chain(&self.ender)
                .flatten()
                .any(Stack::is_receipt)
    }

    fn stores(&mut self) -> [(bool, &mut Slots); 2] {
        [(false, &mut self.inventory), (true, &mut self.ender)]
    }

    pub(super) async fn read(p: &Player, token: &str, delivering: bool) -> Result<Self> {
        let inventory = items::player(p);
        let ender = items::ender(p);
        Ok(Self {
            token: token.to_owned(),
            delivering,
            inventory: inventory.encode().await?,
            ender: ender.encode().await?,
        })
    }

    pub(super) fn marker(&self, id: &str, hold: &Hold) -> Result<Self> {
        let key = hold
            .witness
            .as_deref()
            .context("missing truncation witness")?;
        ensure!(
            crate::filter::is_uuid(key) && self.inventory.len() == items::CURSOR + 1,
            "invalid recovery snapshot"
        );
        let mut contents = Self {
            token: self.token.clone(),
            delivering: self.delivering,
            inventory: vec![None; self.inventory.len()],
            ender: vec![None; self.ender.len()],
        };
        contents.inventory[0] = Some(Stack::receipt(key, id, 0, false));
        Ok(contents)
    }

    pub(super) fn empty(&self) -> bool {
        self.inventory
            .iter()
            .chain(&self.ender)
            .all(Option::is_none)
    }

    pub(super) fn verify(&self, id: &str, hold: &Hold) -> Result<()> {
        ensure!(
            self.token == hold.token && self.delivering == hold.delivering && self.valid(),
            "invalid transfer backup"
        );
        for d in &hold.deltas {
            ensure!(custody::owner(&d.store) == Some(id), "wrong transfer owner");
            let slots = if matches!(d.store, Store::Player(_)) {
                &self.inventory
            } else {
                &self.ender
            };
            ensure!(
                slots.get(d.slot) == Some(hold.desired(d)),
                "backup disagrees with transfer"
            );
        }
        Ok(())
    }
}

fn participants(updates: &Updates) -> impl Iterator<Item = Result<(&str, &Player)>> {
    updates.iter().filter_map(|(store, update)| {
        if let Store::Ender(id) = store
            && updates.contains_key(&items::store(false, id))
        {
            return None;
        }
        let (Endpoint::Player(p) | Endpoint::Ender(p)) = &update.live else {
            return Some(Err(anyhow::anyhow!("invalid transfer owner")));
        };
        Some(
            custody::owner(store)
                .context("expected personal store")
                .map(|id| (id, p)),
        )
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Checkpoint {
    id: String,
    players: BTreeMap<String, Snapshot>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    id: String,
    players: Vec<String>,
}

impl Checkpoint {
    pub(super) fn new() -> Self {
        Self {
            id: crate::new_uuid(),
            players: BTreeMap::new(),
        }
    }

    pub(super) fn add(&mut self, id: &str, contents: Snapshot) -> Result<()> {
        ensure!(contents.valid(), "invalid transfer backup");
        ensure!(
            self.players.len() < MAX_OWNERS && self.players.insert(id.into(), contents).is_none(),
            "duplicate or excessive owners"
        );
        Ok(())
    }

    pub(super) async fn capture(
        groups: &[Updates],
        tokens: &[String],
        deliver: bool,
    ) -> Result<Self> {
        let mut checkpoint = Self::new();
        for (updates, token) in groups.iter().zip(tokens) {
            for participant in participants(updates) {
                let (id, p) = participant?;
                let mut contents = Snapshot::read(p, token, deliver).await?;
                for (ender, slots) in contents.stores() {
                    if let Some(u) = updates.get(&items::store(ender, id)) {
                        if deliver {
                            ensure!(*slots == u.after, "inventory changed before delivery save");
                        } else {
                            ensure!(*slots == u.cleared, "receipt changed before save");
                            slots.clone_from(&u.before);
                        }
                    }
                }
                checkpoint.add(id, contents)?;
            }
        }
        Ok(checkpoint)
    }

    pub(super) async fn save(&self, trace: &Trace, server: &Server) -> Result<()> {
        let path = trace.0.dir.join(SAVE);
        let tmp = path.with_extension("tmp");
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() <= LIMIT as usize,
            "transfer snapshot exceeds 16 MiB"
        );
        fs::write(&tmp, &bytes)?;
        fs::rename(tmp, &path)?;
        if let Err(error) = server.save_all().await {
            fs::rename(path, trace.0.dir.join("unverified.json"))?;
            return Err(anyhow::Error::msg(error));
        }
        fs::remove_file(path)?;
        Ok(())
    }
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT as usize, "oversized recovery file");
    Ok(serde_json::from_slice(&bytes)?)
}

pub(crate) fn load_evidence(dir: &Path, db: &Journal) -> Result<()> {
    let path = dir.join(SAVE);
    let evidence = dir.join(EVIDENCE);
    if path.try_exists()? {
        if evidence.try_exists()? {
            let checkpoint: Checkpoint = read(&path)?;
            let proof: Evidence = read(&evidence)?;
            ensure!(
                crate::filter::is_uuid(&checkpoint.id)
                    && proof.id == checkpoint.id
                    && proof.players.len() <= MAX_OWNERS
                    && checkpoint.players.len() <= MAX_OWNERS,
                "stale player save evidence"
            );
            let mut backups = Vec::new();
            for id in &proof.players {
                let snapshot = checkpoint
                    .players
                    .get(id)
                    .context("unknown truncated player")?;
                backups.push((
                    id.as_str(),
                    snapshot.token.as_str(),
                    snapshot.delivering,
                    serde_json::to_string(snapshot)?,
                ));
            }
            // Reopening after an interrupted import must not overwrite an
            // existing backup or re-arm a consumed authorization.
            let count = db.attach_rescues(&checkpoint.id, &backups)?;
            warn(format!(
                "queued {count} truncated player inventories for verification"
            ));
            fs::remove_file(path)?;
        } else {
            warn("interrupted save without verified file damage, checking receipts only");
            fs::rename(path, dir.join("unverified.json"))?;
        }
    }
    if evidence.try_exists()? {
        fs::remove_file(evidence)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_receipt_cannot_enter_a_new_backup() {
        let mut checkpoint = Checkpoint {
            id: "wave".into(),
            players: BTreeMap::new(),
        };
        let data = Snapshot {
            token: "new".into(),
            delivering: false,
            inventory: vec![None; items::CURSOR + 1],
            ender: vec![Some(Stack::receipt("previous", "Alex", 0, true))],
        };
        assert!(checkpoint.add("Alex", data).is_err());
    }
}
