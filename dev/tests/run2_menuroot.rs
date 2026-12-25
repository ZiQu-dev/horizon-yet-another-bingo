//! The lobby's root panel played as a player plays it: a right click on a tile's place on the wall
//! (`lobby_scene::click_at`), the outcome the adapter works out from it (`panel_command` or the tile's chest slot, both
//! through the menu's operator gate), the command run by the session, the rules after it and the next game. Expected
//! values are the original's (`menu/MenuPage.kt` and the files it registers).
use std::collections::HashMap;

use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::lobby_scene::{self, Click, PanelState, Tile};
use horizon_bingo::server::menu::{self, Outcome, Page, View};
use horizon_bingo::server::options::Goal;
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::texts::Line;
use horizon_bingo::server::types::Player;
use horizon_bingo::server::world_reset::{Mode, ResetRefusal, WorldPort};
use serde_json::Value;

const ALICE: u128 = 1;
const BOB: u128 = 2;

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    commands: Vec<String>,
    titles: Vec<(u128, String)>,
    files: HashMap<String, String>,
    now: i64,
    /// The server has the lobby flow, so a start waits for the world reset (which never ends here).
    lobby_flow: bool,
}

impl ServerHost for FakeHost {
    fn send(&mut self, _player: u128, _path: &str, _payload: Vec<u8>) {}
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
    fn title(&mut self, player: u128, title: &Line, _subtitle: &Line) {
        self.titles.push((player, title.render()));
    }
    fn read_file(&mut self, name: &str) -> Option<String> {
        self.files.get(name).cloned()
    }
    fn write_file(&mut self, name: &str, content: &str) {
        self.files.insert(name.to_string(), content.to_string());
    }
    fn append_line(&mut self, name: &str, line: &str) {
        let file = self.files.entry(name.to_string()).or_default();
        file.push_str(line);
        file.push('\n');
    }
    fn now_ms(&self) -> i64 {
        self.now
    }
    fn world_port(&mut self) -> Option<&mut dyn WorldPort> {
        if self.lobby_flow { Some(self) } else { None }
    }
}

impl WorldPort for FakeHost {
    fn lobby_is_open(&mut self) -> bool {
        true
    }
    fn vanilla_players(&self) -> Vec<u128> {
        Vec::new()
    }
    fn reset_vanilla(&mut self, _seed: u64) -> Result<(), ResetRefusal> {
        Ok(())
    }
    fn teleport_all_to_lobby(&mut self) -> bool {
        true
    }
    fn teleport_to_lobby(&mut self, _player: u128) -> bool {
        true
    }
    fn teleport_all_to_staging(&mut self) -> bool {
        true
    }
    fn overworld_spawn_known(&self) -> bool {
        false
    }
    fn teleport_all_to_overworld_spawn(&mut self) -> bool {
        false
    }
    fn online_players(&self) -> Vec<u128> {
        self.online.iter().map(|p| p.uuid).collect()
    }
    fn player_mode(&self, _player: u128) -> Option<Mode> {
        None
    }
    fn set_player_mode(&mut self, _player: u128, _mode: Mode) -> bool {
        true
    }
    fn player_away_from_overworld_spawn(&self, _blocks: f64) -> bool {
        false
    }
}

/// A lobby with its players, each already joined to the server.
struct World {
    host: FakeHost,
    session: Session,
}

/// What a click led to, as the clicker sees it.
#[derive(Debug, PartialEq)]
enum Seen {
    /// Nothing happened.
    Nothing,
    /// A refusal told to the clicker.
    Told(String),
    /// A chest page opened (a page link, a prompt or the start's warnings).
    Page(Page),
    /// The command that ran and the reply it gave.
    Ran(String, String),
}

impl World {
    fn new(players: &[(u128, &str)]) -> Self {
        Self::with_ready(players, ReadyOptions::default())
    }

    fn with_ready(players: &[(u128, &str)], ready: ReadyOptions) -> Self {
        let options = SessionOptions {
            seed: 7,
            game: GameOptions { countdown_secs: 0, time_limit_secs: None },
            ready,
            spread: None,
            ..SessionOptions::default()
        };
        let mut world = World { host: FakeHost::default(), session: Session::new(options) };
        for &(uuid, name) in players {
            world.add(uuid, name);
        }
        world
    }

