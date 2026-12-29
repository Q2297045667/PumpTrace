use crate::items::{self, Slots};

#[derive(PartialEq)]
pub(super) enum Operation {
    Move,
    Swap,
    Take,
    Give,
}

pub(super) struct Move {
    pub(super) operation: Operation,
    from: usize,
    to: usize,
    count: Option<u8>,
}

impl Move {
    pub(super) fn parse(args: &[&str]) -> Option<Self> {
        let [op, from, to, rest @ ..] = args else {
            return None;
        };
        let operation = match *op {
            "move" => Operation::Move,
            "swap" => Operation::Swap,
            "take" => Operation::Take,
            "give" => Operation::Give,
            _ => return None,
        };
        let count = match rest {
            [] => None,
            [n] if operation != Operation::Swap => Some(n.parse::<u8>().ok().filter(|n| *n != 0)?),
            _ => return None,
        };
        Some(Self {
            operation,
            from: from.parse().ok()?,
            to: to.parse().ok()?,
            count,
        })
    }

    pub(super) fn transfer(&self, target: &mut Slots, actor: &mut Slots) -> bool {
        let (source, destination) = match self.operation {
            Operation::Take => (target, Some(actor)),
            Operation::Give => (actor, Some(target)),
            _ => (target, None),
        };
        if self.from >= items::CURSOR
            || self.to >= items::CURSOR
            || (destination.is_none() && self.from == self.to)
        {
            return false;
        }
        let Some(Some(stack)) = source.get(self.from) else {
            return false;
        };
        let Some(other) = destination.as_deref().unwrap_or(source).get(self.to) else {
            return false;
        };
        if self.operation == Operation::Swap {
            if other.as_ref() == Some(stack) {
                return false;
            }
            source.swap(self.from, self.to);
            return true;
        }
        let count = self.count.unwrap_or(stack.count);
        if count == 0 || count > stack.count {
            return false;
        }
        let mut incoming = stack.clone();
        if let Some(occupied) = other {
            if !stack.same_item(occupied) {
                return false;
            }
            let Some(total) = occupied.count.checked_add(count) else {
                return false;
            };
            incoming.count = total;
        } else {
            incoming.count = count;
        }
        let leftover = stack.count - count;
        source[self.from] = (leftover != 0).then(|| {
            let mut remaining = stack.clone();
            remaining.count = leftover;
            remaining
        });
        destination.unwrap_or(source)[self.to] = Some(incoming);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn transfer_preserves_components_and_rejects_unmatched_stacks() -> Result<()> {
        let mut target: Slots = serde_json::from_str(
            r#"[{"name":"minecraft:stone","count":5,"components":{"minecraft:damage":{"Int":2}}}]"#,
        )?;
        let mut actor: Slots =
            serde_json::from_str(r#"[null,{"name":"minecraft:stone","count":1}]"#)?;
        let move_items =
            Move::parse(&["take", "0", "0", "3"]).ok_or_else(|| anyhow::anyhow!("take"))?;
        let mut expected = target[0]
            .clone()
            .ok_or_else(|| anyhow::anyhow!("test stack"))?;
        assert!(move_items.transfer(&mut target, &mut actor));
        expected.count = 3;
        assert_eq!(actor[0], Some(expected.clone()));
        expected.count = 2;
        assert_eq!(target[0], Some(expected));
        let original = actor.clone();
        let before = target.clone();
        for args in [
            ["take", "0", "1", "1"],
            ["take", "0", "0", "3"],
            ["give", "0", "41", "1"],
        ] {
            let change = Move::parse(&args).ok_or_else(|| anyhow::anyhow!("transfer"))?;
            assert!(!change.transfer(&mut target, &mut actor));
            assert_eq!(actor, original);
            assert_eq!(target, before);
        }
        Ok(())
    }

    #[test]
    fn moving_a_stack_cannot_credit_its_source_twice() -> Result<()> {
        let mut target: Slots =
            serde_json::from_str(r#"[{"name":"minecraft:stone","count":5},null]"#)?;
        let original = target.clone();
        let change =
            Move::parse(&["move", "0", "0", "1"]).ok_or_else(|| anyhow::anyhow!("move"))?;
        assert!(!change.transfer(&mut target, &mut vec![]));
        assert_eq!(target, original);
        let change = Move::parse(&["move", "0", "1"]).ok_or_else(|| anyhow::anyhow!("move"))?;
        assert!(change.transfer(&mut target, &mut vec![]));
        assert_eq!(target, vec![None, original[0].clone()]);
        Ok(())
    }
}
