//! Build one Pumpkin component per formatted message, independent of the number of tags.
use pumpkin_plugin_api::TextComponent;
use pumptrace_i18n::{Color, Part, Template};
use serde::Serialize;
use std::borrow::Cow;

const PALETTE: [&str; 16] = [
    "black",
    "dark_blue",
    "dark_green",
    "dark_aqua",
    "dark_red",
    "dark_purple",
    "gold",
    "gray",
    "dark_gray",
    "blue",
    "green",
    "aqua",
    "red",
    "light_purple",
    "yellow",
    "white",
];

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Content<'a> {
    Text(&'a str),
    Translate(&'a str),
    Keybind(&'a str),
}

#[derive(Serialize)]
struct Segment<'a> {
    #[serde(flatten)]
    content: Content<'a>,
    color: Cow<'static, str>,
}

#[derive(Serialize)]
struct Message<'a> {
    // An unstyled parent prevents the first segment's colour leaking past &r.
    text: &'static str,
    extra: Vec<Segment<'a>>,
}

fn formatted<'a>(template: &'a Template, args: &'a [(&str, &str)]) -> Message<'a> {
    let mut color = Cow::Borrowed("white");
    let mut extra = Vec::new();
    for part in template.parts(args) {
        let content = match part {
            Part::Literal("") | Part::Argument("") => continue,
            Part::Literal(value) | Part::Argument(value) => Content::Text(value),
            Part::Translate(key) => Content::Translate(key),
            Part::Keybind(key) => Content::Keybind(key),
            Part::Color(next) => {
                color = match next {
                    None => Cow::Borrowed("white"),
                    Some(Color::Palette(i)) => Cow::Borrowed(PALETTE[usize::from(i)]),
                    Some(Color::Rgb([r, g, b])) => Cow::Owned(format!("#{r:02X}{g:02X}{b:02X}")),
                };
                continue;
            }
        };
        extra.push(Segment {
            content,
            color: color.clone(),
        });
    }
    Message { text: "", extra }
}

pub(super) fn plain(template: &Template, args: &[(&str, &str)]) -> String {
    if !template.is_rich() {
        return template.render(args).into_owned();
    }
    template
        .parts(args)
        .filter_map(|part| match part {
            Part::Literal(s) | Part::Argument(s) | Part::Translate(s) | Part::Keybind(s) => Some(s),
            Part::Color(_) => None,
        })
        .collect()
}

pub(super) fn component(template: &Template, args: &[(&str, &str)]) -> TextComponent {
    serde_json::to_string(&formatted(template, args))
        .ok()
        .and_then(|json| TextComponent::from_json(&json).ok())
        .unwrap_or_else(|| TextComponent::text(&plain(template, args)))
}