    fn add(&mut self, uuid: u128, name: &str) {
        let player = Player { uuid, name: name.to_string() };
        self.host.online.push(player.clone());
        self.session.on_join(&mut self.host, &player);
    }

    fn panel(&self) -> PanelState {
        self.session.panel_state(self.host.online.len(), 20)
    }

    /// A right click in the middle of `tile`, on the wall behind it, as the adapter handles it.
    fn click(&mut self, who: u128, operator: bool, tile: Tile) -> Seen {
        self.click_sneaking(who, operator, tile, false)
    }

    fn click_sneaking(&mut self, who: u128, operator: bool, tile: Tile, sneaking: bool) -> Seen {
        let (_, [x0, y0, x1, y1]) = lobby_scene::TILES.iter().find(|(t, _)| *t == tile).unwrap();
        let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let pos = [x.floor() as i32, y.floor() as i32, -6];
        let click = lobby_scene::click_at(pos, [x, y, -5.0]).expect("the panel's wall");
        let state = self.panel();
        let rules = self.session.rules().clone();
        let view = View { rules: &rules, pregame: self.session.is_pregame(), operator };
        let outcome = match click {
            Click::Nothing => Outcome::Nothing,
            Click::Join(team) => Outcome::Run(format!("join {team}")),
            Click::Open(page) => return Seen::Page(match page {
                lobby_scene::PanelPage::Features => Page::Features,
                lobby_scene::PanelPage::Goal => Page::Goal,
                lobby_scene::PanelPage::Items => Page::Items,
            }),
            Click::Panel(action) => match lobby_scene::panel_command(action, &state) {
                Some(line) => menu::gate_command(line, &view),
                None => Outcome::Nothing,
            },
            slot => {
                let slot = lobby_scene::root_slot(slot).expect("a slot tile");
                menu::click(&Page::Root, slot, &view)
            }
        };
        let outcome = match outcome {
            Outcome::Run(line) => Outcome::Run(lobby_scene::sneaking_line(line, sneaking)),
            other => other,
        };
        self.carry_out(who, outcome)
    }

    fn carry_out(&mut self, who: u128, outcome: Outcome) -> Seen {
        match outcome {
            Outcome::Nothing | Outcome::Close => Seen::Nothing,
            Outcome::Tell(text) => Seen::Told(text),
            Outcome::Show(page) => Seen::Page(page),
            Outcome::Commit { line, .. } => {
                let reply = self.session.button_command(&mut self.host, who, &line);
                Seen::Ran(line, reply)
            }
            Outcome::Run(line) => {
                let reply = self.session.button_command(&mut self.host, who, &line);
                if menu::start_refused(&line, &reply) {
                    Seen::Page(Page::Warnings(reply))
                } else {
                    Seen::Ran(line, reply)
                }
            }
        }
    }

    /// A click on a slot of an open chest page.
    fn chest(&mut self, who: u128, operator: bool, page: &Page, slot: usize) -> Seen {
        let rules = self.session.rules().clone();
        let view = View { rules: &rules, pregame: self.session.is_pregame(), operator };
        let outcome = menu::click(page, slot, &view);
        self.carry_out(who, outcome)
    }

    fn command(&mut self, who: u128, line: &str) -> String {
        self.session.command(&mut self.host, Some(who), line)
    }

    fn tick(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.session.tick(&mut self.host);
        }
    }

    fn playing(&self) -> bool {
        !self.session.is_pregame() && !self.session.is_postgame()
    }

    /// The game in progress, as saved.
    fn game(&self) -> Value {
        serde_json::from_str(&self.session.snapshot_json()).unwrap()
    }

    /// How many squares of each tier (S A B C D) the card of the game in progress has.
    fn card_tiers(&self) -> [usize; 5] {
        let text = self.game()["card"].to_string();
        ["S", "A", "B", "C", "D"].map(|tier| text.matches(&format!("\"tier\":\"{tier}\"")).count())
    }

    fn card_items(&self) -> String {
        self.game()["card"].to_string()
    }

    /// The displays of one tile as they are summoned now.
    fn tile_text(&self, tile: Tile) -> String {
        let tag = format!("\"{}\"", lobby_scene::tile_tag(tile));
        lobby_scene::summon_commands(&self.panel()).into_iter().filter(|c| c.contains(&tag)).collect::<Vec<_>>().join("\n")
    }
}

