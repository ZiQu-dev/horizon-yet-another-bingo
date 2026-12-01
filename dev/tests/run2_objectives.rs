//! The squares that are not plain items, played through a session as a player plays them: the option is turned on with
//! its command, the game is started, and then items, statistics and advancements change. Expected behaviour is the
//! original's: `PlayerController.respawnPlayer` (statistics and advancements reset at the start),
//! `StatsObjectiveManager`, `AdvancementObjectiveManager`, `InverseObjectiveManager`, `listExcludedIds`, and the
//! challenge files under `objectives/challenge/` (their display and their random goals).
use std::collections::{HashMap, HashSet};

use horizon_bingo::buf::decode;
use horizon_bingo::card_tile::CardTile;
use horizon_bingo::server::card_gen::Pool;
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::objectives::{display_of_key, objective_of_key, Objective};
use horizon_bingo::server::options::{Goal, Mode, Options};
use horizon_bingo::server::multicard::WinCondition;
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::types::Player;
use horizon_bingo::update_card_tiles::CardTilesPacket;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;

const CREEPER: &str = "objective:yet-another-minecraft-bingo:challenge/stat_killed_creeper";
const SLEEP: &str = "objective:yet-another-minecraft-bingo:challenge/never_sleep_in_bed";
const SKELETON: &str = "objective:yet-another-minecraft-bingo:challenge/never_killed_by_skeleton";
const BOAT: &str = "objective:yet-another-minecraft-bingo:challenge/stat_custom_ride_boat";
const ARBALISTIC: &str = "objective:minecraft:adventure/arbalistic";
const ARBALISTIC_ID: &str = "minecraft:adventure/arbalistic";

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    sent: Vec<(u128, String, Vec<u8>)>,
    broadcasts: Vec<String>,
    commands: Vec<String>,
    files: HashMap<String, String>,
    stats: HashMap<(u128, String), i64>,
    advancements: HashSet<(u128, String)>,
}

/// A number for each item the tests look at, so that two pictures can be told apart.
fn numeric(item: &str) -> i32 {
    item.bytes().fold(7i32, |hash, byte| hash.wrapping_mul(31).wrapping_add(i32::from(byte))) & 0x7fff
}

