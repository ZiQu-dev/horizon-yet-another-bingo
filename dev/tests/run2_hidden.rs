//! Hidden items and consume items played end to end: the panel tile, who sees what (teams, spectators, finished
//! teams, postgame), chat, and what is taken from inventories, on plain and objective cards. Expected values follow the
//! original's `CardViewService`, `GameMessageService`, `ScoredItemCheck` and `ItemObjectiveManager`.
use std::collections::{HashMap, HashSet};

use horizon_bingo::buf::decode;
use horizon_bingo::card_tile::CardTile;
use horizon_bingo::server::card_gen::Pool;
use horizon_bingo::server::commands::{parse, Command};
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::hidden_consume::{CardMode, HiddenConsume};
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::lobby_scene::{self, Click, PanelState};
use horizon_bingo::server::options::{EndWhen, Goal, Mode, Options};
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::store;
use horizon_bingo::server::types::Player;
use horizon_bingo::update_card_tiles::CardTilesPacket;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;
const RED: &str = "bingo_red";
const BLUE: &str = "bingo_blue";

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    sent: Vec<(u128, String, Vec<u8>)>,
    commands: Vec<String>,
    told: Vec<(u128, String)>,
    broadcasts: Vec<String>,
    files: HashMap<String, String>,
    advancements: HashSet<(u128, String)>,
}

impl ServerHost for FakeHost {
    fn send(&mut self, player: u128, path: &str, payload: Vec<u8>) {
        self.sent.push((player, path.to_string(), payload));
    }
    fn tell(&mut self, player: u128, line: &str) {
        self.told.push((player, line.to_string()));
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
    fn has_advancement(&self, player: u128, id: &str) -> bool {
        self.advancements.contains(&(player, id.to_string()))
    }
}

impl FakeHost {
    /// The last card packet of `team` sent to `player`.
    fn card(&self, player: u128, team: &str) -> Option<CardTilesPacket> {
        self.sent
            .iter()
            .filter(|(to, path, _)| *to == player && path == "update_card_tiles")
            .map(|(_, _, payload)| decode(payload, CardTilesPacket::read).expect("decodes"))
            .filter(|packet| packet.team_key.as_deref() == Some(team))
            .last()
    }

    fn clears(&self) -> Vec<String> {
        // A bare `clear <name>` is the round's reset of a player, not a taken item.
        let taken = |c: &&String| c.starts_with("clear ") && c.split(' ').count() > 2;
        let mut clears: Vec<String> = self.commands.iter().filter(taken).cloned().collect();
        clears.sort();
        clears
    }

