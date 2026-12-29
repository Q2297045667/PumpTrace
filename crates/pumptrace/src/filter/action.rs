// Keep command filters and stored action names on the same mapping.
macro_rules! actions {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
        pub enum Action {
            $($variant),+
        }

        impl Action {
            pub fn parse(value: &str) -> Option<Self> {
                match value {
                    $($name => Some(Self::$variant),)+
                    _ => None,
                }
            }

            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)+
                }
            }
        }
    };
}

actions! {
    Place => "place",
    Break => "break",
    Explosion => "explosion",
    Natural => "natural",
    Inventory => "inventory",
    Drop => "drop",
    Pickup => "pickup",
    Death => "death",
    Merge => "merge",
    Hopper => "hopper",
    Chat => "chat",
    Command => "command",
    Session => "session",
    Username => "username",
    Kill => "kill",
    Spawn => "spawn",
    Interact => "interact",
    Piston => "piston",
    Manage => "manage",
    Sign => "sign",
    Container => "container",
}

impl Action {
    pub fn items(self) -> bool {
        self.ground() || matches!(self, Self::Inventory | Self::Container)
    }

    pub fn ground(self) -> bool {
        matches!(
            self,
            Self::Drop | Self::Pickup | Self::Death | Self::Merge | Self::Hopper
        )
    }

    pub fn read_only(self) -> bool {
        self.audit() && self != Self::Sign
    }

    pub fn audit(self) -> bool {
        matches!(
            self,
            Self::Chat
                | Self::Command
                | Self::Session
                | Self::Username
                | Self::Kill
                | Self::Spawn
                | Self::Piston
                | Self::Manage
                | Self::Interact
                | Self::Sign
        )
    }
}
