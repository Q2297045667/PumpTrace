//! Shared rendering for chat, console, and inspector responses.
mod download;
pub(crate) mod history;
mod language;
mod materials;
mod rich;

pub(crate) use language::Language;

pub(crate) use materials::Materials;
use pumpkin_plugin_api::TextComponent;
use serde::Serialize;

#[derive(Serialize)]
struct Span<'a> {
    text: &'a str,
    color: &'static str,
}

// A single JSON component list costs one host call per line. All user text stays inside
// literal, serialized text fields, including command history and sign contents.
fn spans<'a>(text: &'a str, base: &'static str) -> Vec<Span<'a>> {
    const MAX_SPANS: usize = 32;
    let mut result = Vec::new();
    let mut color = base;
    let mut start = 0;
    let mut offset = 0;
    let mut command = false;
    for part in text.split_inclusive(char::is_whitespace) {
        let token = part.trim();
        if !token.is_empty() {
            let next = if token.starts_with('/') {
                "aqua"
            } else if command || token.starts_with('×') || token == "→" {
                "green"
            } else if token == "PumpTrace" || token.starts_with('#') {
                "gold"
            } else if token.starts_with('(') || token == "·" {
                "gray"
            } else if token.starts_with(['[', '<'])
                || token.starts_with(|c: char| c.is_ascii_digit())
            {
                "yellow"
            } else if token.contains(':') {
                "aqua"
            } else {
                base
            };
            command = token.starts_with('/');
            if next != color {
                if offset > start {
                    result.push(Span {
                        text: &text[start..offset],
                        color,
                    });
                }
                start = offset;
                if result.len() == MAX_SPANS - 1 {
                    color = base;
                    break;
                }
                color = next;
            }
        }
        offset += part.len();
    }
    result.push(Span {
        text: &text[start..],
        color,
    });
    result
}

fn message(key: &str, text: &str) -> TextComponent {
    let base = match key {
        "error" | "denied" | "inventory.busy" | "inventory.uncertain" => "red",
        "confirm" | "skipped" | "purge.preview" | "items.external" | "queue.preview"
        | "inventory.clear" | "inventory.offline" | "inventory.waiting" | "inventory.blocked" => {
            "gold"
        }
        "applied"
        | "purge.applied"
        | "inspect.on"
        | "reload.done"
        | "reload.languages"
        | "teleport.done"
        | "inventory.done"
        | "inventory.queued"
        | "inventory.cancelled"
        | "inventory.on"
        | "inventory.view" => "green",
        "history" | "status" | "query.count" | "preview" | "items.preview" => "aqua",
        _ => "white",
    };
    serde_json::to_string(&spans(text, base))
        .ok()
        .and_then(|json| TextComponent::from_json(&json).ok())
        .unwrap_or_else(|| TextComponent::text(text))
}

pub(crate) fn line(text: &str) -> TextComponent {
    message("", text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_literal_chat_and_bounds_the_number_of_styles() -> anyhow::Result<()> {
        let input = format!(
            "/pt lookup   i:diamond · {{\"click_event\":{{}}}} {}",
            "×1 · 钻石 (minecraft:diamond) ".repeat(100)
        );
        let parts = spans(&input, "white");
        assert_eq!(parts[0].color, "aqua");
        assert_eq!(parts[1].color, "green");
        assert!(parts.len() <= 32);
        let json = serde_json::to_string(&parts)?;
        let spans: Vec<serde_json::Value> = serde_json::from_str(&json)?;
        assert!(spans.iter().all(|span| span.get("click_event").is_none()));
        assert_eq!(
            spans
                .iter()
                .filter_map(|span| span["text"].as_str())
                .collect::<String>(),
            input
        );
        Ok(())
    }
}