    fn told_to(&self, player: u128) -> Vec<&str> {
        self.told.iter().filter(|(to, _)| *to == player).map(|(_, line)| line.as_str()).collect()
    }
}

fn player(uuid: u128, name: &str) -> Player {
    Player { uuid, name: name.to_string() }
}

fn tile(packet: &CardTilesPacket, index: i32) -> &CardTile {
    &packet.tiles.iter().find(|(i, _)| *i == index).expect("the square is in the packet").1
}

fn hidden_count(packet: &CardTilesPacket) -> usize {
    packet.tiles.iter().filter(|(_, tile)| tile.is_hidden).count()
}

fn held(items: &[&str]) -> HashMap<String, u32> {
    items.iter().map(|item| (item.to_string(), 1)).collect()
}

fn session(rules: Options) -> Session {
    Session::new(SessionOptions {
        seed: 7,
        game: GameOptions { countdown_secs: 0, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: None,
        rules,
        ..SessionOptions::default()
    })
}

/// Alice on red, Bob on blue, Carol a spectator; the game is started.
fn start_with(host: &mut FakeHost, session: &mut Session) {
    host.online = vec![player(ALICE, "Alice"), player(BOB, "Bob"), player(CAROL, "Carol")];
    for p in host.online.clone() {
        session.on_join(host, &p);
    }
    session.command(host, Some(ALICE), "join red");
    session.command(host, Some(BOB), "join blue");
    session.command(host, Some(CAROL), "spectator");
    host.sent.clear();
    host.commands.clear();
    assert_eq!(session.command(host, None, "start ignore_warnings"), "Starting the game...");
    for uuid in [ALICE, BOB] {
        session.on_inventory(host, uuid, &HashMap::new());
    }
}

fn start(rules: Options) -> (FakeHost, Session) {
    let mut host = FakeHost::default();
    let mut session = session(rules);
    start_with(&mut host, &mut session);
    (host, session)
}

fn rules(hidden_items: bool, consume_items: bool) -> Options {
    Options { hidden_consume: HiddenConsume { hidden_items, consume_items }, ..Options::default() }
}

/// The items of the seed's plain card, from a round that hides nothing.
fn card_items() -> Vec<String> {
    let (host, _) = start(Options::default());
    host.card(ALICE, RED).expect("red's card").tiles.iter().map(|(_, t)| t.id.clone().expect("an id")).collect()
}

#[test]
fn the_panel_tiles_turn_the_two_modes_on_and_off() {
    let mut host = FakeHost::default();
    let mut session = session(Options { mode: Mode::Inventory, ..Options::default() });
    // The middles of the Hidden Items and Consume Items tiles on the wall.
    for (x, y, expected) in [(-4.2, 17.25, "mode hidden_items on"), (-2.9, 17.25, "mode consume_items on")] {
        let click = lobby_scene::click_at([f64::floor(x) as i32, f64::floor(y) as i32, -6], [x, y, -5.0]);
        let Some(Click::Panel(action)) = click else { panic!("a rule tile: {click:?}") };
        let state = PanelState { mode: session.rules().mode, ..PanelState::default() };
        let line = lobby_scene::panel_command(action, &state).expect("a command");
        assert_eq!(line, expected);
        session.command(&mut host, None, &line);
    }
    assert_eq!(session.rules().hidden_consume, HiddenConsume { hidden_items: true, consume_items: true });
    assert_eq!(session.rules().mode, Mode::Standard, "consume items left inventory mode");
}

#[test]
fn the_mode_commands_without_a_value_toggle() {
    // `executesToggle`: `/bingo mode hidden_items` flips the flag.
    assert_eq!(parse("mode hidden_items"), Ok(Command::CardModeToggle(CardMode::HiddenItems)));
    let mut host = FakeHost::default();
    let mut session = session(Options::default());
    session.command(&mut host, None, "mode consume_items");
    assert!(session.rules().hidden_consume.consume_items);
    session.command(&mut host, None, "mode consume_items");
    assert!(!session.rules().hidden_consume.consume_items);
    assert_eq!(store::options_from_json(&host.files["options.json"]).hidden_consume, HiddenConsume::default());
}

#[test]
fn a_spectator_sees_every_teams_card_as_that_team_sees_it() {
    let items = card_items();
    let (mut host, mut session) = start(rules(true, false));
    for team in [RED, BLUE] {
        let card = host.card(CAROL, team).unwrap_or_else(|| panic!("the spectator gets {team}'s card"));
        assert_eq!(hidden_count(&card), 25, "{team} has seen nothing");
    }
    session.on_inventory(&mut host, ALICE, &held(&[&items[0]]));
    let red = host.card(CAROL, RED).expect("red");
    assert_eq!(tile(&red, 0).id.as_deref(), Some(items[0].as_str()));
    assert_eq!(hidden_count(&red), 24);
    assert_eq!(hidden_count(&host.card(CAROL, BLUE).expect("blue")), 25);
    // The players still only get their own team's card.
    assert!(host.card(ALICE, BLUE).is_none() && host.card(BOB, RED).is_none());
}

#[test]
fn a_spectator_sees_the_cards_without_hidden_items_too() {
    let items = card_items();
    let (mut host, mut session) = start(Options::default());
    assert_eq!(host.card(CAROL, BLUE).expect("blue's card").tiles.len(), 25);
    session.on_inventory(&mut host, ALICE, &held(&[&items[0]]));
    assert_eq!(tile(&host.card(CAROL, RED).expect("red"), 0).progress, 1.0);
}

#[test]
fn postgame_sends_every_card_with_every_square_shown_to_everyone() {
    let (mut host, mut session) = start(rules(true, false));
    host.sent.clear();
    session.command(&mut host, None, "end");
    for viewer in [ALICE, BOB, CAROL] {
        for team in [RED, BLUE] {
            let card = host.card(viewer, team).unwrap_or_else(|| panic!("player {viewer} gets {team}'s card"));
            assert_eq!(hidden_count(&card), 0, "player {viewer}, {team}");
        }
    }
}

#[test]
fn a_team_that_has_finished_sees_its_whole_card_while_the_game_goes_on() {
    let items = card_items();
    let (mut host, mut session) = start(Options { goal: Goal::Items(1), end_when: EndWhen::AllWin, ..rules(true, false) });
    session.on_inventory(&mut host, ALICE, &held(&[&items[0]]));
    assert!(!session.is_postgame(), "blue is still playing");
    assert_eq!(hidden_count(&host.card(ALICE, RED).expect("red")), 0, "red has finished");
    assert_eq!(hidden_count(&host.card(CAROL, RED).expect("red")), 0);
    assert_eq!(hidden_count(&host.card(CAROL, BLUE).expect("blue")), 25, "blue has not");
}

#[test]
fn the_find_is_named_for_its_team_and_the_spectator_and_starred_for_the_other_team() {
    let items = card_items();
    let (mut host, mut session) = start(rules(true, false));
    host.told.clear();
    session.on_inventory(&mut host, ALICE, &held(&[&items[0]]));
    let name = items[0].trim_start_matches("minecraft:");
    for viewer in [ALICE, CAROL] {
        assert!(host.told_to(viewer).iter().any(|line| line.contains(name)), "{viewer}: {:?}", host.told);
    }
    assert!(host.told_to(BOB).contains(&"Alice got *****"), "{:?}", host.told);
    assert!(!host.told_to(BOB).iter().any(|line| line.contains(name)));
    assert!(!host.broadcasts.iter().any(|line| line.contains(name)));
}

#[test]
fn consume_takes_the_item_once_and_the_square_stays_after_it_is_gone() {
    let items = card_items();
    let (mut host, mut session) = start(rules(false, true));
    session.on_inventory(&mut host, ALICE, &held(&[&items[0]]));
    assert_eq!(host.clears(), vec![format!("clear Alice {} 1", items[0])]);
    // The game's next report after the `clear`: the item is gone.
    session.on_inventory(&mut host, ALICE, &HashMap::new());
    assert_eq!(tile(&host.card(ALICE, RED).expect("red"), 0).progress, 1.0);
}

#[test]
fn consume_in_lockout_leaves_the_second_teams_item() {
    let items = card_items();
    let (mut host, mut session) = start(Options { mode: Mode::Lockout, ..rules(false, true) });
    session.on_inventory(&mut host, ALICE, &held(&[&items[0]]));
    session.on_inventory(&mut host, BOB, &held(&[&items[0]]));
    assert_eq!(host.clears(), vec![format!("clear Alice {} 1", items[0])]);
}

// ---- Objective cards ----

const COPPER: &str = "objective:yet-another-minecraft-bingo:challenge/all_copper_armor";
const FLINT: &str = "objective:yet-another-minecraft-bingo:challenge/never_get_flint_and_steel";
const ARBALISTIC: &str = "objective:minecraft:adventure/arbalistic";
const ARMOR: [&str; 4] = ["minecraft:copper_boots", "minecraft:copper_chestplate", "minecraft:copper_helmet", "minecraft:copper_leggings"];

/// A card holding the three objective squares and 22 plain items.
fn objective_start(rules: Options) -> (FakeHost, Session) {
    let mut keys: Vec<String> = [COPPER, FLINT, ARBALISTIC].iter().map(|key| key.to_string()).collect();
    keys.extend((0..22).map(|i| format!("minecraft:plain_{i}")));
    let pool = Pool {
        tiers: [vec![], vec![], vec![], keys[..9].to_vec(), keys[9..].to_vec()],
        weights: [vec![], vec![], vec![], vec![1.0; 9], vec![1.0; 16]],
        groups: Vec::new(),
        skipped_tags: Vec::new(),
        tag_files: 0,
    };
    let mut host = FakeHost::default();
    let mut session = session(rules);
    session.set_pool(pool);
    start_with(&mut host, &mut session);
    (host, session)
}

/// The tile shown with this id, if any square shows it.
fn shown<'a>(packet: &'a CardTilesPacket, id: &str) -> Option<&'a CardTile> {
    packet.tiles.iter().map(|(_, t)| t).find(|t| !t.is_hidden && t.id.as_deref().is_some_and(|found| found.contains(id)))
}