/// Starts from the panel with Alice alone (the original gives a lone player a team) and gives back the world in play.
fn start(world: &mut World) {
    let seen = world.click(ALICE, true, Tile::Start);
    assert!(matches!(seen, Seen::Ran(..)), "{seen:?}");
    world.tick(1);
    assert!(world.playing());
}

#[test]
fn the_best_time_tile_shows_the_fastest_game_of_these_rules() {
    let mut world = World::new(&[(ALICE, "Alice")]);
    assert!(world.tile_text(Tile::BestTime).contains("bingo.stats.best_time.not_set"));
    start(&mut world);
    // 65 seconds of play, then the first row is found.
    world.tick(65 * 20);
    let card = world.game()["card"].clone();
    let held: HashMap<String, u32> = card.as_array().or_else(|| card["squares"].as_array()).unwrap()[..5]
        .iter()
        .map(|square| (square["item"].as_str().unwrap().to_string(), 1))
        .collect();
    world.session.on_inventory(&mut world.host, ALICE, &held);
    world.tick(2);
    assert!(world.session.is_postgame());
    world.command(ALICE, "reset");
    world.tick(1);
    let best = world.panel().best_time_ms.expect("the finished game is the best time");
    assert!((65_000..66_000).contains(&best), "{best}");
    assert!(world.tile_text(Tile::BestTime).contains("text:\"1:05\""), "{}", world.tile_text(Tile::BestTime));
    // Other rules have no time yet.
    world.click(ALICE, true, Tile::GoalMore);
    assert_eq!(world.panel().best_time_ms, None);
    assert!(world.tile_text(Tile::BestTime).contains("bingo.stats.best_time.not_set"));
}

#[test]
fn the_shuffle_tile_is_gone_and_does_nothing_while_auto_shuffle_is_on() {
    let mut world = World::new(&[(ALICE, "Alice"), (BOB, "Bob")]);
    assert!(world.tile_text(Tile::Shuffle).contains("Shuffle!"));
    // Off: the tile shuffles the two players over the three teams of the rules.
    assert!(matches!(world.click(ALICE, true, Tile::Shuffle), Seen::Ran(line, _) if line == "shuffleteams 3"));
    let before = world.panel();
    assert!(matches!(world.click(ALICE, true, Tile::AutoShuffle), Seen::Ran(line, _) if line == "autoshuffle on"));
    assert!(world.session.rules().team_auto_shuffle);
    // The tile is made again: air, no label.
    let refresh = lobby_scene::refresh_commands(&before, &world.panel()).join("\n");
    assert!(refresh.contains(&lobby_scene::tile_tag(Tile::Shuffle)));
    assert!(world.tile_text(Tile::Shuffle).contains("minecraft:air"));
    assert!(!world.tile_text(Tile::Shuffle).contains("Shuffle!"));
    assert_eq!(world.click(ALICE, true, Tile::Shuffle), Seen::Nothing);
    // Off again: the button is back.
    world.click(ALICE, true, Tile::AutoShuffle);
    assert!(world.tile_text(Tile::Shuffle).contains("Shuffle!"));
}

#[test]
fn auto_shuffle_and_the_team_count_make_the_teams_of_the_next_game() {
    let mut world = World::new(&[(ALICE, "Alice"), (BOB, "Bob")]);
    // Three teams by default; one fewer is two, and the count stops at one.
    assert!(matches!(world.click(ALICE, true, Tile::TeamsFewer), Seen::Ran(line, _) if line == "teams 2"));
    assert!(world.tile_text(Tile::Teams).contains("bingo.game.team_count_2"));
    world.click(ALICE, true, Tile::TeamsFewer);
    assert_eq!(world.panel().teams, 1);
    assert_eq!(world.click(ALICE, true, Tile::TeamsFewer), Seen::Nothing);
    world.click(ALICE, true, Tile::TeamsMore);
    assert_eq!(world.panel().teams, 2);
    for _ in 0..10 {
        world.click(ALICE, true, Tile::TeamsMore);
    }
    assert_eq!(world.panel().teams, 8);
    for _ in 0..6 {
        world.click(ALICE, true, Tile::TeamsFewer);
    }
    world.click(ALICE, true, Tile::AutoShuffle);
    // Nobody picked a team: the auto shuffle gives each one at the start, on two different teams.
    start(&mut world);
    let members = world.game()["members"].as_array().unwrap().clone();
    assert_eq!(members.len(), 2, "{members:?}");
    assert_ne!(members[0]["team"], members[1]["team"]);
}

