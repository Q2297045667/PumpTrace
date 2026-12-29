use super::{Database, params, remote};
use anyhow::Result;

pub(super) const SCHEMA: &str = include_str!("schema.sql");
pub(super) const INDEXES: &[(&str, &str)] = &[
    ("location", "edits(world,x,y,z,id)"),
    // Global player lookups omit the world, so the identity must come first.
    ("player_history", "edits((lower(player)),world,id)"),
    ("uuid_history", "edits((lower(uuid)),world,id)"),
    ("session_names", "edits(uuid,action,id)"),
    ("batch_history", "edits(rolled_by)"),
    ("actions", "edits(world,action,id)"),
    ("time_history", "edits(time,id)"),
    ("member_history", "members(edit,done)"),
    ("pending", "members(done,edit)"),
    ("slot_history", "item_slots(owner,slot,edit)"),
    ("slot_position", "item_slots(x,y,z,personal,edit)"),
    (
        "resource_history",
        "resource_hits(resource,edit,visibility)",
    ),
    (
        "resource_actor",
        "resource_hits(resource,actor,edit,visibility)",
    ),
    ("review", "edits(unconfirmed,id)"),
    ("profile_names", "profiles((lower(name)))"),
];

impl Database {
    pub(in crate::storage) fn install(&self) -> Result<()> {
        if self.mysql() {
            remote::install_mysql(self)?;
        }
        let tx = self.transaction()?;
        if !self.mysql() {
            if matches!(self, Self::Local(_)) {
                tx.execute_batch(
                    &SCHEMA.replace("id BIGINT PRIMARY KEY", "id INTEGER PRIMARY KEY"),
                )?;
            } else {
                tx.execute_batch(SCHEMA)?;
            }
            for &(name, columns) in INDEXES {
                let columns = if matches!(self, Self::Local(_)) {
                    super::sqlite::index(name, columns)
                } else {
                    columns
                };
                tx.execute(
                    &format!("CREATE INDEX IF NOT EXISTS {name} ON {columns}"),
                    &[],
                )?;
            }
        }
        let suffix = if self.mysql() {
            remote::MYSQL_KEEP_SEQUENCE
        } else {
            "ON CONFLICT(kind) DO NOTHING"
        };
        for name in ["edits", "batches", "profiles"] {
            tx.execute(
                &format!("INSERT INTO sequences(kind,last_id) VALUES (?,0) {suffix}"),
                params![name],
            )?;
        }
        // Check required columns before accepting any events.
        tx.query(
            "SELECT e.unconfirmed,e.receipt,s.store_kind,
             s.before_count,s.after_count FROM edits e JOIN item_slots s ON e.id=s.edit WHERE 1=0",
            &[],
        )?;
        tx.query("SELECT removed FROM sequences WHERE 1=0", &[])?;
        tx.commit()
    }
}