#[test]
fn hidden_items_hides_objective_cards_until_a_square_is_seen() {
    let (mut host, mut session) = objective_start(rules(true, false));
    let at_start = host.card(ALICE, RED).expect("red");
    // The "never get flint and steel" square is achieved at the start, so it is the only one shown.
    assert_eq!(hidden_count(&at_start), 24, "{at_start:?}");
    assert!(shown(&at_start, "minecraft:flint_and_steel").is_some());
    assert_eq!(hidden_count(&host.card(CAROL, BLUE).expect("blue")), 24);

    // One piece of the copper armour is enough to see the all-of square, though not to score it.
    session.on_inventory(&mut host, ALICE, &held(&ARMOR[..1]));
    let red = host.card(ALICE, RED).expect("red");
    assert_eq!(shown(&red, "minecraft:copper_boots").expect("seen").progress, 0.0);
    assert_eq!(hidden_count(&red), 23);

    // A plain square is seen and scored.
    session.on_inventory(&mut host, ALICE, &held(&["minecraft:plain_0"]));
    let red = host.card(ALICE, RED).expect("red");
    assert!(shown(&red, "minecraft:plain_0").is_some());
    assert!(shown(&red, "minecraft:copper_boots").is_some(), "a seen square stays shown");
    assert_eq!(hidden_count(&red), 22);
}

