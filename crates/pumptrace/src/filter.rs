mod action;
mod parse;
mod values;

pub use action::Action;
pub(crate) use values::{is_uuid, material, seconds};

const INVALID: &str = "filter.invalid";

#[derive(Clone, Debug)]
pub struct Filter {
    pub user: Option<String>,
    pub seconds: Option<i64>,
    pub radius: Option<i32>,
    pub action: Option<Action>,
    pub block: Option<String>,
    pub item: Option<String>,
    pub min_age: Option<i64>,
    pub exclude_users: Vec<String>,
    pub exclude_resources: Vec<String>,
    pub prefixes: Vec<String>,
    pub positive: Option<bool>,
    pub blocks_only: bool,
    pub player_items: bool,
    pub sensitive: bool,
    pub inspect: bool,
    pub page: i64,
    pub world: Option<String>,
    pub at: Option<[i32; 3]>,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            user: None,
            seconds: None,
            radius: None,
            action: None,
            block: None,
            item: None,
            min_age: None,
            exclude_users: Vec::new(),
            exclude_resources: Vec::new(),
            prefixes: Vec::new(),
            positive: None,
            blocks_only: false,
            player_items: false,
            sensitive: false,
            inspect: false,
            page: 1,
            world: None,
            at: None,
        }
    }
}

impl Filter {
    fn validate(mut self, rollback: bool) -> Result<Self, &'static str> {
        if rollback && self.action.is_some_and(Action::read_only) {
            return Err("audit.readonly");
        }
        if rollback
            && self.action.is_some_and(Action::items)
            && self.user.as_ref().is_some_and(|u| u.contains(','))
        {
            return Err(INVALID);
        }
        if !self.prefixes.is_empty()
            && ((rollback && self.action != Some(Action::Sign))
                || self.blocks_only
                || self.action.is_some_and(|a| !a.audit()))
        {
            return Err(INVALID);
        }
        if self.item.is_some()
            && (self.blocks_only
                || (rollback && self.action.is_none())
                || matches!(
                    self.action,
                    Some(
                        Action::Place
                            | Action::Explosion
                            | Action::Natural
                            | Action::Break
                            | Action::Sign
                            | Action::Piston
                            | Action::Interact
                            | Action::Kill
                            | Action::Spawn
                    )
                ))
        {
            if self.block.is_some() {
                return Err(INVALID);
            }
            self.block = self.item.take();
        }
        let environment = matches!(
            self.action,
            Some(Action::Explosion | Action::Natural | Action::Merge | Action::Hopper)
        );
        if self.item.is_some() && self.action.is_some_and(|a| !a.items()) {
            return Err(INVALID);
        }
        if rollback
            && ((!environment && self.user.is_none())
                || self.seconds.is_none()
                || self.radius.is_none())
        {
            return Err("filter.scope");
        }
        Ok(self)
    }
}
