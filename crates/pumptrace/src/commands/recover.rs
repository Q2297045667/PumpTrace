use super::Session;
use crate::{filter, now};
use anyhow::Result;

// The stored transfer receipt survives restarts. A console confirmation must not.
pub(crate) struct Preview {
    pub(crate) player: String,
    receipt: String,
    code: String,
    expires: i64,
}

impl Preview {
    fn confirm(self, id: &str, code: &str, time: i64) -> Option<String> {
        (self.player == id && self.code == code && time < self.expires).then_some(self.receipt)
    }
}

impl Session<'_> {
    pub(super) async fn recover(&self, input: &str) -> Result<i32> {
        if !self.sender.is_console() {
            return Ok(self.fail("denied"));
        }
        let mut args = input.split_whitespace();
        let Some(id) = args.next().filter(|id| filter::is_uuid(id)) else {
            return Ok(self.fail("recover.usage"));
        };
        let previous = self.trace.lock().repair.take();
        let token = match (args.next(), args.next(), args.next()) {
            (None, None, None) => None,
            (Some("confirm"), Some(value), None) if filter::is_uuid(value) => {
                let Some(receipt) = previous.and_then(|p| p.confirm(id, value, now())) else {
                    return Ok(self.fail("recover.blocked"));
                };
                Some(receipt)
            }
            _ => return Ok(self.fail("recover.usage")),
        };
        let Some(hold) = self
            .trace
            .repair_receipt(self.server, id, token.as_deref())
            .await?
        else {
            return Ok(self.fail("recover.blocked"));
        };
        if token.is_some() {
            self.send("recover.scheduled", &[("edit", hold.edit.to_string())]);
        } else if let Some(delta) = hold.single()
            && let Some(stack) = hold.desired(delta)
        {
            let code = crate::new_uuid();
            let seconds = self.trace.settings().config.preview_seconds;
            let expires = now() + seconds;
            self.trace.lock().repair = Some(Preview {
                player: id.to_owned(),
                receipt: hold.token.clone(),
                code: code.clone(),
                expires,
            });
            self.send(
                "recover.preview",
                &[
                    ("edit", hold.edit.to_string()),
                    ("id", id.to_owned()),
                    ("slot", delta.slot.to_string()),
                    ("name", stack.name.clone()),
                    ("count", stack.count.to_string()),
                    ("token", code),
                ],
            );
            self.send("recover.timeout", &[("seconds", seconds.to_string())]);
        }
        Ok(1)
    }
}

#[cfg(test)]
#[test]
fn console_approval_is_bound_to_a_single_owner_and_deadline() {
    let preview = || Preview {
        player: "owner".into(),
        code: "confirmation".into(),
        receipt: "persistent-receipt".into(),
        expires: 60,
    };
    assert_eq!(
        preview().confirm("owner", "confirmation", 59).as_deref(),
        Some("persistent-receipt")
    );
    assert!(preview().confirm("other", "confirmation", 59).is_none());
    assert!(
        preview()
            .confirm("owner", "persistent-receipt", 59)
            .is_none()
    );
    assert!(preview().confirm("owner", "confirmation", 60).is_none());
}
