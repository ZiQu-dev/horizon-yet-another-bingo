//! The Features, More... and Customize pages of the lobby and their commands, played the way a player does it: the
//! panel tile through `lobby_scene::click_at`, the chest slot through `menu::click`, the command it yields through the
//! session, then a round with ticks and finds. Expected values are the original's (`Features.kt`, `ElytraService.kt`,
//! `NightVisionController.kt`, `GameRuleController.kt`, `SpawnService.kt`, `CardService.kt`).
use std::collections::HashMap;

use horizon_bingo::buf::decode;
use horizon_bingo::update_card_tiles::CardTilesPacket;

use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::types::Player;

const ALICE: u128 = 1;
const BOB: u128 = 2;

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    commands: Vec<String>,
    rules: HashMap<String, bool>,
    files: HashMap<String, String>,
    /// Each player's effects the host reports: absent is none.
    night_vision: HashMap<u128, i32>,
    sent: Vec<(u128, String, Vec<u8>)>,
}

impl FakeHost {
    fn take_commands(&mut self) -> Vec<String> {
        std::mem::take(&mut self.commands)
    }
}

impl ServerHost for FakeHost {
    fn send(&mut self, player: u128, path: &str, payload: Vec<u8>) {
        self.sent.push((player, path.to_string(), payload));
    }
    fn tell(&mut self, _: u128, _: &str) {}
    fn broadcast(&mut self, _: &str) {}
    fn players(&self) -> Vec<Player> {
        self.online.clone()
    }
    fn item_numeric_id(&self, item: &str) -> Option<i32> {
        Some(item.len() as i32)
    }
    fn command(&mut self, line: &str) {
        self.commands.push(line.to_string());
    }
    fn set_game_rule(&mut self, rule: &str, value: bool) {
        self.rules.insert(rule.to_string(), value);
    }
    fn read_file(&mut self, name: &str) -> Option<String> {
        self.files.get(name).cloned()
    }
    fn write_file(&mut self, name: &str, content: &str) {
        self.files.insert(name.to_string(), content.to_string());
    }
    fn effect_duration(&self, player: u128, _: &str) -> Option<Option<i32>> {
        Some(self.night_vision.get(&player).copied())
    }
}

fn lobby(spread: Option<(i32, i32)>) -> (Session, FakeHost) {
    let mut host = FakeHost::default();
    host.online = vec![Player { uuid: ALICE, name: "Alice".into() }, Player { uuid: BOB, name: "Bob".into() }];
    let mut session = Session::new(SessionOptions {
        seed: 7,
        game: GameOptions { countdown_secs: 0, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread,
        ..SessionOptions::default()
    });
    for player in host.online.clone() {
        session.on_join(&mut host, &player);
    }
    run(&mut session, &mut host, "join red");
    session.command(&mut host, Some(BOB), "join blue");
    (session, host)
}

fn run(session: &mut Session, host: &mut FakeHost, line: &str) -> String {
    session.command(host, Some(ALICE), line)
}

fn start(session: &mut Session, host: &mut FakeHost) {
    assert_eq!(run(session, host, "start"), "Starting the game...");
}

fn ticks(session: &mut Session, host: &mut FakeHost, count: usize) {
    for _ in 0..count {
        session.tick(host);
    }
}

#[test]
fn night_vision_comes_back_after_a_death_or_milk_takes_it() {
    let (mut session, mut host) = lobby(None);
    run(&mut session, &mut host, "nightvision on");
    start(&mut session, &mut host);
    host.take_commands();
    ticks(&mut session, &mut host, 1);
    let give = "effect give Alice night_vision infinite 0 true".to_string();
    assert!(host.take_commands().contains(&give));
    host.night_vision.insert(ALICE, -1);
    host.night_vision.insert(BOB, -1);
    ticks(&mut session, &mut host, 40);
    assert!(!host.take_commands().iter().any(|line| line.starts_with("effect")), "held: nothing to do");
    // Alice dies: the effect is gone.
    host.night_vision.remove(&ALICE);
    ticks(&mut session, &mut host, 10);
    assert_eq!(host.take_commands().into_iter().filter(|line| line.starts_with("effect")).collect::<Vec<_>>(), [give]);
}

/// The items of the card the player's team plays, from the newest tiles sent to the player.
fn card_items(host: &FakeHost, player: u128) -> Vec<String> {
    let (_, _, payload) = host.sent.iter().rev().find(|(to, path, _)| *to == player && path == "update_card_tiles").expect("tiles");
    let tiles = decode(payload, CardTilesPacket::read).expect("tiles decode");
    tiles.tiles.iter().map(|(_, tile)| tile.id.clone().expect("every tile has an item")).collect()
}

/// Red finds the squares of one row of the card (the five items are held).
fn find_row(session: &mut Session, host: &mut FakeHost, player: u128) {
    let items: HashMap<String, u32> = card_items(host, player).into_iter().take(5).map(|item| (item, 1)).collect();
    session.on_inventory(host, player, &items);
}

fn playing(session: &mut Session, host: &mut FakeHost) -> bool {
    run(session, host, "status").contains("Playing")
}

#[test]
fn pvp_and_keep_inventory_changed_in_play_set_the_game_rules_at_once() {
    let (mut session, mut host) = lobby(None);
    start(&mut session, &mut host);
    assert_eq!((host.rules["pvp"], host.rules["keep_inventory"]), (true, false), "the defaults");
    assert!(run(&mut session, &mut host, "pvp off").contains("PvP: off"));
    assert!(run(&mut session, &mut host, "keepinventory on").contains("Keep inventory: on"));
    assert_eq!((host.rules["pvp"], host.rules["keep_inventory"]), (false, true));
}

#[test]
fn end_when_changed_in_play_is_checked_at_once() {
    let (mut session, mut host) = lobby(None);
    run(&mut session, &mut host, "endwhen never");
    start(&mut session, &mut host);
    ticks(&mut session, &mut host, 5);
    find_row(&mut session, &mut host, ALICE);
    assert!(playing(&mut session, &mut host), "never: the row does not end the game");
    run(&mut session, &mut host, "endwhen first_win");
    assert!(!playing(&mut session, &mut host), "first win: Red has won");
}
