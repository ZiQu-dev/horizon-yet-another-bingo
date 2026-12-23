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
    operators: Vec<u128>,
    files: HashMap<String, String>,
    warnings: Vec<String>,
}

impl ServerHost for FakeHost {
    fn is_operator(&self, player: u128) -> bool {
        self.operators.contains(&player)
    }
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
    // Only an operator joins a running game (`JoinCommand`).
    host.operators.push(CAROL);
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

/// Alice's red team wins a 2-item game after 130 ticks.
fn won_game() -> (Session, FakeHost) {
    let (mut session, mut host) = lobby(0);
    run(&mut session, &mut host, Some(ALICE), "goal items 2");
    run(&mut session, &mut host, Some(ALICE), "start");
    let card = card_of(&host, ALICE);
    ticks(&mut session, &mut host, 130);
    session.on_inventory(&mut host, ALICE, &held(&card[..2]));
    assert!(session.is_postgame());
    (session, host)
}

fn payloads(host: &FakeHost, player: u128, path: &str) -> Vec<Vec<u8>> {
    host.sent.iter().filter(|s| s.0 == player && s.1 == path).map(|s| s.2.clone()).collect()
}

#[test]
fn an_ended_game_is_still_ended_after_a_restart_and_can_be_kept_playing() {
    let (mut session, mut host) = won_game();
    host.sent.clear();
    leave(&mut session, &mut host, ALICE);
    join(&mut session, &mut host, ALICE);
    let end_before = payloads(&host, ALICE, "game_over_v2");
    let sidebar_before = session.sidebar_rows(&host.online);

    let (mut session, mut host) = restart(host);
    // Nobody is online yet: the empty-server reset waits for the first player.
    ticks(&mut session, &mut host, 200);
    assert!(session.is_postgame(), "{:?}", host.warnings);
    join(&mut session, &mut host, ALICE);
    assert_eq!(payloads(&host, ALICE, "game_over_v2"), end_before, "the same end screen");
    join(&mut session, &mut host, BOB);
    leave(&mut session, &mut host, BOB);
    join(&mut session, &mut host, BOB);
    assert!(sidebar_before.is_some());

    run(&mut session, &mut host, None, "resume");
    assert!(run(&mut session, &mut host, None, "status").starts_with("Status: Playing."));
    assert_eq!(saved(&host)["elapsedTicks"], 130);
}

#[test]
fn a_restored_ended_game_takes_the_players_to_the_lobby_on_reset_and_is_then_forgotten() {
    let (_, host) = won_game();
    let (mut session, mut host) = restart(host);
    join(&mut session, &mut host, ALICE);
    run(&mut session, &mut host, None, "reset");
    assert!(session.is_pregame());
    assert_eq!(host.files["game-state.json"], "");
    let (session, _) = restart(host);
    assert!(session.is_pregame());
}

#[test]
fn what_keep_playing_overrode_is_undone_by_a_reset_even_after_a_restart() {
    let (mut session, mut host) = won_game();
    run(&mut session, &mut host, None, "resume");
    let during = session.rules().clone();

    let (mut session, mut host) = restart(host);
    assert_eq!(session.rules(), &during, "the override is part of the restored round");
    join(&mut session, &mut host, ALICE);
    run(&mut session, &mut host, None, "reset");
    assert_eq!(session.rules().end_when, horizon_bingo::server::options::EndWhen::FirstWin);
}

#[test]
fn a_time_limit_set_while_a_resumed_game_runs_does_not_save_the_override_as_an_option() {
    let (mut session, mut host) = won_game();
    run(&mut session, &mut host, None, "resume");
    run(&mut session, &mut host, None, "timelimit 90");
    let options = horizon_bingo::server::store::options_from_json(&host.files["options.json"]);
    assert_eq!(options.end_when, horizon_bingo::server::options::EndWhen::FirstWin);
}

#[test]
fn a_finished_team_keeps_its_finish_time_over_a_restart() {
    let (mut session, mut host) = lobby(0);
    run(&mut session, &mut host, Some(ALICE), "goal items 1");
    run(&mut session, &mut host, Some(ALICE), "endwhen all_win");
    run(&mut session, &mut host, Some(ALICE), "start");
    let card = card_of(&host, ALICE);
    ticks(&mut session, &mut host, 130);
    session.on_inventory(&mut host, ALICE, &held(&card[..1]));
    let online = host.online.clone();
    let before = session.sidebar_rows(&online);

    session.on_server_stopping(&mut host);
    let (mut session, mut host) = restart(host);
    host.online = online.clone();
    // The restarted server's one tick moved the clock, not the finish time.
    ticks(&mut session, &mut host, 0);
    let after = session.sidebar_rows(&online);
    let finished = |rows: &Option<Vec<horizon_bingo::server::sidebar::Row>>| format!("{rows:?}").matches("\"0:06\"").count();
    assert!(finished(&before) >= 1, "{before:?}");
    assert_eq!(finished(&after), finished(&before), "{after:?}");
}

/// The commands about `name` since the last clear.
fn commands_for(host: &FakeHost, name: &str) -> Vec<String> {
    host.commands.iter().filter(|line| line.split(' ').any(|word| word == name)).cloned().collect()
}

fn has(commands: &[String], line: &str) -> bool {
    commands.iter().any(|found| found == line)
}

#[test]
fn a_player_who_leaves_frozen_and_returns_during_play_is_free_in_survival_with_the_start_things() {
    let (mut session, mut host) = lobby(3);
    run(&mut session, &mut host, Some(ALICE), "elytra on");
    run(&mut session, &mut host, Some(ALICE), "kit add diamond 4");
    run(&mut session, &mut host, Some(ALICE), "start");
    leave(&mut session, &mut host, BOB);
    // 5 s of delay and 3 s of countdown.
    ticks(&mut session, &mut host, 200);
    assert!(run(&mut session, &mut host, None, "status").starts_with("Status: Playing."));

    host.commands.clear();
    join(&mut session, &mut host, BOB);
    let bob = commands_for(&host, "Bob");
    for line in [
        "effect clear Bob minecraft:slowness",
        "effect clear Bob minecraft:jump_boost",
        "gamemode survival Bob",
        "give Bob minecraft:diamond 4",
    ] {
        assert!(has(&bob, line), "{line} in {bob:?}");
    }
    assert!(!card_of(&host, BOB).is_empty(), "the card is sent again");

    // Only once: a later rejoin keeps their things as they are.
    leave(&mut session, &mut host, BOB);
    host.commands.clear();
    join(&mut session, &mut host, BOB);
    let bob = commands_for(&host, "Bob");
    assert!(has(&bob, "gamemode survival Bob"), "{bob:?}");
    assert!(!bob.iter().any(|line| line.starts_with("give ") || line.starts_with("effect clear Bob minecraft:slow")), "{bob:?}");
}

#[test]
fn the_players_who_missed_the_start_are_remembered_over_a_restart() {
    let (mut session, mut host) = lobby(0);
    run(&mut session, &mut host, Some(ALICE), "elytra on");
    leave(&mut session, &mut host, BOB);
    run(&mut session, &mut host, Some(ALICE), "start");
    let (mut session, mut host) = restart(host);
    join(&mut session, &mut host, ALICE);
    host.commands.clear();
    join(&mut session, &mut host, BOB);
    assert!(has(&host.commands, "clear Bob") && has(&host.commands, "recipe give Bob *"), "{:?}", host.commands);
}

#[test]
fn a_player_who_returns_during_the_countdown_is_held_again_and_released_with_the_others() {
    let (mut session, mut host) = lobby(3);
    run(&mut session, &mut host, Some(ALICE), "start");
    ticks(&mut session, &mut host, 40);
    leave(&mut session, &mut host, BOB);
    host.commands.clear();
    join(&mut session, &mut host, BOB);
    // 8 s of start, 2 s gone, and the second over that every hold has.
    assert!(has(&host.commands, "gamemode adventure Bob"), "{:?}", host.commands);
    assert!(has(&host.commands, "effect give Bob minecraft:slowness 7 255 true"), "{:?}", host.commands);

    join(&mut session, &mut host, CAROL);
    assert!(has(&host.commands, "gamemode spectator Carol"), "no team: watches. {:?}", host.commands);
    host.commands.clear();
    ticks(&mut session, &mut host, 160);
    assert!(has(&host.commands, "effect clear Bob minecraft:slowness"), "{:?}", host.commands);
    assert!(has(&host.commands, "gamemode survival Bob"), "{:?}", host.commands);
}

#[test]
fn a_spectator_who_returns_during_play_is_a_spectator_again() {
    let (mut session, mut host) = lobby(0);
    join(&mut session, &mut host, CAROL);
    run(&mut session, &mut host, Some(CAROL), "spectator");
    run(&mut session, &mut host, Some(ALICE), "start");
    leave(&mut session, &mut host, CAROL);
    host.commands.clear();
    join(&mut session, &mut host, CAROL);
    assert!(has(&host.commands, "gamemode spectator Carol"), "{:?}", host.commands);
}

#[test]
fn after_the_game_players_watch_with_the_hud_or_are_creative_and_a_rejoin_sees_card_and_end() {
    let (mut session, mut host) = lobby(0);
    run(&mut session, &mut host, Some(ALICE), "goal items 2");
    session.on_packet(&mut host, ALICE, "update_settings", &horizon_bingo::buf::encode(|w| {
        horizon_bingo::update_settings::PlayerSettings::default().write(w)
    }));
    run(&mut session, &mut host, Some(ALICE), "start");
    let card = card_of(&host, ALICE);
    host.commands.clear();
    session.on_inventory(&mut host, ALICE, &held(&card[..2]));
    assert!(has(&host.commands, "gamemode spectator Alice"), "{:?}", host.commands);
    assert!(has(&host.commands, "gamemode creative Bob"), "{:?}", host.commands);

    leave(&mut session, &mut host, ALICE);
    host.sent.clear();
    host.commands.clear();
    join(&mut session, &mut host, ALICE);
    assert!(has(&host.commands, "gamemode creative Alice"), "no word from the client yet: {:?}", host.commands);
    for path in ["game_status", "update_card_tiles", "score_update", "game_over_v2", "ready_timer_update_v2"] {
        assert!(!payloads(&host, ALICE, path).is_empty(), "{path} is sent again");
    }
    host.commands.clear();
    session.on_packet(&mut host, ALICE, "update_settings", &horizon_bingo::buf::encode(|w| {
        horizon_bingo::update_settings::PlayerSettings::default().write(w)
    }));
    assert!(has(&host.commands, "gamemode spectator Alice"), "{:?}", host.commands);

    host.commands.clear();
    run(&mut session, &mut host, None, "resume");
    assert!(has(&host.commands, "gamemode survival Alice"), "{:?}", host.commands);
    assert!(has(&host.commands, "gamemode survival Bob"), "{:?}", host.commands);
}

#[test]
fn a_player_alone_starts_although_a_player_who_left_still_has_a_team() {
    let (mut session, mut host) = lobby(0);
    leave(&mut session, &mut host, BOB);
    leave(&mut session, &mut host, ALICE);
    join(&mut session, &mut host, CAROL);
    assert_eq!(run(&mut session, &mut host, Some(CAROL), "start"), "Starting the game...");
    let status = run(&mut session, &mut host, None, "status");
    assert!(status.contains("Red: 1 players") && !status.contains("Blue"), "{status}");
}

#[test]
fn the_vote_ends_when_the_only_player_who_had_not_voted_leaves() {
    let (mut session, mut host) = won_game();
    // `ReadyService.setReady`: a vote is answered with the player ready.
    assert_eq!(run(&mut session, &mut host, Some(ALICE), "vote lobby"), "Alice is ready!");
    leave(&mut session, &mut host, BOB);
    assert!(session.is_pregame());
}

#[test]
fn a_server_stopping_after_the_game_does_not_carry_out_the_vote() {
    let (mut session, mut host) = won_game();
    run(&mut session, &mut host, Some(ALICE), "vote lobby");
    session.on_server_stopping(&mut host);
    // The stop tells of each player while all are still listed.
    session.on_leave(&mut host, BOB);
    session.on_leave(&mut host, ALICE);
    assert!(session.is_postgame());
    assert_eq!(saved(&host)["phase"], "Postgame");
}
