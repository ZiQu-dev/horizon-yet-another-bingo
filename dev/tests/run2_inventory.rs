//! Inventory and standard mode scoring, played from the menu tile and the commands: what each team holds, losing items,
//! several players on a team, the goals, winning and what the players are sent. Expected values follow the original's
//! `ItemObjectiveManager.tick`, `ObjectiveService`, `ScoredItemCheck` and `ScoreUpdateService`.
use std::collections::HashMap;

use horizon_bingo::server::card_gen::Pool;
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::lobby_scene::{self, Click, PanelAction, PanelState};
use horizon_bingo::server::texts::PanelMode;
use horizon_bingo::server::options::{EndWhen, Goal, Mode, Options};
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::types::Player;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;
const SEED: u64 = 7;

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    broadcasts: Vec<String>,
    tells: Vec<(u128, String)>,
    sent: Vec<(u128, String, Vec<u8>)>,
    commands: Vec<String>,
    files: HashMap<String, String>,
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
    fn command(&mut self, line: &str) {
        self.commands.push(line.to_string());
    }
    fn read_file(&mut self, name: &str) -> Option<String> {
        self.files.get(name).cloned()
    }
    fn write_file(&mut self, name: &str, content: &str) {
        self.files.insert(name.to_string(), content.to_string());
    }
}

impl FakeHost {
    /// The channel paths sent to `player` among `paths`, in order.
    fn packets(&self, player: u128, path: &str) -> Vec<Vec<u8>> {
        self.sent.iter().filter(|(p, c, _)| *p == player && c == path).map(|(_, _, d)| d.clone()).collect()
    }
    fn clear(&mut self) {
        self.broadcasts.clear();
        self.tells.clear();
        self.sent.clear();
        self.commands.clear();
    }
}

fn player(uuid: u128, name: &str) -> Player {
    Player { uuid, name: name.to_string() }
}

/// 25 plain items, so the card holds all of them.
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

fn session(rules: Options) -> Session {
    let mut session = Session::new(SessionOptions {
        seed: SEED,
        game: GameOptions { countdown_secs: 0, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: None,
        rules,
        ..SessionOptions::default()
    });
    session.set_pool(card_pool());
    session
}

/// Alice and Carol on red, Bob on blue, all reported with an empty inventory, the game started.
fn play(host: &mut FakeHost, rules: Options) -> Session {
    host.online = vec![player(ALICE, "Alice"), player(BOB, "Bob"), player(CAROL, "Carol")];
    let mut session = session(rules);
    for p in host.online.clone() {
        session.on_join(host, &p);
    }
    session.command(host, Some(ALICE), "join red");
    session.command(host, Some(CAROL), "join red");
    session.command(host, Some(BOB), "join blue");
    assert_eq!(session.command(host, None, "start ignore_warnings"), "Starting the game...");
    for uuid in [ALICE, BOB, CAROL] {
        session.on_inventory(host, uuid, &HashMap::new());
    }
    host.clear();
    session
}

/// The items of the seed's card, by square index.
fn card_items() -> Vec<String> {
    horizon_bingo::server::card_gen::generate_card(SEED, &card_pool(), Options::default().tier_counts)
        .squares
        .into_iter()
        .map(|square| square.item)
        .collect()
}

fn holding(items: &[&String]) -> HashMap<String, u32> {
    items.iter().map(|item| ((*item).clone(), 1)).collect()
}

fn found(session: &Session, team: &str) -> Vec<usize> {
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot_json()).unwrap();
    let mut found: Vec<usize> = snapshot["progress"][team]
        .as_array()
        .or_else(|| snapshot["progress"][team]["found"].as_array())
        .map(|list| list.iter().map(|v| v.as_u64().unwrap() as usize).collect())
        .unwrap_or_default();
    found.sort_unstable();
    found
}

fn score(session: &Session, team: &str) -> usize {
    found(session, team).len()
}

fn panel_state(session: &Session) -> PanelState {
    let rules = session.rules();
    PanelState {
        auto_shuffle: rules.team_auto_shuffle,
        teams: rules.team_count,
        goal: rules.goal,
        time_limit: session.time_limit_minutes(),
        difficulty: None,
        mode: rules.mode,
        hidden_items: rules.hidden_consume.hidden_items,
        consume_items: rules.hidden_consume.consume_items,
        players: 1,
        max_players: 8,
    }
}

