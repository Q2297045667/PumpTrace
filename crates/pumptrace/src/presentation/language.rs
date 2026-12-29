//! Resolve a group of messages against one settings snapshot at delivery time.
use super::{message, rich};
use crate::{Trace, service::Settings};
use pumpkin_plugin_api::{Player, TextComponent, command::CommandSender};
use std::{borrow::Cow, sync::Arc};

pub(crate) struct Language<'a> {
    pub(super) trace: &'a Trace,
    pub(super) settings: Arc<Settings>,
    client: Option<String>,
    pub(super) dictionary: Option<usize>,
}

enum Rendered<'a> {
    Plain(Cow<'a, str>),
    Styled(TextComponent),
}

impl Trace {
    pub(crate) fn language(&self, recipient: Option<&Player>) -> Language<'_> {
        let client = recipient.map(Player::get_locale);
        let settings = self.settings();
        let dictionary = super::materials::dictionary(&settings.catalog, client.as_deref());
        Language {
            trace: self,
            settings,
            client,
            dictionary,
        }
    }

    pub(crate) fn tell(&self, player: &Player, key: &str, args: &[(&str, String)]) {
        self.language(Some(player)).tell(player, key, args);
    }
}

impl Language<'_> {
    // Nested labels are literal arguments to the outer template.
    pub(crate) fn text(&self, key: &str, args: &[(&str, &str)]) -> String {
        match self.settings.catalog.message(self.client.as_deref(), key) {
            Some(template) => rich::plain(template, args),
            None => key.to_owned(),
        }
    }

    fn render<'a>(&'a self, key: &'a str, args: &[(&str, String)]) -> Rendered<'a> {
        let Some(template) = self.settings.catalog.message(self.client.as_deref(), key) else {
            return Rendered::Plain(Cow::Borrowed(key));
        };
        let args = args
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect::<Vec<_>>();
        if template.is_rich() {
            Rendered::Styled(rich::component(template, &args))
        } else {
            Rendered::Plain(template.render(&args))
        }
    }

    pub(crate) fn component(&self, key: &str, args: &[(&str, String)]) -> TextComponent {
        match self.render(key, args) {
            Rendered::Plain(text) => message(key, &text),
            Rendered::Styled(component) => component,
        }
    }

    fn deliver(
        &self,
        key: &str,
        args: &[(&str, String)],
        style: &str,
        send: impl Fn(TextComponent),
    ) {
        match self.render(key, args) {
            Rendered::Styled(component) => send(component),
            Rendered::Plain(text) => {
                // Keep multiline help readable without making a host call for
                // every newline in a large custom pack.
                const MAX_LINES: usize = 64;
                for line in text.splitn(MAX_LINES, '\n') {
                    send(message(style, line.trim_end_matches('\r')));
                }
            }
        }
    }

    pub(crate) fn send(&self, sender: &CommandSender, key: &str, args: &[(&str, String)]) {
        self.deliver(key, args, key, |line| sender.send_message(line));
    }

    pub(crate) fn error(&self, sender: &CommandSender, key: &str) {
        self.deliver(key, &[], "error", |line| sender.send_error(line));
    }

    pub(crate) fn tell(&self, player: &Player, key: &str, args: &[(&str, String)]) {
        self.deliver(key, args, key, |line| {
            player.send_system_message(line, false)
        });
    }
}
