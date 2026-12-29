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

#[cfg(test)]
mod tests {
    use super::Filter;

    #[test]
    fn only_environment_rollbacks_can_omit_the_actor() -> Result<(), &'static str> {
        for action in ["natural", "explosion"] {
            let f = Filter::parse(&format!("a:{action} t:15m r:20 i:stone"), true)?;
            assert_eq!(f.block.as_deref(), Some("minecraft:stone"));
            assert!(f.user.is_none());
        }
        let f = Filter::parse("a:container u:#hopper i:diamond r:5 t:1h", true)?;
        assert_eq!(f.item.as_deref(), Some("minecraft:diamond"));
        for input in [
            "a:inventory i:diamond",
            "u:Alex a:chat i:diamond",
            "a:container",
        ] {
            assert!(Filter::parse(&format!("{input} t:10m r:5"), true).is_err());
        }
        Ok(())
    }

    #[test]
    fn duration_ranges_accept_fractional_units_and_reject_empty_terms() -> Result<(), &'static str>
    {
        let range = Filter::parse("t:1.5h-1w,2d,30m", false)?;
        assert_eq!(range.min_age, Some(5400));
        assert_eq!(range.seconds, Some(779400));
        assert_eq!(super::seconds(".01m,.4s"), Some(1));
        for time in ["1h,,1m", "1h,", "1h-60m", "1.h", ".s", "1.2.3w", "1.5e2m"] {
            assert!(Filter::parse(&format!("t:{time}"), false).is_err());
        }
        Ok(())
    }

    #[test]
    fn aggregate_and_audit_filters_cannot_broaden_rollback() {
        for input in [
            "u:Alex,Sam a:inventory",
            "u:Alex,Sam a:item",
            "u:Alex a:-container f:chat",
            "u:Alex a:click",
            "u:Alex a:spawn",
            "u:Alex f:hello",
            "u:Alex a:block e:stone,",
            "u:Alex b:stone,,dirt",
        ] {
            assert!(Filter::parse(&format!("{input} t:1m r:5"), true).is_err());
        }
    }

    #[test]
    fn rollback_rejects_ambiguous_or_incomplete_scope() -> Result<(), &'static str> {
        let input = "u:Alex t:1d2h30m5s r:0 at:-1,64,-7";
        let filter = Filter::parse(input, true)?;
        assert_eq!(filter.seconds, Some(95405));
        assert_eq!(filter.at, Some([-1, 64, -7]));
        for extra in ["r:128", "p:1", "user:Steve", "a:place,break"] {
            assert!(Filter::parse(&format!("{input} {extra}"), true).is_err());
        }
        for time in ["0s", "1h2", "10m5m", "999999999999999999d"] {
            assert!(Filter::parse(&format!("u:Alex t:{time} r:0"), true).is_err());
        }
        assert!(Filter::parse("u:Alex t:1d", true).is_err());
        Ok(())
    }
}