/// A click on the middle of the wall tile that toggles `mode`, as the adapter turns it into a command line.
fn click_mode_tile(session: &Session, mode: PanelMode) -> String {
    let mut points = Vec::new();
    for x in -1200..1200 {
        for y in -400..400 {
            let (x, y) = (f64::from(x) / 40.0, f64::from(y) / 4.0);
            if let Some(tile) = lobby_scene::tile_at(x, y) {
                if lobby_scene::tile_click(tile) == Some(Click::Panel(PanelAction::Mode(mode))) {
                    points.push((x, y));
                }
            }
        }
    }
    assert!(!points.is_empty(), "no tile for {mode:?}");
    lobby_scene::panel_command(PanelAction::Mode(mode), &panel_state(session)).unwrap()
}

#[test]
fn the_inventory_tile_turns_the_mode_on_and_off() {
    let mut host = FakeHost::default();
    host.online = vec![player(ALICE, "Alice")];
    let mut session = session(Options::default());
    let line = click_mode_tile(&session, PanelMode::Inventory);
    assert_eq!(line, "mode inventory on");
    session.command(&mut host, Some(ALICE), &line);
    assert_eq!(session.rules().mode, Mode::Inventory);
    let line = click_mode_tile(&session, PanelMode::Inventory);
    assert_eq!(line, "mode inventory off");
    session.command(&mut host, Some(ALICE), &line);
    assert_eq!(session.rules().mode, Mode::Standard);
}

#[test]
fn inventory_mode_keeps_a_square_while_any_teammate_holds_the_item() {
    let mut host = FakeHost::default();
    let items = card_items();
    let mut session = play(&mut host, Options { mode: Mode::Inventory, goal: Goal::FullCard, ..Options::default() });
    session.on_inventory(&mut host, ALICE, &holding(&[&items[0]]));
    session.on_inventory(&mut host, CAROL, &holding(&[&items[1]]));
    assert_eq!(found(&session, "bingo_red"), [0, 1]);
    // Carol picks up the same item as Alice; Alice then drops hers: the square stays.
    session.on_inventory(&mut host, CAROL, &holding(&[&items[0], &items[1]]));
    session.on_inventory(&mut host, ALICE, &HashMap::new());
    assert_eq!(found(&session, "bingo_red"), [0, 1]);
    session.on_inventory(&mut host, CAROL, &holding(&[&items[1]]));
    assert_eq!(found(&session, "bingo_red"), [1]);
}

#[test]
fn inventory_mode_keeps_the_items_of_a_player_who_left() {
    let mut host = FakeHost::default();
    let items = card_items();
    let mut session = play(&mut host, Options { mode: Mode::Inventory, goal: Goal::FullCard, ..Options::default() });
    session.on_inventory(&mut host, ALICE, &holding(&[&items[0]]));
    session.on_leave(&mut host, ALICE);
    host.online.retain(|p| p.uuid != ALICE);
    session.on_inventory(&mut host, CAROL, &holding(&[&items[1]]));
    // The original reads an offline player's saved inventory (`OfflinePlayerCache`).
    assert_eq!(found(&session, "bingo_red"), [0, 1]);
}

#[test]
fn standard_mode_keeps_a_square_after_the_item_goes() {
    let mut host = FakeHost::default();
    let items = card_items();
    let mut session = play(&mut host, Options { goal: Goal::FullCard, ..Options::default() });
    session.on_inventory(&mut host, ALICE, &holding(&[&items[0]]));
    session.on_inventory(&mut host, ALICE, &HashMap::new());
    assert_eq!(found(&session, "bingo_red"), [0]);
}

#[test]
fn a_loss_sends_the_lost_sound_to_the_team_and_no_score_sound() {
    let mut host = FakeHost::default();
    let items = card_items();
    let mut session = play(&mut host, Options { mode: Mode::Inventory, goal: Goal::FullCard, ..Options::default() });
    session.on_inventory(&mut host, ALICE, &holding(&[&items[0]]));
    assert_eq!(host.packets(BOB, "score_update").len(), 1);
    host.clear();
    session.on_inventory(&mut host, ALICE, &HashMap::new());
    assert_eq!(host.packets(ALICE, "scored_item_lost"), [Vec::<u8>::new()]);
    assert_eq!(host.packets(CAROL, "scored_item_lost").len(), 1);
    assert!(host.packets(BOB, "scored_item_lost").is_empty(), "only the team hears a loss");
    for uuid in [ALICE, BOB, CAROL] {
        assert!(host.packets(uuid, "score_update").is_empty(), "a loss plays no score sound");
    }
}

#[test]
fn an_items_goal_is_won_by_the_team_together() {
    let mut host = FakeHost::default();
    let items = card_items();
    let mut session = play(&mut host, Options { mode: Mode::Inventory, goal: Goal::Items(3), ..Options::default() });
    session.on_inventory(&mut host, ALICE, &holding(&[&items[0], &items[1]]));
    assert!(!session.is_postgame());
    session.on_inventory(&mut host, CAROL, &holding(&[&items[2]]));
    assert!(session.is_postgame(), "red holds three items between its players");
}

