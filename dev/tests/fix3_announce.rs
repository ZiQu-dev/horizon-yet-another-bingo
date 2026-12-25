//! Advancement and death messages in the lobby (the original's `GameRuleController`): hidden outside a round, and in a
//! round the server's own values come back. The rule ids are 26.3's `show_advancement_messages` and `show_death_messages`.
use std::collections::HashMap;

use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::lobby_messages::{LobbyMessages, SHOW_ADVANCEMENT_MESSAGES, SHOW_DEATH_MESSAGES};
use horizon_bingo::server::types::Player;

/// A server with a rule map and a data folder: the rules and the file survive across `LobbyMessages` instances.
#[derive(Default)]
struct World {
    rules: HashMap<String, bool>,
    files: HashMap<String, String>,
}

impl ServerHost for World {
    fn send(&mut self, _player: u128, _path: &str, _payload: Vec<u8>) {}

    fn tell(&mut self, _player: u128, _line: &str) {}

    fn broadcast(&mut self, _line: &str) {}

    fn players(&self) -> Vec<Player> {
        Vec::new()
    }

    fn item_numeric_id(&self, _item: &str) -> Option<i32> {
        None
    }

    fn set_game_rule(&mut self, rule: &str, value: bool) {
        self.rules.insert(rule.to_string(), value);
    }

    fn game_rule_bool(&self, rule: &str) -> Option<bool> {
        self.rules.get(rule).copied()
    }

    fn read_file(&mut self, name: &str) -> Option<String> {
        self.files.get(name).cloned()
    }

    fn write_file(&mut self, name: &str, content: &str) {
        self.files.insert(name.to_string(), content.to_string());
    }
}

fn world_with(advancements: bool, deaths: bool) -> World {
    let mut world = World::default();
    world.rules.insert(SHOW_ADVANCEMENT_MESSAGES.to_string(), advancements);
    world.rules.insert(SHOW_DEATH_MESSAGES.to_string(), deaths);
    world
}

#[test]
fn both_messages_are_hidden_in_the_lobby() {
    let mut world = world_with(true, true);
    let mut messages = LobbyMessages::default();

    messages.sync(&mut world, false);

    assert_eq!(world.rules.get(SHOW_ADVANCEMENT_MESSAGES), Some(&false));
    assert_eq!(world.rules.get(SHOW_DEATH_MESSAGES), Some(&false));
}

#[test]
fn a_round_puts_back_the_values_the_server_had_before_the_lobby() {
    // The server had death messages off on purpose: the round must not turn them on.
    let mut world = world_with(true, false);
    let mut messages = LobbyMessages::default();
    messages.sync(&mut world, false);

    messages.sync(&mut world, true);

    assert_eq!(world.rules.get(SHOW_ADVANCEMENT_MESSAGES), Some(&true));
    assert_eq!(world.rules.get(SHOW_DEATH_MESSAGES), Some(&false));
}

#[test]
fn a_restart_in_the_lobby_still_restores_the_round_values() {
    let mut world = world_with(false, true);
    LobbyMessages::default().sync(&mut world, false);
    // A new server run: the rules read as hidden now, so only the saved file knows the real values.
    assert_eq!(world.rules.get(SHOW_ADVANCEMENT_MESSAGES), Some(&false));

    LobbyMessages::default().sync(&mut world, true);

    assert_eq!(world.rules.get(SHOW_ADVANCEMENT_MESSAGES), Some(&false));
    assert_eq!(world.rules.get(SHOW_DEATH_MESSAGES), Some(&true));
}

#[test]
fn postgame_hides_them_again_and_the_next_round_restores_them() {
    let mut world = world_with(true, true);
    let mut messages = LobbyMessages::default();
    messages.sync(&mut world, false);
    messages.sync(&mut world, true);
    assert_eq!(world.rules.get(SHOW_DEATH_MESSAGES), Some(&true));

    // Back to the lobby after the round: hidden again, with the values the round restored.
    messages.sync(&mut world, false);
    assert_eq!(world.rules.get(SHOW_DEATH_MESSAGES), Some(&false));
    messages.sync(&mut world, true);
    assert_eq!(world.rules.get(SHOW_ADVANCEMENT_MESSAGES), Some(&true));
    assert_eq!(world.rules.get(SHOW_DEATH_MESSAGES), Some(&true));
}