#[test]
fn an_objective_find_is_starred_for_the_other_team() {
    let (mut host, mut session) = objective_start(rules(true, false));
    host.told.clear();
    host.broadcasts.clear();
    session.on_inventory(&mut host, ALICE, &held(&["minecraft:plain_0"]));
    assert!(host.told_to(BOB).contains(&"Alice got *****"), "{:?} {:?}", host.told, host.broadcasts);
    assert!(host.told_to(ALICE).iter().any(|line| line.contains("plain_0")));
    assert!(!host.broadcasts.iter().any(|line| line.contains("plain_0")));
}

#[test]
fn consume_takes_every_item_of_an_objective_square() {
    let (mut host, mut session) = objective_start(rules(false, true));
    session.on_inventory(&mut host, ALICE, &held(&["minecraft:plain_0"]));
    assert_eq!(host.clears(), vec!["clear Alice minecraft:plain_0 1".to_string()]);
    host.commands.clear();
    session.on_inventory(&mut host, ALICE, &held(&ARMOR));
    let expected: Vec<String> = ARMOR.iter().map(|item| format!("clear Alice {item} 1")).collect();
    assert_eq!(host.clears(), expected);
    // An advancement square has nothing to take.
    host.commands.clear();
    host.advancements.insert((ALICE, "minecraft:adventure/arbalistic".to_string()));
    for _ in 0..20 {
        session.tick(&mut host);
    }
    assert!(host.clears().is_empty(), "{:?}", host.commands);
}

#[test]
fn a_square_seen_without_being_scored_survives_a_restart() {
    // Seeing the copper boots reveals the all-of square without scoring it.
    let (mut host, mut running) = objective_start(rules(true, false));
    running.on_inventory(&mut host, ALICE, &held(&ARMOR[..1]));
    let saved = &host.files["game-state.json"];
    let mut again = FakeHost { online: vec![player(ALICE, "Alice")], ..FakeHost::default() };
    again.files.insert("game-state.json".to_string(), saved.clone());
    let mut restarted = session(Options::default());
    restarted.on_join(&mut again, &player(ALICE, "Alice"));
    let red = again.card(ALICE, RED).expect("red");
    assert!(shown(&red, "minecraft:copper_boots").is_some(), "{} hidden", hidden_count(&red));
}
