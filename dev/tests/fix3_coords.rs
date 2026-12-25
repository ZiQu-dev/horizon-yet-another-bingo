//! `/coords` of the original (`CoordsCommand.kt`). The expected lines are written by hand from the original's format:
//! `[x, y, z] (dimension) message`, the dimension left out for the overworld, and `[Team] <player> text` for a team
//! chat line (`ChatMessageService.sendTeamMessage`). The list's ages are `formatStringSmall` (`1m`, `3s`).
use std::collections::HashMap;

use horizon_bingo::server::commands::{parse, requires_op, Command};
use horizon_bingo::server::coords::{self, Entry};
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::texts::Line;
use horizon_bingo::server::types::Player;
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::ready::ReadyOptions;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;

#[derive(Default)]
struct Host {
    online: Vec<Player>,
    /// What each player was told: the translation key (empty for a plain line) and the text.
    told: Vec<(u128, String, String)>,
    /// Block position and dimension identifier of each player.
    blocks: HashMap<u128, ([i32; 3], String)>,
    now: i64,
}

impl ServerHost for Host {
    fn send(&mut self, _player: u128, _path: &str, _payload: Vec<u8>) {}

    fn tell(&mut self, player: u128, line: &str) {
        self.told.push((player, String::new(), line.to_string()));
    }

    fn tell_line(&mut self, player: u128, line: &Line) {
        self.told.push((player, line.key.to_string(), line.render()));
    }

    fn broadcast(&mut self, _line: &str) {}

    fn players(&self) -> Vec<Player> {
        self.online.clone()
    }

    fn item_numeric_id(&self, item: &str) -> Option<i32> {
        Some(item.len() as i32)
    }

    fn player_block(&self, player: u128) -> Option<([i32; 3], String)> {
        self.blocks.get(&player).cloned()
    }

    fn now_ms(&self) -> i64 {
        self.now
    }
}

fn options() -> SessionOptions {
    SessionOptions {
        seed: 7,
        game: GameOptions { countdown_secs: 0, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: None,
        ..SessionOptions::default()
    }
}

/// Alice and Bob on red, Carol on blue, all online, with positions; then the game starts and runs one tick.
fn playing() -> (Host, Session) {
    let mut host = Host {
        online: vec![
            Player { uuid: ALICE, name: "Alice".to_string() },
            Player { uuid: BOB, name: "Bob".to_string() },
            Player { uuid: CAROL, name: "Carol".to_string() },
        ],
        now: 1_000_000,
        ..Host::default()
    };
    host.blocks.insert(ALICE, ([10, 64, -3], "minecraft:the_nether".to_string()));
    host.blocks.insert(BOB, ([5, 70, 9], "minecraft:overworld".to_string()));
    host.blocks.insert(CAROL, ([0, 0, 0], "minecraft:overworld".to_string()));
    let mut session = Session::new(options());
    for player in host.online.clone() {
        session.on_join(&mut host, &player);
    }
    for (uuid, team) in [(ALICE, "red"), (BOB, "red"), (CAROL, "blue")] {
        session.command(&mut host, Some(uuid), &format!("join {team}"));
    }
    session.command(&mut host, Some(ALICE), "start ignore_warnings");
    session.tick(&mut host);
    host.told.clear();
    (host, session)
}

/// The text of each line one player was told, in order.
fn texts_of(host: &Host, player: u128) -> Vec<String> {
    host.told.iter().filter(|(to, _, _)| *to == player).map(|(_, _, text)| text.clone()).collect()
}

#[test]
fn coords_parses_as_the_original_command_and_is_open_to_players() {
    assert_eq!(parse("coords"), Ok(Command::Coords(None)));
    assert_eq!(parse("COORDS list"), Ok(Command::CoordsList));
    assert_eq!(parse("coords Base at spawn"), Ok(Command::Coords(Some("Base at spawn".to_string()))));
    assert!(!requires_op(&Command::Coords(None)));
    assert!(!requires_op(&Command::CoordsList));
}

#[test]
fn the_dimension_and_the_text_are_as_the_original_writes_them() {
    assert_eq!(coords::dimension_name("minecraft:the_nether"), "nether");
    assert_eq!(coords::dimension_name("minecraft:the_end"), "end");
    assert_eq!(coords::dimension_name("minecraft:overworld"), "overworld");

    let entry = |dimension: &str, message: Option<&str>| Entry {
        player: "Alice".to_string(),
        pos: [10, 64, -3],
        dimension: dimension.to_string(),
        message: message.map(str::to_string),
        created_ms: 0,
    };
    assert_eq!(coords::format_text(&entry("overworld", Some("base"))), "[10, 64, -3] base");
    assert_eq!(coords::format_text(&entry("nether", Some("base"))), "[10, 64, -3] (nether) base");
    assert_eq!(coords::format_text(&entry("overworld", None)), "[10, 64, -3] ");

    assert_eq!(coords::ago(0, 90_000), "1m");
    assert_eq!(coords::ago(0, 3_000), "3s");
    assert_eq!(coords::ago(0, 123), "0.123s");
}

#[test]
fn coords_goes_to_the_team_as_a_team_line_and_the_list_shows_it_with_its_age() {
    let (mut host, mut session) = playing();

    // Alice on red shares her position with a message: red hears it, blue does not.
    assert_eq!(session.command(&mut host, Some(ALICE), "coords base"), "");
    let red_line = "[Red] <Alice> [10, 64, -3] (nether) base";
    assert_eq!(texts_of(&host, ALICE), [red_line]);
    assert_eq!(texts_of(&host, BOB), [red_line]);
    assert!(texts_of(&host, CAROL).is_empty());

    // Bob, on the overworld, shares without a message: the dimension is left out.
    session.command(&mut host, Some(BOB), "coords");
    host.told.clear();

    // A minute and a half later Carol (blue, nothing saved for blue) lists: none saved.
    host.now += 90_000;
    session.command(&mut host, Some(CAROL), "coords list");
    assert_eq!(texts_of(&host, CAROL), ["No coordinates have been saved yet."]);

    // Red's list: the heading, then each entry with its age (1m for Alice's entry, Bob's line is the overworld one).
    host.told.clear();
    session.command(&mut host, Some(BOB), "coords list");
    assert_eq!(
        texts_of(&host, BOB),
        [
            "Coordinates:".to_string(),
            "  \u{2022} Alice (1m ago): [10, 64, -3] (nether) base".to_string(),
            "  \u{2022} Bob (1m ago): [5, 70, 9] ".to_string(),
        ]
    );
}

#[test]
fn coords_is_refused_for_the_console_and_for_a_player_off_a_team_and_saves_nothing() {
    // The console has no position: its refusal is the reply, and nothing reaches a team.
    let (mut host, mut session) = playing();
    assert_eq!(session.command(&mut host, None, "coords"), "Only a player can share coordinates.");
    assert_eq!(session.take_reply().map(|line| line.key), Some("bingo.native.coords.only_player"));
    assert!(host.told.is_empty());

    // A player in the lobby, before the game, is not on a team in a game: refused, and the list is not shown.
    let mut lobby_host = Host { online: vec![Player { uuid: ALICE, name: "Alice".to_string() }], ..Host::default() };
    let mut lobby_session = Session::new(options());
    assert!(lobby_session.command(&mut lobby_host, Some(ALICE), "coords").starts_with("Only a player on a team"));
    assert_eq!(lobby_session.take_reply().map(|line| line.key), Some("bingo.native.coords.not_playing"));
    assert!(lobby_host.told.is_empty());
}
