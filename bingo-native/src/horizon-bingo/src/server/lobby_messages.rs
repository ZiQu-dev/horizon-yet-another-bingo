//! The lobby's quiet: advancement and death messages are hidden outside a round (the original's `GameRuleController`).
//!
//! The original hides them with a read override, so the world's own values never change; here the rules are set and
//! the values they had are kept, so a round puts back exactly what the server had. The values are kept in
//! `lobby-messages.json` while they are hidden, so a restart in the lobby still knows them.

use super::host::ServerHost;

/// `show_advancement_messages` (26.3's id; the chat line of an advancement, not its toast).
pub const SHOW_ADVANCEMENT_MESSAGES: &str = "show_advancement_messages";
/// `show_death_messages`.
pub const SHOW_DEATH_MESSAGES: &str = "show_death_messages";
/// Where the values are kept while hidden. Empty when they are not.
const SAVED_FILE: &str = "lobby-messages.json";

/// The vanilla default of both rules, used when the server cannot read a rule (then nothing else is known).
const VANILLA_DEFAULT: bool = true;

/// Keeps the two rules hidden outside a round. `saved` is `Some` while they are hidden: the values to restore.
#[derive(Debug, Default)]
pub struct LobbyMessages {
    saved: Option<[bool; 2]>,
    loaded: bool,
}

impl LobbyMessages {
    /// Called every tick. Outside a round (`in_round` false) the rules are hidden, and inside one they get back the values
    /// they had before. Only the change is written: nothing happens while the state stays the same.
    pub fn sync(&mut self, host: &mut dyn ServerHost, in_round: bool) {
        if !self.loaded {
            self.loaded = true;
            self.saved = host.read_file(SAVED_FILE).and_then(|text| parse(&text));
        }
        match (in_round, self.saved) {
            (false, None) => {
                let before = [
                    host.game_rule_bool(SHOW_ADVANCEMENT_MESSAGES).unwrap_or(VANILLA_DEFAULT),
                    host.game_rule_bool(SHOW_DEATH_MESSAGES).unwrap_or(VANILLA_DEFAULT),
                ];
                self.saved = Some(before);
                host.write_file(SAVED_FILE, &render(before));
                host.set_game_rule(SHOW_ADVANCEMENT_MESSAGES, false);
                host.set_game_rule(SHOW_DEATH_MESSAGES, false);
            }
            (true, Some([advancements, deaths])) => {
                self.saved = None;
                host.write_file(SAVED_FILE, "");
                host.set_game_rule(SHOW_ADVANCEMENT_MESSAGES, advancements);
                host.set_game_rule(SHOW_DEATH_MESSAGES, deaths);
            }
            _ => {}
        }
    }
}

fn render([advancements, deaths]: [bool; 2]) -> String {
    format!("{{\"showAdvancementMessages\":{advancements},\"showDeathMessages\":{deaths}}}")
}

fn parse(text: &str) -> Option<[bool; 2]> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    Some([value.get("showAdvancementMessages")?.as_bool()?, value.get("showDeathMessages")?.as_bool()?])
}
