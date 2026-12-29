use anyhow::{Context, Result, bail};
use pumptrace_storage::Value;

pub(crate) trait Parameter {
    fn param(&self) -> Value;
}

impl Parameter for str {
    fn param(&self) -> Value {
        Value::Text(self.to_owned())
    }
}

impl Parameter for String {
    fn param(&self) -> Value {
        Value::Text(self.clone())
    }
}

impl<T: Parameter + ?Sized> Parameter for &T {
    fn param(&self) -> Value {
        (*self).param()
    }
}

impl Parameter for i64 {
    fn param(&self) -> Value {
        Value::Int(*self)
    }
}

impl Parameter for i32 {
    fn param(&self) -> Value {
        Value::Int((*self).into())
    }
}

impl Parameter for bool {
    fn param(&self) -> Value {
        Value::Int((*self).into())
    }
}

impl<T: Parameter> Parameter for Option<T> {
    fn param(&self) -> Value {
        self.as_ref().map_or(Value::Null, Parameter::param)
    }
}

macro_rules! values {
    ($($x:expr),+ $(,)?) => {
        [$($crate::storage::database::Parameter::param(&$x)),+]
    };
}

macro_rules! params {
    ($($x:expr),+ $(,)?) => {
        &$crate::storage::database::values![$($x),+]
    };
}
pub(crate) use {params, values};

pub(crate) fn placeholders(n: usize) -> String {
    std::iter::repeat_n("?", n).collect::<Vec<_>>().join(",")
}

pub(crate) struct Row(pub(super) Vec<Option<String>>);
pub(crate) trait Column: Sized {
    fn from_cell(s: Option<&str>) -> Result<Self>;
}

impl Column for String {
    fn from_cell(s: Option<&str>) -> Result<Self> {
        Ok(s.context("missing text")?.into())
    }
}

impl Column for i64 {
    fn from_cell(s: Option<&str>) -> Result<Self> {
        Ok(s.context("missing integer")?.parse()?)
    }
}

impl Column for i32 {
    fn from_cell(s: Option<&str>) -> Result<Self> {
        Ok(s.context("missing integer")?.parse()?)
    }
}

impl Column for bool {
    fn from_cell(s: Option<&str>) -> Result<Self> {
        match s {
            Some("0" | "f") => Ok(false),
            Some("1" | "t") => Ok(true),
            _ => bail!("invalid database boolean"),
        }
    }
}

impl<T: Column> Column for Option<T> {
    fn from_cell(s: Option<&str>) -> Result<Self> {
        s.map(|v| T::from_cell(Some(v))).transpose()
    }
}

impl Row {
    pub fn get<T: Column>(&self, i: usize) -> Result<T> {
        T::from_cell(self.optional(i)?)
    }

    pub fn text(&self, i: usize) -> Result<&str> {
        self.optional(i)?.context("unexpected NULL")
    }

    pub fn optional(&self, i: usize) -> Result<Option<&str>> {
        Ok(self.0.get(i).context("missing column")?.as_deref())
    }
}