#[test]
fn the_shuffle_tile_puts_players_on_the_count_of_teams() {
    let mut world = World::new(&[(ALICE, "Alice"), (BOB, "Bob")]);
    world.click(ALICE, true, Tile::TeamsFewer);
    world.click(ALICE, true, Tile::TeamsFewer);
    world.click(ALICE, true, Tile::Shuffle);
    start(&mut world);
    let members = world.game()["members"].as_array().unwrap().clone();
    assert_eq!(members.len(), 2);
    assert_eq!(members[0]["team"], members[1]["team"], "one team: both on it");
}

#[test]
fn each_difficulty_tile_gives_the_next_card_the_originals_tier_counts() {
    // `TierLabel.DIFFICULTY_PRESETS`, S A B C D; the panel shows the first four.
    let presets = [
        (Tile::Difficulty(1), "medium", [0, 0, 3, 10, 12]),
        (Tile::Difficulty(2), "hard", [0, 1, 5, 10, 9]),
        (Tile::Difficulty(3), "extreme", [0, 5, 7, 7, 6]),
        (Tile::Difficulty(0), "easy", [0, 0, 0, 9, 16]),
    ];
    let mut world = World::new(&[(ALICE, "Alice")]);
    for (index, (tile, name, tiers)) in presets.into_iter().enumerate() {
        if index == 3 {
            // Easy is the default: leave it first, so the click is a change.
            world.click(ALICE, true, Tile::Difficulty(2));
        }
        let before = world.panel();
        let seen = world.click(ALICE, true, tile);
        assert!(matches!(&seen, Seen::Ran(line, _) if *line == format!("difficulty {name}")), "{seen:?}");
        assert_eq!(world.session.rules().tier_counts, tiers);
        // Only the chosen tile is on (white with the filled diamond).
        for other in 0..4 {
            let on = world.tile_text(Tile::Difficulty(other)).contains("minecraft:white_concrete");
            assert_eq!(on, Tile::Difficulty(other) == tile, "{name}: tile {other}");
        }
        assert!(!lobby_scene::refresh_commands(&before, &world.panel()).is_empty());
        start(&mut world);
        assert_eq!(world.card_tiers(), tiers, "{name}");
        world.command(ALICE, "reset");
        world.tick(1);
    }
}

#[test]
fn reroll_changes_the_card_of_the_next_game_and_keeps_its_difficulty() {
    let card_after = |rerolls: usize| {
        let mut world = World::new(&[(ALICE, "Alice")]);
        world.click(ALICE, true, Tile::Difficulty(2));
        for _ in 0..rerolls {
            let seen = world.click(ALICE, true, Tile::Reroll);
            assert!(matches!(&seen, Seen::Ran(line, _) if line == "reroll"), "{seen:?}");
        }
        start(&mut world);
        assert_eq!(world.card_tiers(), [0, 1, 5, 10, 9]);
        world.card_items()
    };
    let plain = card_after(0);
    let once = card_after(1);
    assert_ne!(plain, once);
    assert_ne!(once, card_after(2));
}

/// Two players on two teams, one of them ready: the ready countdown runs.
fn ready_lobby() -> World {
    // A 20 s countdown (10 s once one of the two is ready): the default 600 s is 12 000 ticks a tile.
    let ready = ReadyOptions { timer_secs: 20, ..ReadyOptions::default() };
    let mut world = World::with_ready(&[(ALICE, "Alice"), (BOB, "Bob")], ready);
    world.command(ALICE, "join red");
    world.command(BOB, "join blue");
    world.command(ALICE, "ready");
    world
}

