//! The Features, More... and Customize pages of the lobby and their commands, played the way a player does it: the
//! panel tile through `lobby_scene::click_at`, the chest slot through `menu::click`, the command it yields through the
//! session, then a round with ticks and finds. Expected values are the original's (`Features.kt`, `ElytraService.kt`,
//! `NightVisionController.kt`, `GameRuleController.kt`, `SpawnService.kt`, `CardService.kt`).
use std::collections::HashMap;

use horizon_bingo::buf::decode;
use horizon_bingo::update_card_tiles::CardTilesPacket;

use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::lobby_scene::{self, Click, PanelPage};
use horizon_bingo::server::menu::{self, Action, Outcome, Page, View};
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
    fn tagged_items(&self, player: u128, tag: &str) -> Option<u32> {
        Some(self.tagged.get(&(player, tag.to_string())).copied().unwrap_or(0))
    }
    fn chest_slot_empty(&self, player: u128) -> Option<bool> {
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
    host.take_commands().into_iter().filter(|line| line.contains("bingo_vanish")).collect()
}

/// Ticks until the mode gives something (it waits a tick after the round's `clear`), and returns what it gave then.
fn next_gear(session: &mut Session, host: &mut FakeHost) -> Vec<String> {
    for _ in 0..10 {
        session.tick(host);
        let given = gear(host);
        if !given.is_empty() {
            return given;
        }
    }
    Vec::new()
}

