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
    /// Items held by (player, custom-data tag), and the players who wear something on the chest.
    tagged: HashMap<(u128, String), u32>,
    chest_worn: Vec<u128>,
    removed: Vec<(u128, String)>,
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
    fn tagged_item_count(&self, player: u128, tag: &str) -> Option<u32> {
        Some(self.tagged.get(&(player, tag.to_string())).copied().unwrap_or(0))
    }
    fn chest_is_empty(&self, player: u128) -> Option<bool> {
        Some(!self.chest_worn.contains(&player))
    }
    fn remove_tagged(&mut self, player: u128, tag: &str) {
        self.removed.push((player, tag.to_string()));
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

fn gear(host: &mut FakeHost) -> Vec<String> {
    host.take_commands().into_iter().filter(|line| line.contains("elytra_gear")).collect()
}

#[test]
fn elytra_keeps_a_worn_elytra_and_two_rockets_on_every_team_player() {
    let (mut session, mut host) = lobby(None);
    host.chest_worn.push(BOB);
    run(&mut session, &mut host, "elytra on");
    start(&mut session, &mut host);
    host.take_commands();
    ticks(&mut session, &mut host, 5);
    let elytra = "minecraft:elytra[minecraft:unbreakable={},minecraft:custom_data={bingo_ignore:1b,bingo_elytra_gear:1b,bingo_elytra:1b}]";
    let rocket = "minecraft:firework_rocket[minecraft:custom_data={bingo_ignore:1b,bingo_elytra_gear:1b,bingo_rocket:1b}]";
    assert_eq!(
        gear(&mut host),
        [
            format!("item replace entity Alice armor.chest with {elytra}"),
            format!("give Alice {rocket} 2"),
            format!("give Bob {elytra}"),
            format!("give Bob {rocket} 2"),
        ],
        "Bob wears a chestplate, so his goes in the inventory"
    );
    for player in [ALICE, BOB] {
        host.tagged.insert((player, "bingo_elytra".into()), 1);
        host.tagged.insert((player, "bingo_rocket".into()), 2);
    }
    ticks(&mut session, &mut host, 20);
    assert_eq!(gear(&mut host), Vec::<String>::new());
    // Alice fires a rocket.
    host.tagged.insert((ALICE, "bingo_rocket".into()), 1);
    ticks(&mut session, &mut host, 5);
    assert_eq!(gear(&mut host), [format!("give Alice {rocket} 1")]);
    // Turned off in play, both players' gear is taken.
    run(&mut session, &mut host, "elytra off");
    assert_eq!(host.removed, [(ALICE, "bingo_elytra_gear".to_string()), (BOB, "bingo_elytra_gear".to_string())]);
    host.tagged.clear();
    ticks(&mut session, &mut host, 20);
    assert_eq!(gear(&mut host), Vec::<String>::new());
}

/// The preview card is not enough here: the dealt card is read from the tiles of the round.
fn dealt(setup: &str) -> Vec<String> {
    let (mut session, mut host) = lobby(None);
    // Exactly 25 items in the last tier, two of them the feature's, and 25 spares in the one above.
    let mut last: Vec<String> = (0..23).map(|n| format!("\"minecraft:thing_{n}\"")).collect();
    last.extend(["\"minecraft:elytra\"".to_string(), "\"minecraft:firework_rocket\"".to_string()]);
    let spare: Vec<String> = (0..25).map(|n| format!("\"minecraft:spare_{n}\"")).collect();
    let json = format!("{{\"S\":[],\"A\":[],\"B\":[],\"C\":[{}],\"D\":[{}]}}", spare.join(","), last.join(","));
    session.set_pool(horizon_bingo::server::card_gen::pool_from_json(&json).expect("pool"));
    run(&mut session, &mut host, "difficulty 0 0 0 0 25");
    run(&mut session, &mut host, setup);
    start(&mut session, &mut host);
    ticks(&mut session, &mut host, 5);
    card_items(&host, ALICE)
}

#[test]
fn with_elytra_on_neither_elytra_nor_rockets_are_dealt() {
    let feature = |item: &&String| item.ends_with(":elytra") || item.ends_with(":firework_rocket");
    assert_eq!(dealt("elytra off").iter().filter(feature).count(), 2);
    let on = dealt("elytra on");
    assert_eq!((on.len(), on.iter().filter(feature).count()), (25, 0));
}

fn spread_commands(distance: u32) -> Vec<String> {
    let (mut session, mut host) = lobby(Some((0, 1000)));
    run(&mut session, &mut host, &format!("spawndistance {distance}"));
    host.take_commands();
    start(&mut session, &mut host);
    host.take_commands().into_iter().filter(|line| line.contains("spread") || line.contains("spawnpoint")).collect()
}

#[test]
fn spawn_distance_spreads_the_teams_and_keeps_their_respawn_there() {
    let commands = spread_commands(50);
    assert!(commands.contains(&"spreadplayers 0 0 800 1600 false @a[tag=bingo_spread]".to_string()), "{commands:?}");
    for name in ["Alice", "Bob"] {
        assert!(commands.contains(&format!("execute as {name} at {name} run spawnpoint {name} ~ ~ ~")), "{commands:?}");
    }
    assert_eq!(spread_commands(0), Vec::<String>::new(), "0: every team at one spawn");
}

#[test]
fn the_starting_kit_comes_back_after_a_death_unless_the_inventory_is_kept() {
    let (mut session, mut host) = lobby(None);
    run(&mut session, &mut host, "kit add bread 8");
    start(&mut session, &mut host);
    host.take_commands();
    session.on_respawn(&mut host, ALICE);
    assert_eq!(host.take_commands(), ["give Alice minecraft:bread 8"]);
    run(&mut session, &mut host, "keepinventory on");
    session.on_respawn(&mut host, ALICE);
    assert_eq!(host.take_commands(), Vec::<String>::new());
}