#[test]
fn a_rule_tile_resets_the_ready_countdown() {
    // `ReadyController`: `onChangeOptions { readyService.reset() }`, which every panel button emits.
    for tile in [Tile::GoalMore, Tile::GoalKind, Tile::Difficulty(1), Tile::AutoShuffle, Tile::TeamsMore, Tile::Reroll, Tile::Shuffle, Tile::TimeMore] {
        let mut world = ready_lobby();
        // Two seconds before the end of the 10 s, the tile is clicked.
        world.tick(8 * 20);
        assert!(world.session.is_pregame());
        let seen = world.click(ALICE, true, tile);
        assert!(matches!(seen, Seen::Ran(..)), "{tile:?}: {seen:?}");
        world.tick(4 * 20);
        assert!(world.session.is_pregame(), "{tile:?}: the old countdown went on and started the game");
    }
}

#[test]
fn reset_defaults_asks_first_and_resets_every_option_with_the_time_limit() {
    let mut world = World::new(&[(ALICE, "Alice")]);
    let fresh = world.panel();
    for tile in [Tile::GoalMore, Tile::Difficulty(2), Tile::AutoShuffle, Tile::TeamsMore, Tile::TimeMore] {
        world.click(ALICE, true, tile);
    }
    let changed = world.panel();
    // The tile only asks: nothing changes until the red button.
    assert_eq!(world.click(ALICE, true, Tile::ResetDefaults), Seen::Page(Page::ResetPrompt));
    assert_eq!(world.panel(), changed);
    let rules = world.session.rules().clone();
    let view = View { rules: &rules, pregame: true, operator: true };
    let page = menu::contents(&Page::ResetPrompt, &view);
    assert_eq!(page[menu::RESET_CONFIRM_SLOT].as_ref().unwrap().name, "Reset Defaults");
    assert_eq!(menu::click(&Page::ResetPrompt, menu::BACK_SLOT, &view), Outcome::Show(Page::Root));
    // Anyone else gets a refusal instead of the prompt.
    assert_eq!(world.click(ALICE, false, Tile::ResetDefaults), Seen::Told(menu::NOT_OPERATOR.to_string()));
    let seen = world.chest(ALICE, true, &Page::ResetPrompt, menu::RESET_CONFIRM_SLOT);
    assert!(matches!(&seen, Seen::Ran(line, _) if line == "defaults"), "{seen:?}");
    assert_eq!(world.panel(), fresh);
    assert_eq!(lobby_scene::refresh_commands(&changed, &fresh).is_empty(), false);
    start(&mut world);
    assert_eq!(world.card_tiers(), [0, 0, 0, 9, 16]);
    assert_eq!(world.game()["timeLimitSecs"], Value::Null);
}

#[test]
fn the_goal_tiles_step_switch_and_decide_when_the_next_game_is_won() {
    let mut world = World::new(&[(ALICE, "Alice")]);
    assert_eq!(world.click(ALICE, true, Tile::GoalFewer), Seen::Nothing);
    assert!(matches!(world.click(ALICE, true, Tile::GoalMore), Seen::Ran(line, _) if line == "goal lines 2"));
    assert!(world.tile_text(Tile::GoalValue).contains("bingo.game.line_count_2"));
    assert_eq!(world.click(ALICE, true, Tile::GoalValue), Seen::Nothing);
    for _ in 0..20 {
        world.click(ALICE, true, Tile::GoalMore);
    }
    assert_eq!(world.session.rules().goal, Goal::Lines(11));
    assert!(world.tile_text(Tile::GoalValue).contains("bingo.goal.full_card"));
    // The switch: a full card of lines is a full card of items, and back.
    world.click(ALICE, true, Tile::GoalKind);
    assert!(world.tile_text(Tile::GoalKind).contains("bingo.goal.items"));
    assert!(world.tile_text(Tile::GoalValue).contains("bingo.goal.full_card"));
    world.click(ALICE, true, Tile::GoalKind);
    assert_eq!(world.session.rules().goal, Goal::Lines(11));
    for _ in 0..9 {
        world.click(ALICE, true, Tile::GoalFewer);
    }
    world.click(ALICE, true, Tile::GoalKind);
    assert_eq!(world.session.rules().goal, Goal::Items(2));
    // A typed goal is held to a full card (`setGoal`).
    world.command(ALICE, "goal items 60");
    assert_eq!(world.session.rules().goal, Goal::Items(25));
    world.command(ALICE, "goal items 3");
    // The next game is won with the third item, not before.
    start(&mut world);
    let card = world.game()["card"].clone();
    let items: Vec<String> = card.as_array().or_else(|| card["squares"].as_array()).unwrap()[..3]
        .iter()
        .map(|square| square["item"].as_str().unwrap().to_string())
        .collect();
    let held: HashMap<String, u32> = items[..2].iter().map(|item| (item.clone(), 1)).collect();
    world.session.on_inventory(&mut world.host, ALICE, &held);
    world.tick(5);
    assert!(world.playing());
    let held: HashMap<String, u32> = items.iter().map(|item| (item.clone(), 1)).collect();
    world.session.on_inventory(&mut world.host, ALICE, &held);
    world.tick(5);
    assert!(world.session.is_postgame());
}

