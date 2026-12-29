use super::{Session, target::Target};
use crate::{
    filter::Action,
    items::Slots,
    presentation::{Language, line},
    windows::Modes,
};
use anyhow::Result;
use pumpkin_plugin_api::Player;

impl Session<'_> {
    pub(super) async fn display_slots(
        &self,
        viewer: &Player,
        target: Target,
        list: bool,
    ) -> Result<i32> {
        let ender = target.ender;
        let action = self.action;
        let language = self.language();
        let kind = language.text(if ender { "ender" } else { "inventory" }, &[]);
        let title = language.component(
            "inventory.title",
            &[("name", target.name.clone()), ("kind", kind)],
        );
        self.trace.audit_record(
            Some(viewer),
            target.loc.clone(),
            Action::Manage,
            format!("{action} {} ({})", target.name, target.id),
        );
        if list || viewer.as_bedrock().is_some() {
            self.sender.send_message(title);
            self.list_slots(&language, target.slots());
            return Ok(1);
        }
        if !self
            .trace
            .preview_inventory(viewer, title, target.slots())
            .await?
        {
            return Ok(self.fail("inventory.busy"));
        }
        self.send("inventory.view", &[]);
        Ok(1)
    }

    fn list_slots(&self, language: &Language<'_>, slots: &Slots) {
        let labels = slots
            .iter()
            .enumerate()
            .filter_map(|(i, value)| {
                let stack = value.as_ref()?;
                let name = language.material(&stack.name);
                Some(format!("#{i} {name} ×{}", stack.count))
            })
            .collect::<Vec<_>>();
        if labels.is_empty() {
            self.send("empty", &[]);
        }
        for chunk in labels.chunks(3) {
            self.sender.send_message(line(&chunk.join(" · ")));
        }
    }

    pub(super) fn container_mode(&self, input: &str, select: fn(&mut Modes) -> &mut bool) -> i32 {
        let Some(viewer) = &self.player else {
            return self.fail("player");
        };
        if viewer.as_bedrock().is_some() {
            return self.fail("inventory.java");
        }
        let state = {
            let mut rt = self.trace.lock();
            let current = rt.modes.entry(self.owner.clone()).or_default();
            let entity = viewer.as_entity().get_id();
            if current.entity != entity {
                *current = Modes {
                    entity,
                    ..Modes::default()
                };
            }
            let flag = select(current);
            *flag = match input {
                "on" => true,
                "off" => false,
                "" => !*flag,
                "check" => *flag,
                _ => {
                    drop(rt);
                    return self.fail("inventory.mode");
                }
            };
            *flag
        };
        self.send(
            if state {
                "inventory.on"
            } else {
                "inventory.off"
            },
            &[("mode", self.action.to_owned())],
        );
        1
    }
}
