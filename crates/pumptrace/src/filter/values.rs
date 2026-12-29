use super::INVALID;

const MAX_TERMS: usize = 16;

pub(super) fn terms(value: &str) -> Result<impl Iterator<Item = &str>, &'static str> {
    let parts = value.split(',').map(str::trim);
    if parts.clone().count() > MAX_TERMS || parts.clone().any(str::is_empty) {
        return Err(INVALID);
    }
    Ok(parts)
}

pub(super) fn list(value: &str, parse: fn(&str) -> Option<String>) -> Result<String, &'static str> {
    let names = terms(value)?
        .map(parse)
        .collect::<Option<Vec<_>>>()
        .ok_or(INVALID)?;
    Ok(names.join(","))
}

pub(super) fn actor(value: &str) -> Option<String> {
    if is_uuid(value)
        || (value.starts_with('#')
            && (2..=32).contains(&value.len())
            && value[1..].chars().all(name_char))
    {
        Some(value.to_ascii_lowercase())
    } else {
        ((1..=16).contains(&value.len()) && value.chars().all(name_char)).then(|| value.to_owned())
    }
}

pub(crate) fn material(value: &str) -> Option<String> {
    resource(value).then(|| {
        if value.contains(':') {
            value.to_owned()
        } else {
            format!("minecraft:{value}")
        }
    })
}

pub(super) fn number(value: &str) -> Option<i64> {
    value
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| value.parse().ok())?
}

pub(crate) fn seconds(mut value: &str) -> Option<i64> {
    const MAX_SECONDS: i64 = 365 * 86400;
    const PRECISION: u32 = 9;
    const NANOS: i64 = 10_i64.pow(PRECISION);
    let mut total = 0_i64;
    for (unit, scale) in [
        ('w', 7 * 86400),
        ('d', 86400),
        ('h', 3600),
        ('m', 60),
        ('s', 1),
    ] {
        if let Some((count, rest)) = value.split_once(unit) {
            // Accumulate before truncating so decimal units do not lose a second to rounding.
            let amount = if let Some((whole, fraction)) = count.split_once('.') {
                let digits = u32::try_from(fraction.len()).ok()?;
                let fraction = number(fraction)? * 10_i64.pow(PRECISION.checked_sub(digits)?);
                let whole = if whole.is_empty() { 0 } else { number(whole)? };
                whole.checked_mul(NANOS)?.checked_add(fraction)?
            } else {
                number(count)?.checked_mul(NANOS)?
            };
            total = total.checked_add(amount.checked_mul(scale)?)?;
            value = match rest.strip_prefix(',') {
                Some("") => return None,
                Some(rest) => rest,
                None => rest,
            };
        }
    }
    (value.is_empty() && (NANOS..=MAX_SECONDS * NANOS).contains(&total)).then_some(total / NANOS)
}

pub(super) fn name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.')
}

pub(super) fn resource(value: &str) -> bool {
    let (namespace, path) = value.split_once(':').unwrap_or(("minecraft", value));
    let valid = |c: char| c.is_ascii() && !c.is_ascii_uppercase() && name_char(c);
    !namespace.is_empty()
        && namespace.chars().all(valid)
        && !path.is_empty()
        && path.chars().all(|c| valid(c) || c == '/')
}

pub(crate) fn is_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}