#[test]
fn with_replace_goals_the_goal_tiles_go_past_a_full_card() {
    let mut world = World::new(&[(ALICE, "Alice")]);
    world.command(ALICE, "playto replace_goals");
    world.command(ALICE, "goal items 25");
    assert!(world.tile_text(Tile::GoalValue).contains("bingo.game.item_count\""));
    world.click(ALICE, true, Tile::GoalMore);
    assert_eq!(world.session.rules().goal, Goal::Items(26));
    // Items to lines keeps at most 11, lines to items keeps the number (`registerCardGoal`).
    world.click(ALICE, true, Tile::GoalKind);
    assert_eq!(world.session.rules().goal, Goal::Lines(11));
    world.click(ALICE, true, Tile::GoalKind);
    assert_eq!(world.session.rules().goal, Goal::Items(11));
    world.command(ALICE, "goal lines 99");
    world.click(ALICE, true, Tile::GoalMore);
    world.click(ALICE, true, Tile::GoalMore);
    assert_eq!(world.session.rules().goal, Goal::Lines(100));
}

#[test]
fn start_warns_players_without_a_team_and_a_sneaking_click_lets_them_watch() {
    let mut world = World::new(&[(ALICE, "Alice"), (BOB, "Bob")]);
    world.command(ALICE, "join red");
    let seen = world.click(ALICE, true, Tile::Start);
    assert!(matches!(&seen, Seen::Page(Page::Warnings(text)) if text.contains("not on a team")), "{seen:?}");
    assert!(world.session.is_pregame());
    // Only the player without a team is told to join one, and not again within 2 s.
    assert_eq!(world.host.titles, vec![(BOB, "Join a team!".to_string())]);
    world.click(ALICE, true, Tile::Start);
    assert_eq!(world.host.titles.len(), 1);
    world.tick(40);
    world.click(ALICE, true, Tile::Start);
    assert_eq!(world.host.titles.len(), 2);
    let seen = world.click_sneaking(ALICE, true, Tile::Start, true);
    assert!(matches!(&seen, Seen::Ran(line, _) if line == "start allow_spectators"), "{seen:?}");
    world.tick(1);
    assert!(world.playing());
    assert!(world.host.commands.iter().any(|line| line == "gamemode spectator Bob"));
}

#[test]
fn start_with_lockout_and_a_lines_goal_warns_even_a_sneaking_click_until_start_anyway() {
    let mut world = World::new(&[(ALICE, "Alice"), (BOB, "Bob")]);
    world.command(ALICE, "join red");
    world.command(BOB, "join blue");
    world.click(ALICE, true, Tile::Mode(horizon_bingo::server::texts::PanelMode::Lockout));
    let seen = world.click_sneaking(ALICE, true, Tile::Start, true);
    let Seen::Page(warnings @ Page::Warnings(_)) = seen else { panic!("{seen:?}") };
    assert!(world.session.is_pregame());
    // The warnings page's button (slot 21) starts anyway.
    let seen = world.chest(ALICE, true, &warnings, 21);
    assert!(matches!(&seen, Seen::Ran(line, _) if line == "start ignore_warnings"), "{seen:?}");
    world.tick(1);
    assert!(world.playing());
}

