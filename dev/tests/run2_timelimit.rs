//! The time limit end to end, as a player uses it. Expected values come from the original: `Timer.kt` and
//! `NumberInput.kt` (the panel's steps and texts), `OptionsService.setTimeLimit` (a limit set during play is the time
//! left), `GameResumeService` (Keep Playing), `BingoState.reset` (the restored options), `GameStatusController` and
//! `TimerCheck`, and `GameOverService.getMessage` (who wins on time). 20 ticks per second, so a minute is 1200 ticks.
use std::collections::HashMap;

use horizon_bingo::buf::decode;
use horizon_bingo::game_over::GameOverPacket;
use horizon_bingo::game_status::{GameStatusPacket, JavaDuration};
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::lobby_scene::{self, Click, PanelAction, PanelState};
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::texts;
use horizon_bingo::server::types::Player;
use horizon_bingo::timer::TimerPacket;
use horizon_bingo::update_card_tiles::CardTilesPacket;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const MINUTE: usize = 1200;

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    sent: Vec<(u128, String, Vec<u8>)>,
    tells: Vec<(u128, String)>,
    broadcasts: Vec<String>,
    files: HashMap<String, String>,
    /// Who sees a boss bar now.
    titles: Vec<String>,
    bars: std::collections::BTreeSet<(u128, String)>,
}

impl ServerHost for FakeHost {
    fn send(&mut self, player: u128, path: &str, payload: Vec<u8>) {
        self.sent.push((player, path.to_string(), payload));
    }
    fn tell(&mut self, player: u128, line: &str) {
        self.tells.push((player, line.to_string()));
    }
    fn broadcast(&mut self, line: &str) {
        self.broadcasts.push(line.to_string());
    }
    fn players(&self) -> Vec<Player> {
        self.online.clone()
    }
    fn item_numeric_id(&self, item: &str) -> Option<i32> {
        Some(item.len() as i32)
    }
    fn command(&mut self, _line: &str) {}
    fn boss_bar(&mut self, player: u128, id: &str, title: &str, _progress: f32, visible: bool) {
        if visible {
            self.titles.push(title.to_string());
            self.bars.insert((player, id.to_string()));
        } else {
            self.bars.remove(&(player, id.to_string()));
        }
    }
    fn read_file(&mut self, name: &str) -> Option<String> {
        self.files.get(name).cloned()
    }
    fn write_file(&mut self, name: &str, content: &str) {
        self.files.insert(name.to_string(), content.to_string());
    }
}

