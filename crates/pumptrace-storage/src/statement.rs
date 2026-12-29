use crate::{Kind, MAX_PACKET, MAX_PARAMETERS, Value};
use anyhow::{Result, ensure};
use std::{borrow::Cow, collections::VecDeque, fmt::Write};

pub(super) struct Statement<'a> {
    pub sql: Cow<'a, str>,
    pub params: Vec<&'a Value>,
}

impl<'a> Statement<'a> {
    pub fn plain(sql: &'a str) -> Self {
        Self {
            sql: Cow::Borrowed(sql),
            params: Vec::new(),
        }
    }

    /// Translate SQLite-style placeholders in the plugin's SQL templates.
    /// Values travel separately in the driver's bind packet.
    pub fn bind(kind: Kind, sql: &'a str, values: &'a [Value]) -> Result<Self> {
        ensure!(
            sql.len() <= 256 * 1024 && values.len() <= MAX_PARAMETERS,
            "database statement too large"
        );
        if values.is_empty() && !sql.contains('?') {
            return Ok(Self::plain(sql));
        }
        let mut out = String::with_capacity(sql.len());
        let mut params = Vec::with_capacity(values.len());
        let mut highest = 0;
        let mut quote = None;
        let mut chars = sql.char_indices().peekable();
        while let Some((index, ch)) = chars.next() {
            if let Some(delimiter) = quote {
                if ch == delimiter {
                    if chars.next_if(|(_, c)| *c == ch).is_some() {
                        out.push(ch);
                    } else {
                        quote = None;
                    }
                }
                out.push(ch);
            } else if matches!(ch, '\'' | '"' | '`') {
                quote = Some(ch);
                out.push(ch);
            } else if ch == '?' {
                let start = index + 1;
                let mut end = start;
                while chars.next_if(|(_, c)| c.is_ascii_digit()).is_some() {
                    end += 1;
                }
                let position = if start == end {
                    highest + 1
                } else {
                    sql[start..end].parse::<usize>()?
                };
                ensure!(
                    (1..=values.len()).contains(&position),
                    "invalid SQL parameter index"
                );
                highest = highest.max(position);
                match kind {
                    Kind::MySql => {
                        ensure!(params.len() < MAX_PARAMETERS, "too many MySQL parameters");
                        params.push(&values[position - 1]);
                        out.push('?');
                    }
                    Kind::Postgres => write!(out, "${position}")?,
                }
            } else {
                out.push(ch);
            }
        }
        ensure!(
            quote.is_none() && highest == values.len(),
            "invalid SQL template or parameter count"
        );
        if kind == Kind::Postgres {
            params.extend(values);
        }
        let mut bytes = out.len();
        for value in &params {
            bytes += value.estimated_bytes();
            ensure!(bytes <= MAX_PACKET, "database parameters too large");
        }
        Ok(Self {
            sql: Cow::Owned(out),
            params,
        })
    }
}

/// Statement identifiers belong to one physical connection.
#[derive(Default)]
pub(super) struct Prepared(VecDeque<(String, u32)>);

impl Prepared {
    const CAPACITY: usize = 32;

    pub fn get(&mut self, sql: &str) -> Option<u32> {
        let index = self.0.iter().position(|(key, _)| key == sql)?;
        let entry = self.0.remove(index)?;
        let id = entry.1;
        self.0.push_front(entry);
        Some(id)
    }

    // The caller closes the evicted statement with the backend's own protocol.
    pub fn evict(&mut self) -> Option<u32> {
        if self.0.len() < Self::CAPACITY {
            return None;
        }
        self.0.pop_back().map(|(_, id)| id)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn insert(&mut self, sql: &str, id: u32) {
        self.0.push_front((sql.to_owned(), id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_parameters_repeat_without_interpolating_values() -> Result<()> {
        let values = [
            Value::Text("x' \\ ? 雪".to_owned()),
            Value::Null,
            Value::Int(42),
        ];
        let sql = "SELECT '?1''?',?2,?1,?1,?";
        let mysql = Statement::bind(Kind::MySql, sql, &values)?;
        assert_eq!(mysql.sql, "SELECT '?1''?',?,?,?,?");
        assert_eq!(
            mysql.params,
            [&values[1], &values[0], &values[0], &values[2]]
        );
        let pg = Statement::bind(Kind::Postgres, sql, &values)?;
        assert_eq!(pg.sql, "SELECT '?1''?',$2,$1,$1,$3");
        assert_eq!(pg.params, [&values[0], &values[1], &values[2]]);
        Ok(())
    }

    #[test]
    fn mismatched_parameters_fail_before_sending() {
        assert!(Statement::bind(Kind::MySql, "SELECT ?0", &[Value::Null]).is_err());
        assert!(Statement::bind(Kind::Postgres, "SELECT ?2", &[Value::Null]).is_err());
        assert!(Statement::bind(Kind::MySql, "SELECT '?'", &[Value::Null]).is_err());
    }
}