#[test]
fn a_non_operator_changes_nothing_but_may_join_a_team_pad() {
    let mut world = World::new(&[(ALICE, "Alice"), (BOB, "Bob")]);
    let before = world.panel();
    let rules = world.session.rules().clone();
    for (tile, _) in lobby_scene::TILES {
        match world.click(BOB, false, tile) {
            // The page links open read-only pages; every other tile refuses or only shows.
            Seen::Page(Page::Features | Page::Goal | Page::Items) | Seen::Nothing => {}
            Seen::Told(text) => assert_eq!(text, menu::NOT_OPERATOR, "{tile:?}"),
            other => panic!("{tile:?}: {other:?}"),
        }
    }
    assert_eq!(world.panel(), before);
    assert_eq!(*world.session.rules(), rules);
    assert!(world.session.is_pregame());
    // Every pad, its block and the carpet above it, joins its team.
    for (team, [x, y, z]) in lobby_scene::PADS {
        for pos in [[x, y, z], [x, y + 1, z]] {
            assert_eq!(lobby_scene::click_at(pos, [0.0; 3]), Some(Click::Join(team)));
        }
        assert!(world.command(BOB, &format!("join {team}")).contains("Bob"));
        let saved = world.game();
        assert!(saved["members"].to_string().contains(team), "{team}: {saved}");
    }
}

#[test]
fn clicks_while_a_game_is_running_change_nothing() {
    let mut world = World::new(&[(ALICE, "Alice")]);
    start(&mut world);
    let before = world.panel();
    let rules = world.session.rules().clone();
    let card = world.card_items();
    for (tile, _) in lobby_scene::TILES {
        match world.click(ALICE, true, tile) {
            Seen::Page(Page::Features | Page::Goal | Page::Items) | Seen::Nothing => {}
            Seen::Told(text) => assert_eq!(text, menu::ROUND_STARTED, "{tile:?}"),
            other => panic!("{tile:?}: {other:?}"),
        }
    }
    world.tick(1);
    assert_eq!(world.panel(), before);
    assert_eq!(*world.session.rules(), rules);
    assert_eq!(world.card_items(), card);
    assert!(world.playing());
}

#[test]
fn the_players_tile_follows_joins_and_leaves() {
    let mut world = World::new(&[(ALICE, "Alice")]);
    let one = world.panel();
    assert!(world.tile_text(Tile::Players).contains("text:\"1 / 20\""));
    world.add(BOB, "Bob");
    assert!(world.tile_text(Tile::Players).contains("text:\"2 / 20\""));
    assert!(lobby_scene::refresh_commands(&one, &world.panel()).join("\n").contains(&lobby_scene::tile_tag(Tile::Players)));
    world.host.online.pop();
    world.session.on_leave(&mut world.host, BOB);
    assert_eq!(world.panel(), one);
}

#[test]
fn rules_and_card_are_fixed_while_a_start_waits_for_the_new_world() {
    let mut world = World::new(&[(ALICE, "Alice")]);
    world.host.lobby_flow = true;
    assert!(matches!(world.click(ALICE, true, Tile::Start), Seen::Ran(..)));
    // The original's STARTING state: the menu is gone.
    let rules = world.session.rules().clone();
    for tile in [Tile::Difficulty(2), Tile::GoalMore, Tile::Reroll, Tile::Shuffle] {
        assert_eq!(world.click(ALICE, true, tile), Seen::Told(menu::ROUND_STARTED.to_string()), "{tile:?}");
    }
    world.command(ALICE, "difficulty hard");
    assert_eq!(*world.session.rules(), rules);
}

#[test]
fn the_single_player_host_is_an_operator_without_cheats_and_a_dedicated_server_needs_one() {
    use horizon_bingo::server::commands::counts_as_operator;
    // `FallbackPermissionsApi`: `isSingleplayer || hasPermissionLevel(2)`. The engine reports level 0 for the
    // single-player host, cheats or not.
    assert!(counts_as_operator(true, Some(0)));
    assert!(counts_as_operator(true, None));
    assert!(!counts_as_operator(false, Some(0)));
    assert!(!counts_as_operator(false, Some(1)));
    assert!(!counts_as_operator(false, None));
    assert!(counts_as_operator(false, Some(2)));
    // So on a fresh single-player lobby the panel changes a rule and starts the game.
    let mut world = World::new(&[(ALICE, "Alice")]);
    let operator = counts_as_operator(true, Some(0));
    assert!(matches!(world.click(ALICE, operator, Tile::Difficulty(1)), Seen::Ran(..)));
    assert!(matches!(world.click(ALICE, operator, Tile::Start), Seen::Ran(..)));
    world.tick(1);
    assert!(world.playing());
}
