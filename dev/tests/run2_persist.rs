//! A server restart and a player who leaves and comes back, played through the session as the adapter drives it. A
//! restart is a new session over the same data files. The expected behaviour is the original's: its whole `BingoState`
//! is saved (`PersistentStateManager`), and `PlayerController.updateGameMode` puts a joining player in the mode of the
//! phase they come back to. 20 ticks are one second.
use std::collections::HashMap;

use horizon_bingo::buf::decode;
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::types::Player;
use horizon_bingo::update_card_tiles::CardTilesPacket;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    sent: Vec<(u128, String, Vec<u8>)>,
    commands: Vec<String>,
    files: HashMap<String, String>,
    warnings: Vec<String>,
}

impl ServerHost for FakeHost {
    fn send(&mut self, player: u128, path: &str, payload: Vec<u8>) {
        self.sent.push((player, path.to_string(), payload));
    }
    fn tell(&mut self, _player: u128, _line: &str) {}
    fn broadcast(&mut self, _line: &str) {}
    fn players(&self) -> Vec<Player> {
        self.online.clone()
    }
    fn item_numeric_id(&self, item: &str) -> Option<i32> {
        Some(item.len() as i32)
    }
    fn command(&mut self, line: &str) {
        self.commands.push(line.to_string());
    }
    fn read_file(&mut self, name: &str) -> Option<String> {
        self.files.get(name).cloned()
    }
    fn write_file(&mut self, name: &str, content: &str) {
        self.files.insert(name.to_string(), content.to_string());
    }
    fn append_line(&mut self, name: &str, line: &str) {
        let text = self.files.entry(name.to_string()).or_default();
        text.push_str(line);
        text.push('\n');
    }
    fn warn(&mut self, line: &str) {
        self.warnings.push(line.to_string());
    }
}

