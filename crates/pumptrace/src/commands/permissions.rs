use crate::{NAME, world_key};
use pumpkin_plugin_api::{
    Context, Player,
    permission::{Permission, PermissionDefault, PermissionLevel},
};

pub(crate) fn permission(action: &str) -> String {
    format!("{NAME}:command.{action}")
}

pub(super) const EXTRA_PERMISSIONS: &[&str] = &[
    "sensitive",
    "openinv.self",
    "openinv.others",
    "openender.self",
    "openender.others",
    "openinv.offline",
    "openinv.crossworld",
    "openinv.protected",
    "openinv.override",
    "openinv.edit",
    "openender.edit",
    "openinv.armor",
];

pub(super) fn required_permission(action: &str) -> Option<&str> {
    match action {
        "near" | "page" => Some("lookup"),
        // Confirmation rechecks the original operation. Only the owner can cancel it.
        "apply" | "cancel" => None,
        _ => Some(action),
    }
}

pub(super) fn register_permission(ctx: &Context, action: &str) -> pumpkin_plugin_api::Result<()> {
    let default = match action {
        "help" => PermissionDefault::Allow,
        "openinv.protected" => PermissionDefault::Deny,
        "recover" | "openinv.override" => PermissionDefault::Op(PermissionLevel::Four),
        "rollback" | "restore" | "undo" | "purge" | "consumer" | "reload" | "sensitive"
        | "openinv.edit" | "openender.edit" | "clearinv" | "clearender" | "openinv.armor"
        | "openinv.offline" | "openinv.crossworld" | "anycontainer" => {
            PermissionDefault::Op(PermissionLevel::Three)
        }
        _ => PermissionDefault::Op(PermissionLevel::Two),
    };
    let node = permission(action);
    if let Err(error) = ctx.register_permission(&Permission {
        node: node.clone(),
        description: format!("PumpTrace {action}"),
        default,
        children: vec![],
    }) && error != format!("Permission {node} is already registered")
    {
        return Err(error);
    }
    Ok(())
}

pub(crate) fn edit_node(ender: bool) -> &'static str {
    if ender {
        "openender.edit"
    } else {
        "openinv.edit"
    }
}

fn view_node(ender: bool) -> &'static str {
    if ender { "openender" } else { "openinv" }
}

pub(crate) fn protected(p: &Player) -> bool {
    p.has_permission_set(&permission("openinv.protected")) == Some(true)
}

pub(crate) struct Access {
    own: bool,
    others: bool,
    cross: bool,
    bypass: bool,
    world: String,
}

impl Access {
    pub(crate) async fn load(ender: bool, viewer: &Player) -> Option<Self> {
        let action = view_node(ender);
        if !viewer.has_permission(permission(action)).await {
            return None;
        }
        Some(Access {
            own: viewer
                .has_permission(permission(&format!("{action}.self")))
                .await,
            others: viewer
                .has_permission(permission(&format!("{action}.others")))
                .await,
            cross: viewer
                .has_permission(permission("openinv.crossworld"))
                .await,
            bypass: viewer.has_permission(permission("openinv.override")).await,
            world: world_key(&viewer.get_world()),
        })
    }

    pub(crate) fn allows(&self, own: bool, world: &str, protected: bool) -> bool {
        if own {
            self.own
        } else {
            self.others && (self.cross || self.world == world) && (self.bypass || !protected)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Access;

    #[test]
    fn protection_override_never_grants_cross_world_or_self_access() {
        let mut access = Access {
            own: false,
            others: true,
            cross: false,
            bypass: false,
            world: "survival".into(),
        };
        assert!(access.allows(false, "survival", false));
        assert!(!access.allows(false, "survival", true));
        access.bypass = true;
        assert!(access.allows(false, "survival", true));
        assert!(!access.allows(false, "nether", true));
        assert!(!access.allows(true, "survival", true));
        access.cross = true;
        access.others = false;
        assert!(!access.allows(false, "nether", false));
    }
}