#[test]
fn elytra_keeps_a_worn_elytra_and_two_rockets_on_every_team_player() {
    let (mut session, mut host) = lobby(None);
    host.chest_worn.push(BOB);
    run(&mut session, &mut host, "elytra on");
    start(&mut session, &mut host);
    host.take_commands();
    let elytra = "minecraft:elytra[unbreakable={},custom_data={bingo_vanish:1b,bingo_keep:1b,bingo_ignore:1b,bingo_elytra:1b}]";
    let rocket = "minecraft:firework_rocket[custom_data={bingo_vanish:1b,bingo_keep:1b,bingo_ignore:1b,bingo_rocket:1b}]";
    assert_eq!(
        next_gear(&mut session, &mut host),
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
    assert_eq!(next_gear(&mut session, &mut host), [format!("give Alice {rocket} 1")]);
    // Turned off in play, both players' gear is taken.
    run(&mut session, &mut host, "elytra off");
    let tags = |player| ["bingo_elytra", "bingo_rocket"].map(|tag| (player, tag.to_string()));
    assert_eq!(host.removed, [tags(ALICE), tags(BOB)].concat());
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
    // Each team gets its own place on the ring (`SpreadPlayers.spreadGroups`; the ring itself is in run2_runtime.rs).
    for name in ["Alice", "Bob"] {
        let spread = |line: &&String| line.contains(" run spreadplayers ") && line.ends_with(&format!(" false {name}"));
        assert_eq!(commands.iter().filter(spread).count(), 1, "{commands:?}");
        assert!(commands.contains(&format!("execute at {name} run spawnpoint {name} ~ ~ ~")), "{commands:?}");
    }
    assert!(!spread_commands(0).iter().any(|line| line.contains("spreadplayers")), "0: every team at one spawn");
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

/// A player's way to a feature: the panel's tile opens the page, a click on the slot yields the command.
fn click_slot(session: &mut Session, host: &mut FakeHost, page: &Page, slot: usize) {
    let rules = session.rules().clone();
    let view = View { rules: &rules, pregame: session.is_pregame(), operator: true };
    let Outcome::Run(line) = menu::click(page, slot, &view) else { panic!("slot {slot} of {page:?} runs nothing") };
    session.command(host, Some(ALICE), &line);
}

/// The point of the panel's wall that hits the tile.
fn panel_click(wanted: Click) -> Click {
    for x in -48..58 {
        for y in 164..188 {
            let point = [f64::from(x) / 10.0 + 0.05, f64::from(y) / 10.0 + 0.05, -4.95];
            let block = [point[0].floor() as i32, point[1].floor() as i32, -6];
            if lobby_scene::click_at(block, point) == Some(wanted) {
                return wanted;
            }
        }
    }
    panic!("no tile of the panel gives {wanted:?}");
}

#[test]
fn every_features_slot_clicked_from_the_panel_takes_effect_in_the_round() {
    assert_eq!(panel_click(Click::Open(PanelPage::Features)), Click::Open(PanelPage::Features));
    let (mut session, mut host) = lobby(Some((0, 1000)));
    run(&mut session, &mut host, "kit add bread 1");
    let page = Page::Features;
    // PvP off, keep inventory on, elytra on, night vision on, the kit cleared, 100 chunks, no preview, no recipes.
    for slot in [0, 1, 2, 3, 4, 8, 9, 10] {
        click_slot(&mut session, &mut host, &page, slot);
    }
    let rules = session.rules();
    assert!(!rules.pvp && rules.keep_inventory && rules.elytra && rules.night_vision);
    assert!(rules.kit.is_empty() && !rules.preview_card && !rules.unlock_recipes);
    assert_eq!(rules.spawn_distance, 100);
    host.take_commands();
    start(&mut session, &mut host);
    ticks(&mut session, &mut host, 5);
    assert_eq!((host.rules["pvp"], host.rules["keep_inventory"]), (false, true));
    let commands = host.take_commands();
    for expected in [
        "recipe take Alice *",
        "effect give Alice night_vision infinite 0 true",
    ] {
        assert!(commands.iter().any(|line| line == expected), "{expected}: {commands:?}");
    }
    assert!(commands.iter().any(|line| line.contains(" run spreadplayers ")), "{commands:?}");
    assert!(commands.iter().any(|line| line.contains("armor.chest with minecraft:elytra")), "{commands:?}");
    assert!(!commands.iter().any(|line| line.contains("bread")), "{commands:?}");
}

#[test]
fn recipes_are_unlocked_at_the_start_by_default() {
    let (mut session, mut host) = lobby(None);
    host.take_commands();
    start(&mut session, &mut host);
    assert!(host.take_commands().contains(&"recipe give Alice *".to_string()));
}

#[test]
fn more_and_customize_open_pages_whose_every_slot_works_and_back_returns() {
    for (tile, page) in [(PanelPage::Goal, Page::Goal), (PanelPage::Items, Page::Items), (PanelPage::Features, Page::Features)] {
        panel_click(Click::Open(tile));
        let (mut session, mut host) = lobby(None);
        let rules = session.rules().clone();
        let view = View { rules: &rules, pregame: true, operator: true };
        assert_eq!(menu::click(&page, menu::BACK_SLOT, &view), Outcome::Show(Page::Root));
        assert_eq!(menu::click(&page, menu::CLOSE_SLOT, &view), Outcome::Close);
        for (index, slot) in menu::slots(&page, &view) {
            let Action::Run(line) = slot.action else { continue };
            let before = (session.rules().clone(), session.time_limit_minutes());
            let reply = session.command(&mut host, Some(ALICE), &line);
            let after = (session.rules().clone(), session.time_limit_minutes());
            let selected = slot.lore.iter().any(|l| l == "Selected.") || line == "timelimit off";
            assert!(selected || before != after, "slot {index} of {page:?} `{line}` changed nothing: {reply}");
        }
    }
}

/// The More... page's choices, then a round: two cards to win, the round ending when two teams have won.
#[test]
fn win_condition_and_end_when_chosen_on_the_more_page_rule_the_round() {
    let (mut session, mut host) = lobby(None);
    // Slot 19: two cards. Slot 16: two teams win.
    click_slot(&mut session, &mut host, &Page::Goal, 19);
    click_slot(&mut session, &mut host, &Page::Goal, 16);
    // Slot 25: do nothing on a stalemate. With "end game" the original ends here too: once Red leaves the first card,
    // Blue alone cannot make up the two teams the end rule needs (`ScoreService.isStalemate`, `requiredTeams`).
    click_slot(&mut session, &mut host, &Page::Goal, 25);
    start(&mut session, &mut host);
    ticks(&mut session, &mut host, 5);
    find_row(&mut session, &mut host, ALICE);
    ticks(&mut session, &mut host, 5);
    find_row(&mut session, &mut host, ALICE);
    assert!(playing(&mut session, &mut host), "one team of two has won both cards");
    ticks(&mut session, &mut host, 5);
    find_row(&mut session, &mut host, BOB);
    ticks(&mut session, &mut host, 5);
    find_row(&mut session, &mut host, BOB);
    assert!(!playing(&mut session, &mut host), "the second team's two cards end the round");
}