fn options(countdown_secs: i32) -> SessionOptions {
    SessionOptions {
        seed: 7,
        game: GameOptions { countdown_secs, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: None,
        ..SessionOptions::default()
    }
}

fn who(uuid: u128) -> Player {
    let name = match uuid {
        ALICE => "Alice",
        BOB => "Bob",
        _ => "Carol",
    };
    Player { uuid, name: name.to_string() }
}

fn run(session: &mut Session, host: &mut FakeHost, player: Option<u128>, line: &str) -> String {
    session.command(host, player, line)
}

fn join(session: &mut Session, host: &mut FakeHost, uuid: u128) {
    host.online.push(who(uuid));
    session.on_join(host, &who(uuid));
}

/// A player disconnects: the game takes them off the player list before the hook, as Horizon does.
fn leave(session: &mut Session, host: &mut FakeHost, uuid: u128) {
    host.online.retain(|p| p.uuid != uuid);
    session.on_leave(host, uuid);
}

fn ticks(session: &mut Session, host: &mut FakeHost, n: u32) {
    for _ in 0..n {
        session.tick(host);
    }
}

/// Alice on red and Bob on blue, in the lobby.
fn lobby(countdown_secs: i32) -> (Session, FakeHost) {
    let mut host = FakeHost::default();
    let mut session = Session::new(options(countdown_secs));
    ticks(&mut session, &mut host, 1);
    join(&mut session, &mut host, ALICE);
    join(&mut session, &mut host, BOB);
    run(&mut session, &mut host, Some(ALICE), "join red");
    run(&mut session, &mut host, Some(BOB), "join blue");
    (session, host)
}

/// A new server over the same data files, its first tick done. Nobody is online yet.
fn restart(host: FakeHost) -> (Session, FakeHost) {
    let mut host = FakeHost { files: host.files, ..FakeHost::default() };
    let mut session = Session::new(options(0));
    ticks(&mut session, &mut host, 1);
    (session, host)
}

/// The item names of the card as the last tiles sent to `player` show them.
fn card_of(host: &FakeHost, player: u128) -> Vec<String> {
    let payload = &host.sent.iter().rev().find(|s| s.0 == player && s.1 == "update_card_tiles").expect("tiles sent").2;
    let tiles = decode(payload, CardTilesPacket::read).expect("update_card_tiles decodes");
    tiles.tiles.iter().map(|(_, tile)| tile.id.clone().expect("every tile has an item")).collect()
}

fn held(names: &[String]) -> HashMap<String, u32> {
    names.iter().map(|name| (name.clone(), 1)).collect()
}

fn saved(host: &FakeHost) -> serde_json::Value {
    serde_json::from_str(&host.files["game-state.json"]).expect("a saved game")
}

#[test]
fn every_rule_the_menu_sets_is_there_after_a_restart() {
    let (mut session, mut host) = lobby(0);
    for line in [
        "goal items 7",
        "mode lockout",
        "mode hidden_items on",
        "mode consume_items on",
        "endwhen teams_win 2",
        "pvp off",
        "keepinventory on",
        "elytra on",
        "nightvision off",
        "spawndistance 40",
        "playto cards 3",
        "stalemate reroll_card",
        "difficulty 1 2 3 9 10",
        "teams 5",
        "autoshuffle on",
        "objectives on",
        "kit add diamond 4",
        "timelimit 45",
    ] {
        run(&mut session, &mut host, Some(ALICE), line);
    }
    let options_before = run(&mut session, &mut host, None, "options");
    let kit_before = run(&mut session, &mut host, None, "kit");
    let rules_before = session.rules().clone();
    assert_eq!(session.time_limit_minutes(), Some(45));

    let (mut session, mut host) = restart(host);

    assert_eq!(session.rules(), &rules_before);
    assert_eq!(session.time_limit_minutes(), Some(45), "the time limit is one of the saved options");
    assert_eq!(run(&mut session, &mut host, None, "options"), options_before);
    assert_eq!(run(&mut session, &mut host, None, "kit"), kit_before);
}

#[test]
fn a_time_limit_turned_off_stays_off_after_a_restart() {
    let (mut session, mut host) = lobby(0);
    run(&mut session, &mut host, Some(ALICE), "timelimit 45");
    run(&mut session, &mut host, Some(ALICE), "timelimit off");
    let (session, _) = restart(host);
    assert_eq!(session.time_limit_minutes(), None);
}

#[test]
fn a_restart_right_after_the_start_keeps_every_team_in_the_game() {
    let (mut session, mut host) = lobby(0);
    run(&mut session, &mut host, Some(ALICE), "start");
    assert!(saved(&host)["progress"].get("bingo_blue").is_some(), "{}", saved(&host)["progress"]);

    let (mut session, mut host) = restart(host);
    join(&mut session, &mut host, CAROL);
    assert!(run(&mut session, &mut host, Some(CAROL), "join blue").contains("Blue"), "blue still plays");
}

#[test]
fn the_timer_survives_a_restart_without_any_score() {
    // Periodically: a crash loses 5 s at most.
    let (mut session, mut host) = lobby(0);
    run(&mut session, &mut host, Some(ALICE), "timelimit 10");
    run(&mut session, &mut host, Some(ALICE), "start");
    ticks(&mut session, &mut host, 60 * 20);
    let elapsed = saved(&host)["elapsedTicks"].as_u64().unwrap();
    assert!((1100..=1200).contains(&elapsed), "elapsed ticks saved: {elapsed}");

    // At a stop: all of it, the original writes its state when the server saves.
    ticks(&mut session, &mut host, 37);
    session.on_server_stopping(&mut host);
    assert_eq!(saved(&host)["elapsedTicks"], 60 * 20 + 37);
    let (mut session, mut host) = restart(host);
    let status = run(&mut session, &mut host, None, "status");
    // 600 s limit, 61.9 s played, one more tick by the restarted server.
    assert!(status.starts_with("Status: Playing. Time left: 538 s."), "{status}");
}
