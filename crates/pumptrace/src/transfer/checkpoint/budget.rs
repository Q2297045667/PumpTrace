use super::{SNAPSHOT_BUDGET, Snapshot, participants};
use crate::{items, transfer::Updates};
use anyhow::{Context, Result, ensure};
use std::io;

#[derive(Default)]
struct Size(usize);

impl io::Write for Size {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Snapshot {
    pub(in crate::transfer) fn bytes(&self) -> Result<usize> {
        let mut size = Size::default();
        serde_json::to_writer(&mut size, self)?;
        Ok(size.0)
    }
}

// A request only sizes the stores being changed. A checkpoint must also
// fit the other personal store, both before and after the SQL decision.
#[derive(Clone, Copy)]
pub(in crate::transfer) struct Budget([usize; 2]);

impl Budget {
    pub(in crate::transfer) fn new() -> Self {
        Self([SNAPSHOT_BUDGET; 2])
    }

    fn charge(&mut self, snapshot: &Snapshot) -> Result<()> {
        ensure!(snapshot.valid(), "invalid transfer backup");
        let remaining = &mut self.0[usize::from(snapshot.delivering)];
        *remaining = remaining
            .checked_sub(snapshot.bytes()?)
            .context("transfer snapshot exceeds recovery budget")?;
        Ok(())
    }

    pub(in crate::transfer) async fn reserve(
        mut self,
        updates: &Updates,
        token: &str,
    ) -> Result<Self> {
        for participant in participants(updates) {
            let (id, p) = participant?;
            let initial = |ender| async move {
                match updates.get(&items::store(ender, id)) {
                    Some(u) => Ok(u.before.clone()),
                    None => items::personal(ender, p).encode().await,
                }
            };
            let mut snapshot = Snapshot {
                token: token.into(),
                delivering: false,
                inventory: initial(false).await?,
                ender: initial(true).await?,
            };
            self.charge(&snapshot)?;
            snapshot.delivering = true;
            for (ender, slots) in snapshot.stores() {
                if let Some(u) = updates.get(&items::store(ender, id)) {
                    slots.clone_from(&u.after);
                }
            }
            self.charge(&snapshot)?;
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_phases_must_fit_including_unchanged_ender_items() -> Result<()> {
        let mut snapshot = Snapshot {
            token: "transfer".into(),
            delivering: false,
            inventory: vec![None; items::CURSOR + 1],
            ender: serde_json::from_str(r#"[{"name":"minecraft:diamond","count":2}]"#)?,
        };
        let bytes = serde_json::to_vec(&snapshot)?.len();
        let mut budget = Budget([bytes; 2]);
        budget.charge(&snapshot)?;
        snapshot.delivering = true;
        snapshot.inventory[3] = snapshot.ender[0].clone();
        assert!(budget.charge(&snapshot).is_err());
        snapshot.inventory[3] = None;
        budget.charge(&snapshot)?;
        assert!(budget.charge(&snapshot).is_err());
        Ok(())
    }
}
