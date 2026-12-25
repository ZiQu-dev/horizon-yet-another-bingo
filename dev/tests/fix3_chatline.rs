//! The chat lines of scoring carry the game clock in front and the team's colour on the team name or the finder, as
//! `GameMessageService` writes them: `formatWithTime` puts `[m:ss]` in gray (`Duration.formatHHMMSS`, `h:mm:ss` from an
//! hour on), and the name is in the team's text colour. The expected clocks and colours are written by hand from that.
use std::collections::HashMap;

use horizon_bingo::server::card_gen::Pool;
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::options::{Goal, Mode, Options};
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::texts::{elapsed_clock, Line};
use horizon_bingo::server::types::Player;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const SEED: u64 = 7;
/// 3 minutes 12 seconds of play, at 50 ms a tick.
const TICKS_3_12: u32 = 3840;

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    /// The lines a player was told, and the lines to everyone, as the host received them with their fields.
    tells: Vec<(u128, Line)>,
    broadcasts: Vec<Line>,
}

impl ServerHost for FakeHost {
    fn send(&mut self, _player: u128, _path: &str, _payload: Vec<u8>) {}

    fn tell(&mut self, _player: u128, _line: &str) {}

    fn tell_line(&mut self, player: u128, line: &Line) {
        self.tells.push((player, line.clone()));
    }

    fn broadcast(&mut self, _line: &str) {}

    fn broadcast_line(&mut self, line: &Line) {
        self.broadcasts.push(line.clone());
    }

    fn players(&self) -> Vec<Player> {
        self.online.clone()
    }

    fn item_numeric_id(&self, item: &str) -> Option<i32> {
        Some(item.len() as i32)
    }

    fn command(&mut self, _line: &str) {}

    fn read_file(&mut self, _name: &str) -> Option<String> {
        None
    }

    fn write_file(&mut self, _name: &str, _content: &str) {}

    fn stat_value(&self, _player: u128, _stat_type: &str, _stat_name: Option<&str>) -> Option<i64> {
        Some(0)
    }

    fn has_advancement(&self, _player: u128, _id: &str) -> bool {
        false
    }

    fn is_operator(&self, _player: u128) -> bool {
        false
    }
}

fn player(uuid: u128, name: &str) -> Player {
    Player { uuid, name: name.to_string() }
}

/// Every square of the card is one of these 25 plain items.
fn card_pool() -> Pool {
    let keys: Vec<String> = (0..25).map(|i| format!("minecraft:plain_{i}")).collect();
    Pool {
        tiers: [vec![], vec![], vec![], keys[..9].to_vec(), keys[9..].to_vec()],
        weights: [vec![], vec![], vec![], vec![1.0; 9], vec![1.0; 16]],
        groups: Vec::new(),
        skipped_tags: Vec::new(),
        tag_files: 0,
    }
}

fn options(rules: Options) -> SessionOptions {
    SessionOptions {
        seed: SEED,
        game: GameOptions { countdown_secs: 0, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: None,
        rules,
        ..SessionOptions::default()
    }
}

/// Alice on red and Bob on blue, the game started, and the lines sent so far cleared.
fn start(host: &mut FakeHost, rules: Options) -> Session {
    host.online = vec![player(ALICE, "Alice"), player(BOB, "Bob")];
    let mut session = Session::new(options(rules));
    session.set_pool(card_pool());
    for p in host.online.clone() {
        session.on_join(host, &p);
    }
    assert!(session.command(host, Some(ALICE), "join red").starts_with("Moved player"));
    assert!(session.command(host, Some(BOB), "join blue").starts_with("Moved player"));
    // The lockout rounds here have two teams and a lines goal, which the original refuses without `ignore_warnings`.
    assert_eq!(session.command(host, None, "start ignore_warnings"), "Starting the game...");
    for uuid in [ALICE, BOB] {
        session.on_inventory(host, uuid, &HashMap::new());
    }
    host.tells.clear();
    host.broadcasts.clear();
    session
}

fn held(items: impl IntoIterator<Item = String>) -> HashMap<String, u32> {
    items.into_iter().map(|item| (item, 1)).collect()
}

fn ticks(session: &mut Session, host: &mut FakeHost, count: u32) {
    for _ in 0..count {
        session.tick(host);
    }
}

fn lines_with_key<'a>(lines: &'a [Line], key: &str) -> Vec<&'a Line> {
    lines.iter().filter(|line| line.key == key).collect()
}

