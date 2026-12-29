//! Locate parameters and client tags once, then borrow slices from the original template.
use std::{borrow::Cow, collections::HashMap};

const MAX_TEXT: usize = 16 * 1024;
const MAX_ARGUMENTS: usize = 32;
const MAX_TOKENS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Palette(u8),
    Rgb([u8; 3]),
}

impl Color {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        if let Some(hex) = value.strip_prefix('#') {
            if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
            return Some(Self::Rgb([r, g, b]));
        }
        if value.len() != 1 {
            return None;
        }
        Some(Self::Palette(value.chars().next()?.to_digit(16)? as u8))
    }
}

/// Argument values are always literal text.
#[derive(Debug, PartialEq, Eq)]
pub enum Part<'a> {
    Literal(&'a str),
    Argument(&'a str),
    Color(Option<Color>),
    Translate(&'a str),
    Keybind(&'a str),
}

#[derive(Clone, Copy)]
enum Kind {
    Argument,
    Color(Option<Color>),
    Translate,
    Keybind,
}

struct Token {
    start: usize,
    end: usize,
    kind: Kind,
}

pub struct Template {
    source: Box<str>,
    tokens: Box<[Token]>,
    rich: bool,
}

// Preserve unknown tags and incomplete command arguments such as <code>.
fn tag(tail: &str) -> Option<(Kind, usize)> {
    let end = tail.find(['<', '>'])?;
    if tail.as_bytes()[end] != b'>' {
        return None;
    }
    let (kind, key) = tail[..end].split_once(':')?;
    if key.is_empty() || key.contains(['{', '}']) || key.contains(char::is_whitespace) {
        return None;
    }
    let kind = match kind {
        "lang" => Kind::Translate,
        "keybind" => Kind::Keybind,
        _ => return None,
    };
    Some((kind, end + 1))
}

fn color(tail: &str) -> Option<(Kind, usize)> {
    let length = if tail.starts_with("&#") { 8 } else { 2 };
    let code = tail.get(1..length)?;
    let value = if code.eq_ignore_ascii_case("r") {
        None
    } else {
        Some(Color::parse(code)?)
    };
    Some((Kind::Color(value), length))
}

impl Template {
    pub(crate) fn compile(
        mut source: String,
        prefix: &str,
        colors: &HashMap<String, String>,
    ) -> Result<Self, String> {
        if source.len() > MAX_TEXT {
            return Err("message exceeds 16 KiB".into());
        }
        if source.contains("[P]") {
            source = source.replace("[P]", prefix);
        }
        if source.contains("&{") {
            let mut result = String::with_capacity(source.len());
            let mut rest = source.as_str();
            while let Some((before, tail)) = rest.split_once("&{") {
                let (name, after) = tail.split_once('}').ok_or("unclosed color name")?;
                let code = colors
                    .get(name)
                    .ok_or_else(|| format!("unknown color {name:?}"))?;
                result.push_str(before);
                result.push('&');
                result.push_str(code);
                rest = after;
            }
            result.push_str(rest);
            source = result;
        }
        if source.len() > MAX_TEXT {
            return Err("expanded message exceeds 16 KiB".into());
        }
        let mut tokens = Vec::new();
        let mut arguments = 0;
        let mut end = 0;
        for (start, marker) in source.match_indices(['{', '}', '&', '<']) {
            if start < end {
                continue;
            }
            let tail = &source[start..];
            let (kind, length) = match marker {
                "{" => {
                    let (name, _) = tail[1..].split_once('}').ok_or("unclosed placeholder")?;
                    if name.is_empty()
                        || !name
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
                    {
                        return Err(format!("invalid placeholder {name:?}"));
                    }
                    arguments += 1;
                    (Kind::Argument, name.len() + 2)
                }
                "}" => return Err("unexpected closing brace".into()),
                "&" => match color(tail) {
                    Some(code) => code,
                    None => continue,
                },
                _ => match tag(&tail[1..]) {
                    Some((kind, len)) => (kind, len + 1),
                    None => continue,
                },
            };
            if arguments > MAX_ARGUMENTS || tokens.len() >= MAX_TOKENS {
                return Err("too many placeholders or formatting codes".into());
            }
            end = start + length;
            tokens.push(Token { start, end, kind });
        }
        Ok(Self {
            source: source.into_boxed_str(),
            rich: tokens.len() != arguments,
            tokens: tokens.into_boxed_slice(),
        })
    }

    pub(crate) fn bytes(&self) -> usize {
        self.source.len() + std::mem::size_of_val(&*self.tokens)
    }

    // Repetition and ordering may differ across languages.
    pub(crate) fn names(&self) -> Vec<&str> {
        let mut names: Vec<_> = self
            .tokens
            .iter()
            .filter(|t| matches!(t.kind, Kind::Argument))
            .map(|t| &self.source[t.start + 1..t.end - 1])
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn is_rich(&self) -> bool {
        self.rich
    }

    /// Keep formatting markers and leave missing arguments as placeholders.
    pub fn render<'a>(&'a self, args: &[(&str, &str)]) -> Cow<'a, str> {
        if self.tokens.is_empty() || args.is_empty() {
            return Cow::Borrowed(&self.source);
        }
        let mut result = String::with_capacity(self.source.len());
        let mut start = 0;
        for token in &self.tokens {
            if matches!(token.kind, Kind::Argument) {
                let raw = &self.source[token.start..token.end];
                if let Some(value) = argument(raw, args) {
                    result.push_str(&self.source[start..token.start]);
                    result.push_str(value);
                    start = token.end;
                }
            }
        }
        result.push_str(&self.source[start..]);
        Cow::Owned(result)
    }

    /// Emit the original template structure without parsing any inserted values.
    pub fn parts<'a>(&'a self, args: &'a [(&str, &str)]) -> impl Iterator<Item = Part<'a>> {
        let mut start = 0;
        let body = self.tokens.iter().flat_map(move |token| {
            let before = &self.source[start..token.start];
            start = token.end;
            let raw = &self.source[token.start..token.end];
            let part = match token.kind {
                Kind::Argument => argument(raw, args).map_or(Part::Literal(raw), Part::Argument),
                Kind::Color(value) => Part::Color(value),
                Kind::Translate => Part::Translate(&raw["<lang:".len()..raw.len() - 1]),
                Kind::Keybind => Part::Keybind(&raw["<keybind:".len()..raw.len() - 1]),
            };
            [Part::Literal(before), part]
        });
        let tail = self.tokens.last().map_or(0, |t| t.end);
        body.chain([Part::Literal(&self.source[tail..])])
    }
}

fn argument<'a>(raw: &str, args: &[(&str, &'a str)]) -> Option<&'a str> {
    let name = &raw[1..raw.len() - 1];
    args.iter()
        .find(|(k, _)| *k == name)
        .map(|(_, value)| *value)
}
