use super::{
    Session,
    target::{Source, Target},
};
use crate::{
    items::Slots,
    now,
    storage::{Delta, Store},
    transfer::owner,
};

#[derive(PartialEq)]
enum Snapshot {
    Online(u32),
    Offline(i64),
}

impl Target {
    fn snapshot(&self) -> Snapshot {
        match &self.source {
            Source::Online { entity, .. } => Snapshot::Online(*entity),
            Source::Offline(profile) => Snapshot::Offline(profile.revision),
        }
    }
}

pub(crate) struct Confirmation {
    id: String,
    ender: bool,
    snapshot: Snapshot,
    expires: i64,
    token: String,
    slots: Slots,
}

impl Confirmation {
    pub(crate) fn targets(&self, store: &Store) -> bool {
        owner(store) == Some(&self.id) && self.ender == matches!(store, Store::Ender(_))
    }

    // A delayed sample of the change that created the preview is harmless.
    // Any later divergence invalidates it, even if the slots subsequently match again.
    pub(crate) fn changed(&self, delta: &Delta) -> bool {
        self.targets(&delta.store) && self.slots.get(delta.slot) != Some(&delta.after)
    }
}

impl Session<'_> {
    pub(super) fn confirm_clear(&self, target: &Target, args: &[&str]) -> bool {
        let current = now();
        let mut rt = self.trace.lock();
        rt.clearing.retain(|_, c| c.expires > current);
        let previous = rt.clearing.remove(&self.owner);
        drop(rt);
        if let [token] = args {
            let confirmed = previous.is_some_and(|c| {
                c.id == target.id
                    && c.ender == target.ender
                    && c.snapshot == target.snapshot()
                    && c.token == *token
                    && &c.slots == target.slots()
            });
            if !confirmed {
                self.fail("expired");
            }
            return confirmed;
        }
        if !args.is_empty() {
            self.fail("inventory.usage");
            return false;
        }
        if target.slots().iter().all(Option::is_none) {
            self.fail("empty");
            return false;
        }
        let (token, seconds) = self.token();
        let clear = Confirmation {
            id: target.id.clone(),
            ender: target.ender,
            snapshot: target.snapshot(),
            expires: current + seconds,
            token: token.clone(),
            slots: target.slots().clone(),
        };
        self.trace.lock().clearing.insert(self.owner.clone(), clear);
        self.send(
            "inventory.clear",
            &[
                ("action", self.action.into()),
                ("name", target.name.clone()),
                ("id", target.id.clone()),
                ("seconds", seconds.to_string()),
                ("token", token),
                (
                    "count",
                    target
                        .slots()
                        .iter()
                        .flatten()
                        .map(|s| usize::from(s.count))
                        .sum::<usize>()
                        .to_string(),
                ),
            ],
        );
        false
    }
}

#[cfg(test)]
#[test]
fn observed_clear_invalidates_only_the_matching_personal_store() -> anyhow::Result<()> {
    let preview = Confirmation {
        id: "owner".into(),
        ender: true,
        snapshot: Snapshot::Online(12),
        expires: 100,
        token: "code".into(),
        slots: serde_json::from_str(r#"[{"name":"minecraft:diamond","count":4}]"#)?,
    };
    let mut delta = Delta {
        store: Store::Ender("owner".into()),
        slot: 0,
        before: None,
        after: preview.slots[0].clone(),
        ground_xyz: None,
    };
    assert!(!preview.changed(&delta));
    std::mem::swap(&mut delta.before, &mut delta.after);
    assert!(preview.changed(&delta));
    delta.store = Store::Ender("other".into());
    assert!(!preview.changed(&delta));
    delta.store = Store::Player("owner".into());
    assert!(!preview.changed(&delta));
    Ok(())
}