fn new_session() -> Session {
    Session::new(SessionOptions {
        seed: 7,
        game: GameOptions { countdown_secs: 0, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: None,
        ..SessionOptions::default()
    })
}

fn join_both(session: &mut Session, host: &mut FakeHost) {
    host.online = vec![Player { uuid: ALICE, name: "Alice".into() }, Player { uuid: BOB, name: "Bob".into() }];
    for p in host.online.clone() {
        session.on_join(host, &p);
    }
}

/// Alice on red, Bob on blue, in the lobby.
fn lobby() -> (Session, FakeHost) {
    let mut host = FakeHost::default();
    let mut session = new_session();
    join_both(&mut session, &mut host);
    assert!(run(&mut session, &mut host, "join red").starts_with("Moved player"));
    assert!(session.command(&mut host, Some(BOB), "join blue").starts_with("Moved player"));
    (session, host)
}

fn run(session: &mut Session, host: &mut FakeHost, line: &str) -> String {
    session.command(host, Some(ALICE), line)
}

fn start(setup: &[&str]) -> (Session, FakeHost) {
    let (mut session, mut host) = lobby();
    for line in setup {
        run(&mut session, &mut host, line);
    }
    assert_eq!(run(&mut session, &mut host, "start ignore_warnings"), "Starting the game...");
    (session, host)
}

fn ticks(session: &mut Session, host: &mut FakeHost, count: usize) {
    for _ in 0..count {
        session.tick(host);
    }
}

fn status(session: &mut Session, host: &mut FakeHost) -> String {
    session.command(host, None, "status")
}

fn last_payload(host: &FakeHost, player: u128, path: &str) -> Vec<u8> {
    host.sent
        .iter()
        .rev()
        .find(|(to, p, _)| *to == player && p == path)
        .unwrap_or_else(|| panic!("no {path} for {player}"))
        .2
        .clone()
}

fn game_status(host: &FakeHost) -> GameStatusPacket {
    decode(&last_payload(host, ALICE, "game_status"), GameStatusPacket::read).unwrap()
}

fn secs(seconds: i64) -> Option<JavaDuration> {
    Some(JavaDuration { seconds, nanos: 0 })
}

fn timer_left(host: &FakeHost) -> i32 {
    decode(&last_payload(host, ALICE, "timer"), TimerPacket::read).unwrap().seconds_remaining
}

fn tiles(host: &FakeHost, player: u128) -> Vec<String> {
    let packet = decode(&last_payload(host, player, "update_card_tiles"), CardTilesPacket::read).unwrap();
    packet.tiles.iter().map(|(_, tile)| tile.id.clone().expect("an item square")).collect()
}

/// The player holds the squares at `indices` of the card their team plays.
fn hold(session: &mut Session, host: &mut FakeHost, player: u128, indices: &[usize]) {
    let names = tiles(host, player);
    let held: HashMap<String, u32> = indices.iter().map(|&i| (names[i].clone(), 1)).collect();
    session.on_inventory(host, player, &held);
}

fn game_over(host: &FakeHost, player: u128) -> GameOverPacket {
    decode(&last_payload(host, player, "game_over_v2"), GameOverPacket::read_v2).unwrap()
}

fn minutes_of(session: &Session) -> Option<u32> {
    session.time_limit_minutes()
}

/// A right click on a time tile of the panel, run the way the adapter runs it: `panel_command` for the panel's state,
/// then the command. Returns the value tile's text.
fn click_time(session: &mut Session, host: &mut FakeHost, x: f64) -> String {
    let click = lobby_scene::click_at([x.floor() as i32, 17, -6], [x, 17.05, -5.0]);
    let Some(Click::Panel(action)) = click else { panic!("no time tile at {x}: {click:?}") };
    let state = PanelState { time_limit: minutes_of(session), ..PanelState::default() };
    if let Some(line) = lobby_scene::panel_command(action, &state) {
        run(session, host, &line);
    }
    texts::lobby_panel_time_value(minutes_of(session)).render()
}

const MINUS: f64 = -2.05;
const PLUS: f64 = -0.35;

#[test]
fn the_plus_and_minus_tiles_step_by_a_quarter_hour_from_off_to_six_hours_and_back() {
    let (mut session, mut host) = lobby();
    assert_eq!(texts::lobby_panel_time_value(minutes_of(&session)).render(), "Off");
    let mut shown = Vec::new();
    for _ in 0..25 {
        shown.push(click_time(&mut session, &mut host, PLUS));
    }
    let want: Vec<String> = (1..=24).map(|q| format!("{}h {:02}m", q * 15 / 60, q * 15 % 60)).collect();
    assert_eq!(&shown[..24], &want[..]);
    assert_eq!(shown[24], "6h 00m", "the most is 360 minutes");
    for step in (0..24).rev() {
        let text = click_time(&mut session, &mut host, MINUS);
        let expected = if step == 0 { "Off".to_string() } else { want[step - 1].clone() };
        assert_eq!(text, expected);
    }
    assert_eq!(click_time(&mut session, &mut host, MINUS), "Off");
}

#[test]
fn the_tiles_step_a_typed_limit_as_the_original_number_input_does() {
    // NumberInput.kt: plus is ((v / 15) + 1) * 15, minus is ((v / 15) - 1) * 15, both clamped to 0..360.
    let cases = [(50, MINUS, "0h 30m"), (50, PLUS, "1h 00m"), (20, MINUS, "Off"), (400, MINUS, "6h 00m"), (400, PLUS, "6h 00m")];
    for (typed, tile, expected) in cases {
        let (mut session, mut host) = lobby();
        run(&mut session, &mut host, &format!("timelimit {typed}"));
        assert_eq!(click_time(&mut session, &mut host, tile), expected, "{typed} at {tile}");
    }
}

#[test]
fn the_command_answers_with_the_original_changed_option_line() {
    let (mut session, mut host) = lobby();
    assert_eq!(run(&mut session, &mut host, "timelimit 90"), "Set 'Time Limit' = 1h 30m 00s");
    assert_eq!(run(&mut session, &mut host, "timelimit off"), "Set 'Time Limit' = Off");
}

#[test]
fn the_game_ends_at_zero_not_a_tick_before() {
    let (mut session, mut host) = start(&["timelimit 1"]);
    ticks(&mut session, &mut host, MINUTE - 1);
    assert!(status(&mut session, &mut host).contains("Playing"));
    assert_eq!(timer_left(&host), 0);
    ticks(&mut session, &mut host, 1);
    assert!(status(&mut session, &mut host).contains("Postgame"));
    let over = game_over(&host, ALICE);
    assert_eq!(over.duration, JavaDuration { seconds: 60, nanos: 0 });
    assert_eq!(over.winner, None, "a time out has no winner, only a leader");
    assert!(!over.is_winner);
}

#[test]
fn the_game_status_keeps_counting_while_playing_and_has_no_game_time_in_the_lobby() {
    let (mut session, mut host) = lobby();
    run(&mut session, &mut host, "timelimit 15");
    let before = game_status(&host);
    assert_eq!(before.ingame_duration, None, "the original has no in-game time before the start");
    assert_eq!(before.remaining_duration, secs(900));
    run(&mut session, &mut host, "start ignore_warnings");
    // GameStatusController: every 10 ticks while playing.
    ticks(&mut session, &mut host, 200);
    let now = game_status(&host);
    assert_eq!(now.ingame_duration, secs(10));
    assert_eq!(now.remaining_duration, secs(890));
}

#[test]
fn a_limit_set_during_play_is_the_time_left_and_the_reset_applies_it_without_the_time_played() {
    let (mut session, mut host) = start(&["timelimit 1"]);
    ticks(&mut session, &mut host, 600);
    assert_eq!(run(&mut session, &mut host, "timelimit 10"), "Set 'Time Limit' = 10m 00s");
    assert_eq!(game_status(&host).remaining_duration, secs(600), "the change is sent at once");
    ticks(&mut session, &mut host, 600 * 20 - 1);
    assert!(status(&mut session, &mut host).contains("Playing"));
    ticks(&mut session, &mut host, 1);
    assert!(status(&mut session, &mut host).contains("Postgame"));
    run(&mut session, &mut host, "reset");
    assert_eq!(minutes_of(&session), Some(10));
    assert_eq!(game_status(&host).remaining_duration, secs(600));
}

#[test]
fn a_limit_turned_off_during_play_never_ends_the_game_and_stays_off_after_the_reset() {
    let (mut session, mut host) = start(&["timelimit 1"]);
    ticks(&mut session, &mut host, 100);
    run(&mut session, &mut host, "timelimit off");
    ticks(&mut session, &mut host, 3 * MINUTE);
    assert!(status(&mut session, &mut host).contains("Playing"));
    run(&mut session, &mut host, "end");
    run(&mut session, &mut host, "reset");
    assert_eq!(minutes_of(&session), None);
}

#[test]
fn keep_playing_after_a_time_out_extends_by_fifteen_minutes_says_so_and_the_reset_restores_the_limit() {
    let (mut session, mut host) = start(&["timelimit 1"]);
    ticks(&mut session, &mut host, MINUTE);
    host.broadcasts.clear();
    run(&mut session, &mut host, "resume");
    assert_eq!(timer_left(&host), 900);
    assert!(host.broadcasts.contains(&"Set 'Time Limit' = 16m 00s".to_string()), "{:?}", host.broadcasts);
    // A second time out extends again, and the reset still goes back to the first limit.
    ticks(&mut session, &mut host, 15 * MINUTE);
    assert!(status(&mut session, &mut host).contains("Postgame"));
    run(&mut session, &mut host, "resume");
    assert_eq!(timer_left(&host), 900);
    run(&mut session, &mut host, "end");
    run(&mut session, &mut host, "reset");
    assert_eq!(minutes_of(&session), Some(1));
}

#[test]
fn keep_playing_near_the_limit_with_a_finished_team_removes_the_limit_until_the_reset() {
    // GameResumeService: `options.timeLimit = (info as? IncreaseTimeLimit)?.timeLimit`, and a finished team makes the
    // info "wait until all win", so the limit goes.
    let (mut session, mut host) = start(&["timelimit 1", "endwhen all_win"]);
    hold(&mut session, &mut host, ALICE, &[0, 1, 2, 3, 4]);
    ticks(&mut session, &mut host, MINUTE);
    assert!(status(&mut session, &mut host).contains("Postgame"));
    host.broadcasts.clear();
    run(&mut session, &mut host, "resume");
    assert_eq!(minutes_of(&session), None);
    assert!(host.broadcasts.contains(&"Set 'Time Limit' = Off".to_string()), "{:?}", host.broadcasts);
    ticks(&mut session, &mut host, 2 * MINUTE);
    assert!(status(&mut session, &mut host).contains("Playing"));
    run(&mut session, &mut host, "end");
    run(&mut session, &mut host, "reset");
    assert_eq!(minutes_of(&session), Some(1));
}

#[test]
fn reset_defaults_turns_the_time_limit_off() {
    let (mut session, mut host) = lobby();
    run(&mut session, &mut host, "timelimit 30");
    run(&mut session, &mut host, "defaults");
    assert_eq!(minutes_of(&session), None);
}

/// Runs a one-minute round in which Alice holds `red` squares and Bob `blue`, until the time is out. Returns the end
/// screen of Alice.
fn time_out(setup: &[&str], red: &[usize], blue: &[usize]) -> (GameOverPacket, FakeHost) {
    let mut lines = vec!["timelimit 1"];
    lines.extend_from_slice(setup);
    let (mut session, mut host) = start(&lines);
    hold(&mut session, &mut host, ALICE, red);
    hold(&mut session, &mut host, BOB, blue);
    ticks(&mut session, &mut host, MINUTE);
    assert!(status(&mut session, &mut host).contains("Postgame"));
    (game_over(&host, ALICE), host)
}

fn subtitle(packet: &GameOverPacket) -> String {
    format!("{:?}", packet.subtitle)
}

fn assert_end(over: &GameOverPacket, key: &str, team: Option<&str>) {
    assert!(format!("{:?}", over.title).contains("bingo.game.end.reason_timer"), "{:?}", over.title);
    assert_eq!(over.winner, None);
    let text = subtitle(over);
    assert!(text.contains(key), "{key} in {text}");
    if let Some(team) = team {
        assert!(text.contains(team), "{team} in {text}");
    }
}

#[test]
fn on_time_the_team_with_more_items_leads_and_a_tie_is_a_draw() {
    let goal = ["goal lines 2"];
    let (over, host) = time_out(&goal, &[0, 6], &[1]);
    assert_end(&over, "bingo.game.end.won_with_more_items", Some("Red"));
    assert_eq!((over.scores[0].key.as_str(), over.scores[0].index, over.scores[1].index), ("bingo_red", 0, 1));
    assert!(host.tells.iter().any(|(_, line)| line.contains("Red had the most items!")), "{:?}", host.tells);

    let (over, _) = time_out(&goal, &[0], &[1]);
    assert_end(&over, "bingo.game.end.draw", None);
    assert_eq!((over.scores[0].index, over.scores[1].index), (0, 0));
}

#[test]
fn on_time_lines_come_before_items() {
    // Red has one line (5 items), blue 6 items and no line.
    let (over, _) = time_out(&["goal lines 2"], &[0, 1, 2, 3, 4], &[5, 6, 7, 8, 11, 17]);
    assert_end(&over, "bingo.game.end.won_with_more_lines", Some("Red"));
    assert_eq!(over.scores[0].key, "bingo_red");
}

#[test]
fn on_time_an_inventory_round_counts_what_is_held_at_the_end() {
    let (mut session, mut host) = start(&["timelimit 1", "mode inventory", "goal lines 2"]);
    hold(&mut session, &mut host, ALICE, &[0, 6, 12]);
    hold(&mut session, &mut host, BOB, &[1]);
    hold(&mut session, &mut host, ALICE, &[]);
    ticks(&mut session, &mut host, MINUTE);
    assert_end(&game_over(&host, BOB), "bingo.game.end.won_with_more_items", Some("Blue"));
}

#[test]
fn on_time_a_lockout_round_counts_the_squares_each_team_owns() {
    let (over, _) = time_out(&["mode lockout", "goal lines 2", "stalemate do_nothing"], &[0, 6], &[0, 6, 12]);
    // Red took 0 and 6 first, so blue owns only 12.
    assert_end(&over, "bingo.game.end.won_with_more_items", Some("Red"));
}

#[test]
fn on_time_a_card_already_completed_beats_more_items_on_the_next_card() {
    let (mut session, mut host) = start(&["timelimit 1", "playto cards 3", "endwhen all_win"]);
    ticks(&mut session, &mut host, 4);
    hold(&mut session, &mut host, ALICE, &[0, 1, 2, 3, 4]);
    ticks(&mut session, &mut host, 4);
    hold(&mut session, &mut host, BOB, &[0, 6]);
    ticks(&mut session, &mut host, MINUTE - 8);
    let over = game_over(&host, ALICE);
    assert_end(&over, "bingo.game.end.won_with_more_cards", Some("Red"));
    assert_eq!((over.scores[0].key.as_str(), over.scores[0].score.cards), ("bingo_red", 1));
    assert_eq!(over.scores[1].score.cards, 0);
}

#[test]
fn on_time_a_team_that_finished_before_leads() {
    let (mut session, mut host) = start(&["timelimit 1", "endwhen all_win"]);
    hold(&mut session, &mut host, ALICE, &[0, 1, 2, 3, 4]);
    hold(&mut session, &mut host, BOB, &[5, 6, 7, 8, 11, 12]);
    ticks(&mut session, &mut host, MINUTE);
    let over = game_over(&host, BOB);
    assert_end(&over, "bingo.game.end.won_with_more_cards", Some("Red"));
    assert!(!over.is_winner);
}

/// The server restarts: a new session on the same data folder, with both players back.
fn restart(host: &FakeHost) -> (Session, FakeHost) {
    let mut after = FakeHost { files: host.files.clone(), ..FakeHost::default() };
    let mut session = new_session();
    join_both(&mut session, &mut after);
    (session, after)
}

#[test]
fn the_lobby_time_limit_survives_a_restart() {
    let (mut session, mut host) = lobby();
    run(&mut session, &mut host, "timelimit 45");
    let (mut session, mut after) = restart(&host);
    session.tick(&mut after);
    assert_eq!(minutes_of(&session), Some(45));
    run(&mut session, &mut after, "timelimit off");
    let (mut session, mut again) = restart(&after);
    session.tick(&mut again);
    assert_eq!(minutes_of(&session), None);
}

#[test]
fn a_restart_during_play_keeps_the_time_played_and_the_limit_to_restore() {
    let (mut session, mut host) = start(&["timelimit 5"]);
    ticks(&mut session, &mut host, MINUTE);
    run(&mut session, &mut host, "timelimit 10");
    // Two more quiet minutes, then the server stops: nothing else happened to save the game.
    ticks(&mut session, &mut host, 2 * MINUTE + 30);
    session.on_server_stopping(&mut host);
    let (mut session, mut after) = restart(&host);
    ticks(&mut session, &mut after, 10);
    // 10 minutes were left at 1:00; 120 s + 40 ticks later 478 s are left.
    assert_eq!(status(&mut session, &mut after).lines().next(), Some("Status: Playing. Time left: 478 s."));
    run(&mut session, &mut after, "end");
    run(&mut session, &mut after, "reset");
    assert_eq!(minutes_of(&session), Some(10));
}

#[test]
fn a_crash_during_play_loses_at_most_ten_seconds() {
    let (mut session, mut host) = start(&["timelimit 5"]);
    ticks(&mut session, &mut host, 2 * MINUTE + 150);
    let (mut session, mut after) = restart(&host);
    session.tick(&mut after);
    let line = status(&mut session, &mut after);
    let left: i64 = line.split("Time left: ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!((172..=182).contains(&left), "{line}");
}

#[test]
fn turning_the_limit_off_during_play_keeps_the_bar_without_a_time() {
    let (mut session, mut host) = start(&["timelimit 5"]);
    ticks(&mut session, &mut host, 10);
    assert_eq!(host.bars.len(), 2);
    run(&mut session, &mut host, "timelimit off");
    ticks(&mut session, &mut host, 10);
    // `BossBarController` updates the bar whether or not there is a limit; its title then says there is none
    // (`formatTimeRemaining`, `TimerNoTimeLimit`).
    assert_eq!(host.bars.len(), 2, "{:?}", host.bars);
    assert!(host.titles.last().is_some_and(|title| title.contains("No Time Limit")), "{:?}", host.titles.last());
}