#[test]
fn the_clock_is_minutes_and_seconds_below_an_hour_and_hours_from_an_hour_on() {
    assert_eq!(elapsed_clock(0), "0:00");
    assert_eq!(elapsed_clock(192_000), "3:12");
    assert_eq!(elapsed_clock(59_999), "0:59");
    assert_eq!(elapsed_clock(3_723_000), "1:02:03");
}

#[test]
fn a_find_is_stamped_with_the_game_clock_and_its_finder_is_in_the_team_colour() {
    let mut host = FakeHost::default();
    let rules = Options { goal: Goal::Items(25), mode: Mode::Inventory, ..Options::default() };
    let mut session = start(&mut host, rules);
    ticks(&mut session, &mut host, TICKS_3_12);

    session.on_inventory(&mut host, ALICE, &held(["minecraft:plain_0".to_string()]));

    let found = lines_with_key(&host.broadcasts, "bingo.game.message.captured_item");
    assert_eq!(found.len(), 1, "one find line, got {:?}", host.broadcasts);
    let line = found[0];
    assert_eq!(line.elapsed_ms, Some(192_000), "the clock is 3:12 when the item is found");
    assert_eq!(line.arg_colors[0].as_deref(), Some("red"), "the finder is in red, the colour of the team");
    // Alice is alone on red: the original shows her player's head here, which is not drawn, so only the name.
    assert_eq!(line.render(), "Alice got [plain_0]");
}

#[test]
fn a_loss_is_stamped_with_the_game_clock_and_its_team_name_is_in_the_team_colour() {
    let mut host = FakeHost::default();
    let rules = Options { goal: Goal::Items(25), mode: Mode::Inventory, ..Options::default() };
    let mut session = start(&mut host, rules);
    ticks(&mut session, &mut host, TICKS_3_12);
    session.on_inventory(&mut host, ALICE, &held(["minecraft:plain_0".to_string()]));
    host.broadcasts.clear();

    session.on_inventory(&mut host, ALICE, &HashMap::new());

    let lost = lines_with_key(&host.broadcasts, "bingo.game.message.lost_item");
    assert_eq!(lost.len(), 1, "one loss line, got {:?}", host.broadcasts);
    assert_eq!(lost[0].elapsed_ms, Some(192_000));
    assert_eq!(lost[0].arg_colors[0].as_deref(), Some("red"));
    assert_eq!(lost[0].render(), "Red lost [plain_0]");
}

#[test]
fn a_completed_line_is_yellow_and_its_team_name_is_in_the_team_colour() {
    let mut host = FakeHost::default();
    // Every square is held, so all twelve lines of the 5x5 card are complete at once.
    let rules = Options { goal: Goal::Lines(12), mode: Mode::Inventory, ..Options::default() };
    let mut session = start(&mut host, rules);
    ticks(&mut session, &mut host, TICKS_3_12);
    let every_square = held((0..25).map(|i| format!("minecraft:plain_{i}")));

    session.on_inventory(&mut host, ALICE, &every_square);

    let told: Vec<Line> = host.tells.iter().filter(|(to, _)| *to == ALICE).map(|(_, line)| line.clone()).collect();
    let scored = lines_with_key(&told, "bingo.game.message.scored_line");
    assert_eq!(scored.len(), 1, "one line message, got {:?}", host.tells);
    assert_eq!(scored[0].render(), "Red has scored 12 lines!");
    assert_eq!(scored[0].elapsed_ms, Some(192_000));
    assert_eq!(scored[0].color.as_deref(), Some("yellow"));
    assert_eq!(scored[0].arg_colors[0].as_deref(), Some("red"));
}