#[test]
fn a_lines_goal_ends_the_game_in_standard_mode() {
    let mut host = FakeHost::default();
    let items = card_items();
    let mut session = play(&mut host, Options::default());
    let row: Vec<&String> = items[..5].iter().collect();
    session.on_inventory(&mut host, ALICE, &holding(&row[..3]));
    session.on_inventory(&mut host, ALICE, &holding(&row[3..]));
    assert!(session.is_postgame());
}

#[test]
fn a_team_that_finished_keeps_its_score_in_inventory_mode() {
    let mut host = FakeHost::default();
    let items = card_items();
    let rules = Options { mode: Mode::Inventory, goal: Goal::Items(2), end_when: EndWhen::AllWin, ..Options::default() };
    let mut session = play(&mut host, rules);
    session.on_inventory(&mut host, ALICE, &holding(&[&items[0], &items[1]]));
    assert!(!session.is_postgame(), "blue has not finished");
    // `ScoredItemCheck.updateScores` skips a team that is not playing any more.
    session.on_inventory(&mut host, ALICE, &HashMap::new());
    assert_eq!(score(&session, "bingo_red"), 2);
    session.on_inventory(&mut host, BOB, &holding(&[&items[2], &items[3]]));
    assert!(session.is_postgame());
}

#[test]
fn a_finished_team_of_a_continuing_game_is_sent_card_completed() {
    let mut host = FakeHost::default();
    let items = card_items();
    let rules = Options { goal: Goal::Items(2), end_when: EndWhen::AllWin, ..Options::default() };
    let mut session = play(&mut host, rules);
    session.on_inventory(&mut host, ALICE, &holding(&[&items[0], &items[1]]));
    assert_eq!(host.packets(ALICE, "card_completed"), [vec![1u8]]);
    assert_eq!(host.packets(CAROL, "card_completed"), [vec![1u8]]);
    assert!(host.packets(BOB, "card_completed").is_empty());
    // The last team ends the game: no card_completed then, the game over packet speaks.
    host.clear();
    session.on_inventory(&mut host, BOB, &holding(&[&items[2], &items[3]]));
    assert!(session.is_postgame());
    assert!(host.packets(BOB, "card_completed").is_empty());
}

#[test]
fn an_item_already_held_when_play_begins_counts_without_a_change() {
    let mut host = FakeHost { online: vec![player(ALICE, "Alice")], ..FakeHost::default() };
    let items = card_items();
    let mut session = Session::new(SessionOptions {
        seed: SEED,
        game: GameOptions { countdown_secs: 1, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: None,
        rules: Options { goal: Goal::FullCard, ..Options::default() },
        ..SessionOptions::default()
    });
    session.set_pool(card_pool());
    session.on_join(&mut host, &player(ALICE, "Alice"));
    session.command(&mut host, None, "start ignore_warnings");
    session.on_inventory(&mut host, ALICE, &holding(&[&items[3]]));
    assert!(found(&session, "bingo_red").is_empty(), "nothing scores during the countdown");
    for _ in 0..600 {
        session.tick(&mut host);
    }
    assert_eq!(found(&session, "bingo_red"), [3]);
}

#[test]
fn a_restored_inventory_game_keeps_a_square_until_its_finder_reports() {
    let mut host = FakeHost::default();
    let items = card_items();
    let rules = Options { mode: Mode::Inventory, goal: Goal::FullCard, ..Options::default() };
    let mut first = play(&mut host, rules.clone());
    first.on_inventory(&mut host, ALICE, &holding(&[&items[0]]));
    let saved = first.snapshot_json();
    let mut restored = session(rules);
    restored.restore_from_json(&saved).unwrap();
    restored.on_inventory(&mut host, CAROL, &HashMap::new());
    assert_eq!(found(&restored, "bingo_red"), [0], "Alice has not been heard from");
    restored.on_inventory(&mut host, ALICE, &HashMap::new());
    assert!(found(&restored, "bingo_red").is_empty());
}

#[test]
fn the_elytra_given_at_the_start_does_not_count() {
    let mut host = FakeHost::default();
    host.online = vec![player(ALICE, "Alice")];
    let mut session = session(Options { elytra: true, ..Options::default() });
    session.on_join(&mut host, &player(ALICE, "Alice"));
    session.command(&mut host, None, "start ignore_warnings");
    assert!(
        host.commands.contains(&"give Alice elytra[custom_data={bingo_ignore:1b}]".to_string()),
        "{:?}",
        host.commands
    );
}