impl ServerHost for FakeHost {
    fn send(&mut self, player: u128, path: &str, payload: Vec<u8>) {
        self.sent.push((player, path.to_string(), payload));
    }
    fn tell(&mut self, _player: u128, _line: &str) {}
    fn broadcast(&mut self, line: &str) {
        self.broadcasts.push(line.to_string());
    }
    fn players(&self) -> Vec<Player> {
        self.online.clone()
    }
    fn item_numeric_id(&self, item: &str) -> Option<i32> {
        Some(numeric(item))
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
    /// As Horizon's `PlayerRef::stat`: 0 for a counter never counted, nothing for a player who is not online.
    fn stat_value(&self, player: u128, _stat_type: &str, stat_name: Option<&str>) -> Option<i64> {
        self.online.iter().any(|p| p.uuid == player).then(|| self.stats.get(&(player, stat_name?.to_string())).copied().or(Some(0))).flatten()
    }
    fn has_advancement(&self, player: u128, id: &str) -> bool {
        self.advancements.contains(&(player, id.to_string()))
    }
    fn advancement_icon(&mut self, id: &str) -> Option<String> {
        (id == ARBALISTIC_ID).then(|| "minecraft:crossbow".to_string())
    }
}

impl FakeHost {
    fn stat(&mut self, player: u128, name: &str, value: i64) {
        self.stats.insert((player, name.to_string()), value);
    }
}

/// A pool of exactly the 25 squares `special` and plain items, all in one tier; `spare` can only replace a square.
fn pool(special: &[&str]) -> Pool {
    let mut keys: Vec<String> = special.iter().map(|key| key.to_string()).collect();
    keys.extend((0..25 - special.len()).map(|i| format!("minecraft:plain_{i}")));
    Pool {
        tiers: [vec![], vec![], vec![], keys, vec![]],
        weights: [vec![], vec![], vec![], vec![1.0; 25], vec![]],
        groups: Vec::new(),
        skipped_tags: Vec::new(),
        tag_files: 0,
    }
}

fn session(rules: Options) -> Session {
    Session::new(SessionOptions {
        seed: 11,
        game: GameOptions { countdown_secs: 0, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: None,
        rules: Options { tier_counts: [0, 0, 0, 25, 0], ..rules },
        ..SessionOptions::default()
    })
}

/// Alice and Carol on red, Bob on blue, and the game is started. The pool holds the squares as keys, so the option is
/// left off (on, it would add every advancement and challenge to the pool). Everyone has reported an empty inventory, as the server sees them when they join.
fn start(host: &mut FakeHost, pool: Pool, rules: Options, prepare: impl FnOnce(&mut FakeHost)) -> Session {
    host.online = [(ALICE, "Alice"), (BOB, "Bob"), (CAROL, "Carol")].map(|(uuid, name)| Player { uuid, name: name.into() }).to_vec();
    let mut session = session(rules);
    session.set_pool(pool);
    for p in host.online.clone() {
        session.on_join(host, &p);
        session.on_inventory(host, p.uuid, &HashMap::new());
    }
    for (uuid, team) in [(ALICE, "red"), (BOB, "blue"), (CAROL, "red")] {
        session.command(host, Some(uuid), &format!("join {team}"));
    }
    prepare(host);
    host.sent.clear();
    host.commands.clear();
    assert_eq!(session.command(host, None, "start ignore_warnings"), "Starting the game...");
    session
}

fn poll(host: &mut FakeHost, session: &mut Session) {
    for _ in 0..20 {
        session.tick(host);
    }
}

fn card(host: &FakeHost, player: u128) -> CardTilesPacket {
    let payload = &host.sent.iter().rev().find(|(to, path, _)| *to == player && path == "update_card_tiles").expect("a card").2;
    decode(payload, CardTilesPacket::read).expect("update_card_tiles decodes")
}

fn tile(host: &FakeHost, player: u128, id: &str) -> CardTile {
    card(host, player).tiles.into_iter().map(|(_, tile)| tile).find(|tile| tile.id.as_deref() == Some(id)).expect(id)
}

fn found(host: &FakeHost, player: u128, id: &str) -> bool {
    tile(host, player, id).progress == 1.0
}

#[test]
fn a_start_takes_every_players_advancements() {
    let mut host = FakeHost::default();
    start(&mut host, pool(&[ARBALISTIC]), Options::default(), |_| {});
    for name in ["Alice", "Bob", "Carol"] {
        let revoke = format!("advancement revoke {name} everything");
        assert!(host.commands.contains(&revoke), "{revoke}: {:?}", host.commands);
    }
}

#[test]
fn a_statistic_counts_from_the_start_of_play() {
    let mut host = FakeHost::default();
    // Alice killed five creepers before the round: they do not count.
    let mut session = start(&mut host, pool(&[CREEPER]), Options::default(), |host| host.stat(ALICE, "minecraft:creeper", 5));
    poll(&mut host, &mut session);
    assert!(!found(&host, ALICE, "minecraft:creeper"));
    let mut host = FakeHost::default();
    let mut session = start(&mut host, pool(&[CREEPER]), Options::default(), |host| host.stat(ALICE, "minecraft:creeper", 5));
    // One more in the first second of play, before the first poll.
    host.stat(ALICE, "minecraft:creeper", 6);
    poll(&mut host, &mut session);
    assert!(found(&host, ALICE, "minecraft:creeper"));
}

#[test]
fn a_statistic_square_stays_while_its_player_is_offline() {
    let mut host = FakeHost::default();
    let mut session = start(&mut host, pool(&[CREEPER, SLEEP]), Options::default(), |_| {});
    host.stat(ALICE, "minecraft:creeper", 1);
    poll(&mut host, &mut session);
    assert!(found(&host, CAROL, "minecraft:creeper"));
    host.online.retain(|p| p.uuid != ALICE);
    session.on_leave(&mut host, ALICE);
    poll(&mut host, &mut session);
    // Any later packet to Carol still has the square: the original reads an offline player's statistics.
    session.on_inventory(&mut host, CAROL, &HashMap::from([("minecraft:plain_0".to_string(), 1)]));
    assert!(found(&host, CAROL, "minecraft:creeper"));
    assert!(found(&host, CAROL, "minecraft:sleep_in_bed"));
}

#[test]
fn lockout_leaves_inverse_squares_to_every_team_and_frees_a_lost_square() {
    let mut host = FakeHost::default();
    let rules = Options { mode: Mode::Lockout, ..Options::default() };
    let mut session = start(&mut host, pool(&[SKELETON, SLEEP]), rules, |_| {});
    poll(&mut host, &mut session);
    assert!(found(&host, ALICE, "minecraft:skeleton"));
    assert!(found(&host, BOB, "minecraft:skeleton"));
    // "Never sleep in a bed" is a statistic: the first team holds it (red, polled in the presets' order), and when it
    // loses it the other team gets it.
    let (first, second, sleeper) = if found(&host, ALICE, "minecraft:sleep_in_bed") { (ALICE, BOB, ALICE) } else { (BOB, ALICE, BOB) };
    assert!(!found(&host, second, "minecraft:sleep_in_bed"));
    // The whole first team sleeps.
    host.stat(sleeper, "minecraft:sleep_in_bed", 1);
    if sleeper == ALICE {
        host.stat(CAROL, "minecraft:sleep_in_bed", 1);
    }
    poll(&mut host, &mut session);
    poll(&mut host, &mut session);
    assert!(!found(&host, first, "minecraft:sleep_in_bed"));
    assert!(found(&host, second, "minecraft:sleep_in_bed"));
}

#[test]
fn a_replacement_square_is_never_an_advancement_already_earned() {
    for seed_item in 0..4 {
        let mut pool = pool(&[]);
        pool.tiers[3].extend([ARBALISTIC.to_string(), "minecraft:spare".to_string()]);
        // The 25 first squares are the plain ones: the advancement and the spare weigh nothing next to them.
        pool.weights[3] = vec![1e12; 25];
        pool.weights[3].extend([1.0, 1e-9]);
        let mut host = FakeHost::default();
        let rules = Options { win_condition: WinCondition::ReplaceGoals, goal: Goal::Items(20), ..Options::default() };
        let mut session = start(&mut host, pool, rules, |_| {});
        host.advancements.insert((ALICE, ARBALISTIC_ID.into()));
        session.on_inventory(&mut host, ALICE, &HashMap::from([(format!("minecraft:plain_{seed_item}"), 1)]));
        let ids: Vec<String> = card(&host, ALICE).tiles.into_iter().filter_map(|(_, tile)| tile.id).collect();
        assert!(ids.contains(&"minecraft:spare".to_string()), "{ids:?}");
        assert!(!ids.contains(&ARBALISTIC_ID.to_string()), "{ids:?}");
    }
}

#[test]
fn a_random_goal_is_rolled_for_the_card_and_kept() {
    let mut host = FakeHost::default();
    let mut session = start(&mut host, pool(&[BOAT]), Options::default(), |_| {});
    let name = format!("{:?}", tile(&host, ALICE, "minecraft:boat_one_cm").name);
    let saved = session.snapshot_json();
    let key = saved.split('"').find(|part| part.starts_with(BOAT)).expect("the card's key").to_string();
    let Some(Objective::Stats { min, .. }) = objective_of_key(&key) else { panic!("{key}") };
    assert!((1000..=10000).contains(&min), "{min}");
    assert!(name.contains("stat_custom_ride_boat") && name.contains(&min.to_string()), "{name}");
    assert_eq!(display_of_key(&key).name.expect("a name").1, format!("Row a Boat for {min}cm"));
    host.stat(ALICE, "minecraft:boat_one_cm", min - 1);
    poll(&mut host, &mut session);
    assert!(!found(&host, ALICE, "minecraft:boat_one_cm"));
    host.stat(ALICE, "minecraft:boat_one_cm", min);
    poll(&mut host, &mut session);
    assert!(found(&host, ALICE, "minecraft:boat_one_cm"));
}

#[test]
fn objective_squares_have_the_pictures_and_names_the_original_gives() {
    let mut host = FakeHost::default();
    let mut session = start(&mut host, pool(&[ARBALISTIC, CREEPER, SLEEP]), Options::default(), |_| {});
    poll(&mut host, &mut session);
    let picture = |tile: &CardTile| tile.image.item.as_ref().map(|stack| stack.item);
    assert_eq!(picture(&tile(&host, ALICE, ARBALISTIC_ID)), Some(numeric("minecraft:crossbow")));
    let creeper = tile(&host, ALICE, "minecraft:creeper");
    assert_eq!(picture(&creeper), Some(numeric("minecraft:creeper_head")));
    assert!(format!("{:?}", creeper.name).contains("bingo.objective.challenge.stat_killed_creeper"));
    let sleep = tile(&host, ALICE, "minecraft:sleep_in_bed");
    assert_eq!(picture(&sleep), Some(numeric("minecraft:red_bed")));
    assert_eq!(sleep.image.decoration, horizon_bingo::card_tile_image::Decoration::Forbidden);
    // The coordinate line stays under the advancement's description, once.
    assert_eq!(tile(&host, ALICE, ARBALISTIC_ID).lore.len(), 2);
}

#[test]
fn consume_items_takes_a_plain_item_found_on_a_card_with_other_squares() {
    let mut host = FakeHost::default();
    let mut rules = Options::default();
    rules.hidden_consume.consume_items = true;
    let mut session = start(&mut host, pool(&[ARBALISTIC]), rules, |_| {});
    session.on_inventory(&mut host, ALICE, &HashMap::from([("minecraft:plain_3".to_string(), 1)]));
    assert!(host.commands.iter().any(|line| line == "clear Alice minecraft:plain_3 1"), "{:?}", host.commands);
}

#[test]
fn hidden_items_show_a_plain_square_of_an_objective_card_once_seen() {
    let mut host = FakeHost::default();
    let mut rules = Options::default();
    rules.hidden_consume.hidden_items = true;
    let mut session = start(&mut host, pool(&[ARBALISTIC]), rules, |_| {});
    assert!(card(&host, ALICE).tiles.iter().all(|(_, tile)| tile.is_hidden));
    session.on_inventory(&mut host, ALICE, &HashMap::from([("minecraft:plain_3".to_string(), 1)]));
    assert!(found(&host, ALICE, "minecraft:plain_3"));
    assert!(card(&host, BOB).tiles.iter().all(|(_, tile)| tile.is_hidden));
}

#[test]
fn the_option_command_decides_what_the_card_is_drawn_from() {
    let non_items = |option: Option<&str>| {
        let mut host = FakeHost { online: vec![Player { uuid: ALICE, name: "Alice".into() }], ..FakeHost::default() };
        let mut session = Session::new(SessionOptions { seed: 11, game: GameOptions { countdown_secs: 0, time_limit_secs: None }, ..SessionOptions::default() });
        let alice = host.online[0].clone();
        session.on_join(&mut host, &alice);
        if let Some(line) = option {
            session.command(&mut host, None, line);
        }
        session.command(&mut host, Some(ALICE), "join red");
        session.command(&mut host, None, "start");
        // During the game the option can no longer change.
        session.command(&mut host, None, "objectives off");
        let saved = session.snapshot_json();
        saved.matches("\"item\": \"objective:").count()
    };
    assert_eq!(non_items(None), 0);
    assert!(non_items(Some("objectives on")) > 0);
}
