//! What the client shows in each mode, end to end: server `Session` -> payload bytes -> `BingoClient` -> draw commands.
//! Expected values come from the original's `CardViewService`, `ClientCardBufferRenderer`, `GameStatusController`,
//! `BingoMapController` and `ScoreboardController`.
use std::collections::HashMap;

use horizon_bingo::card_draw::{draw_card, CardView, Draw, ItemNames, TeamColors, TILE_ACHIEVED, TILE_FLASHING};
use horizon_bingo::client::BingoClient;
use horizon_bingo::screen_end::status_lines;
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::sidebar::english_lines;
use horizon_bingo::server::types::Player;
use horizon_bingo::state::{ClientCard, TeamKey};
use horizon_bingo::text_plain::flatten;
use horizon_bingo::update_settings::PlayerSettings;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;
const NS: &str = "yet-another-minecraft-bingo";

#[derive(Default)]
struct Host {
    online: Vec<Player>,
    sent: Vec<(u128, String, Vec<u8>)>,
    commands: Vec<String>,
    bars: Vec<(u128, String, f32, bool)>,
    ids: std::cell::RefCell<Vec<String>>,
}

impl ServerHost for Host {
    fn send(&mut self, player: u128, path: &str, payload: Vec<u8>) {
        self.sent.push((player, path.to_string(), payload));
    }
    fn tell(&mut self, _player: u128, _line: &str) {}
    fn broadcast(&mut self, _line: &str) {}
    fn players(&self) -> Vec<Player> {
        self.online.clone()
    }
    fn item_numeric_id(&self, item: &str) -> Option<i32> {
        let mut ids = self.ids.borrow_mut();
        let at = ids.iter().position(|known| known == item).unwrap_or_else(|| {
            ids.push(item.to_string());
            ids.len() - 1
        });
        Some(at as i32 + 1)
    }
    fn command(&mut self, line: &str) {
        self.commands.push(line.to_string());
    }
    fn boss_bar(&mut self, player: u128, _id: &str, title: &str, progress: f32, visible: bool) {
        self.bars.push((player, title.to_string(), progress, visible));
    }
}

struct Items<'a>(&'a Host);

impl ItemNames for Items<'_> {
    fn item_name(&self, id: i32) -> Option<String> {
        self.0.ids.borrow().get(id as usize - 1).cloned()
    }
}

/// A game on the server with one client per player: every packet goes to that player's client as bytes.
struct World {
    host: Host,
    session: Session,
    clients: HashMap<u128, BingoClient>,
}

impl World {
    /// Three players with the card HUD (their clients sent `update_settings`). `teams` join before `commands` run.
    fn lobby(teams: &[(u128, &str)], commands: &[&str]) -> World {
        let mut host = Host::default();
        let options = SessionOptions {
            seed: 7,
            game: GameOptions { countdown_secs: 0, time_limit_secs: None },
            ready: ReadyOptions::default(),
            spread: None,
            ..SessionOptions::default()
        };
        let mut session = Session::new(options);
        let mut clients = HashMap::new();
        for (uuid, name) in [(ALICE, "Alice"), (BOB, "Bob"), (CAROL, "Carol")] {
            let player = Player { uuid, name: name.to_string() };
            host.online.push(player.clone());
            session.on_join(&mut host, &player);
            let settings = PlayerSettings::default();
            let payload = horizon_bingo::buf::encode(|w| settings.write(w));
            session.on_packet(&mut host, uuid, "update_settings", &payload);
            clients.insert(uuid, BingoClient::new());
        }
        for &(uuid, team) in teams {
            let answer = session.command(&mut host, Some(uuid), &format!("join {team}"));
            assert!(answer.starts_with("Moved player"), "{answer}");
        }
        for line in commands {
            session.command(&mut host, Some(ALICE), line);
        }
        let mut world = World { host, session, clients };
        world.deliver();
        world
    }

    /// A running game: the players on no team are spectators.
    fn playing(teams: &[(u128, &str)], commands: &[&str]) -> World {
        let mut world = World::lobby(teams, commands);
        let answer = world.session.command(&mut world.host, Some(ALICE), "start ignore_warnings");
        assert!(answer.starts_with("Starting"), "{answer}");
        world.ticks(1);
        assert!(world.session.command(&mut world.host, None, "status").contains("Playing"));
        world
    }

    fn deliver(&mut self) {
        for (player, path, payload) in std::mem::take(&mut self.host.sent) {
            let client = self.clients.get_mut(&player).unwrap();
            client.on_packet(&format!("{NS}:{path}"), &payload);
            assert!(client.errors.is_empty(), "{path}: {:?}", client.errors);
        }
    }

    fn ticks(&mut self, count: u32) {
        for _ in 0..count {
            self.session.tick(&mut self.host);
            self.deliver();
        }
    }

    fn hold(&mut self, player: u128, items: &[&str]) {
        let held = items.iter().map(|item| (item.to_string(), 1)).collect();
        self.session.on_inventory(&mut self.host, player, &held);
        self.deliver();
    }

    fn card(&self, player: u128, team: &str) -> &ClientCard {
        let key: TeamKey = Some(team.to_string());
        self.clients[&player].state.cards.get(&key).unwrap_or_else(|| panic!("{player} has no card of {team}"))
    }

    fn shown(&self, player: u128) -> Vec<TeamKey> {
        self.clients[&player].state.cards.keys().cloned().collect()
    }

    fn title(&self, player: u128, team: &str) -> String {
        flatten(self.card(player, team).display.team_name.as_ref().unwrap(), &|_| None)
    }

    /// The item of every square, as the server sent it to a player who sees them all.
    fn items(&self, player: u128, team: &str) -> Vec<String> {
        self.card(player, team).tiles.iter().map(|tile| tile.id.clone().expect("a shown square")).collect()
    }

    /// The draw commands of a card, `now_ms` milliseconds into the blink clock.
    fn draw(&self, player: u128, team: &str, now_ms: u64) -> Vec<Draw> {
        let items = Items(&self.host);
        let outline = |_: &str| 0xff12_3456;
        draw_card(&CardView {
            card: self.card(player, team),
            colors: &TeamColors::default(),
            now_ms,
            show_outlines: true,
            team_outline: &outline,
            items: &items,
            images: None,
            team_name: None,
            is_gui: false,
        })
    }
}

fn has_sprite(draws: &[Draw], sprite: &str, square: usize) -> bool {
    // A 20 x 20 frame sits one pixel outside its tile, a 16 x 16 picture one pixel inside it.
    let (x, y) = ((12 + 20 * (square % 5)) as f32, (22 + 20 * (square / 5)) as f32);
    draws.iter().any(|draw| {
        matches!(draw, Draw::Sprite { name, x: sx, y: sy, .. } if name == sprite && (*sx - x).abs() <= 1.0 && (*sy - y).abs() <= 1.0)
    })
}

fn has_fill(draws: &[Draw], argb: u32, square: usize) -> bool {
    let (x, y) = ((12 + 20 * (square % 5)) as i32, (22 + 20 * (square / 5)) as i32);
    draws.iter().any(|draw| matches!(draw, Draw::Fill { x: fx, y: fy, w: 18, h: 18, argb: c } if *fx == x && *fy == y && *c == argb))
}

fn has_outline(draws: &[Draw], square: usize) -> bool {
    let (x, y) = ((12 + 20 * (square % 5)) as i32, (22 + 20 * (square / 5)) as i32);
    draws.iter().any(|draw| matches!(draw, Draw::Fill { x: fx, y: fy, argb: 0xff12_3456, .. } if (*fx - x).abs() <= 1 && (*fy - y).abs() <= 1))
}

const TWO: [(u128, &str); 2] = [(ALICE, "red"), (BOB, "blue")];

#[test]
fn lockout_locks_the_square_on_the_other_teams_card() {
    let mut world = World::playing(&TWO, &["mode lockout"]);
    let first = world.items(ALICE, "bingo_red")[0].clone();
    world.hold(ALICE, &[&first]);

    let theirs = &world.card(BOB, "bingo_blue").tiles[0];
    assert!(theirs.is_locked, "`isLockoutMode && hasAnyAchieved() && !hasTeamAchieved(team)`");
    assert!(has_sprite(&world.draw(BOB, "bingo_blue", 600), "bingo/image_frame_locked", 0));
    assert!(!world.card(ALICE, "bingo_red").tiles[0].is_locked, "the team that has it is not locked out");
    assert!(!world.card(BOB, "bingo_blue").tiles[1].is_locked);
}

#[test]
fn standard_shows_the_other_teams_outline_and_no_lock() {
    let mut world = World::playing(&TWO, &[]);
    let first = world.items(ALICE, "bingo_red")[0].clone();
    world.hold(ALICE, &[&first]);

    let theirs = &world.card(BOB, "bingo_blue").tiles[0];
    assert!(!theirs.is_locked);
    assert_eq!(theirs.team_keys, ["bingo_red"]);
    assert!(has_outline(&world.draw(BOB, "bingo_blue", 600), 0));
    let own = &world.card(ALICE, "bingo_red").tiles[0];
    assert!(own.image.is_achieved && own.team_keys.is_empty(), "the viewing team is left out of its own outlines");
}

#[test]
fn a_scored_tile_flashes_for_four_seconds_then_shows_achieved() {
    let mut world = World::playing(&TWO, &[]);
    let first = world.items(ALICE, "bingo_red")[0].clone();
    world.hold(ALICE, &[&first]);
    assert!(world.card(ALICE, "bingo_red").tiles[0].is_flashing);
    // `shouldRenderFlashing`: on in the even half seconds.
    assert!(has_fill(&world.draw(ALICE, "bingo_red", 0), TILE_FLASHING, 0));
    assert!(has_fill(&world.draw(ALICE, "bingo_red", 500), TILE_ACHIEVED, 0));

    world.ticks(79);
    assert!(world.card(ALICE, "bingo_red").tiles[0].is_flashing, "still under 4 seconds");
    world.ticks(1);
    assert!(!world.card(ALICE, "bingo_red").tiles[0].is_flashing, "FLASHING_DURATION is over");
    assert!(has_fill(&world.draw(ALICE, "bingo_red", 0), TILE_ACHIEVED, 0));
}

#[test]
fn hidden_items_draws_the_hidden_picture_until_the_square_is_seen() {
    let plain = World::playing(&TWO, &[]);
    let items = plain.items(ALICE, "bingo_red");
    let mut world = World::playing(&TWO, &["mode hidden_items on"]);
    for team_player in [(ALICE, "bingo_red"), (BOB, "bingo_blue")] {
        let draws = world.draw(team_player.0, team_player.1, 600);
        assert!((0..25).all(|square| has_sprite(&draws, "bingo/image_hidden", square)));
        assert!(!draws.iter().any(|draw| matches!(draw, Draw::Item { .. })), "no item is drawn");
    }
    world.hold(ALICE, &[&items[3]]);
    let draws = world.draw(ALICE, "bingo_red", 600);
    assert!(!has_sprite(&draws, "bingo/image_hidden", 3));
    assert!(draws.iter().any(|draw| matches!(draw, Draw::Item { name, .. } if *name == items[3])));
    assert!(world.card(BOB, "bingo_blue").tiles[3].is_hidden, "the other team has not seen it");
    assert!(has_outline(&world.draw(BOB, "bingo_blue", 600), 3), "`teamKeys` is not gated by `isHidden`");
}

#[test]
fn hidden_lockout_locks_a_hidden_square() {
    let items = World::playing(&TWO, &[]).items(ALICE, "bingo_red");
    let mut world = World::playing(&TWO, &["mode lockout", "mode hidden_items on"]);
    world.hold(ALICE, &[&items[0]]);
    let tile = &world.card(BOB, "bingo_blue").tiles[0];
    assert!(tile.is_hidden && tile.is_locked);
    let draws = world.draw(BOB, "bingo_blue", 600);
    assert!(has_sprite(&draws, "bingo/image_hidden", 0) && has_sprite(&draws, "bingo/image_frame_locked", 0));
}

#[test]
fn a_spectator_gets_every_card_with_its_tiles_and_their_updates() {
    let mut world = World::playing(&TWO, &[]);
    assert_eq!(world.shown(CAROL), [Some("bingo_red".to_string()), Some("bingo_blue".to_string())]);
    assert_eq!(world.card(CAROL, "bingo_red").tiles.len(), 25);
    // Several cards: a one-player team's card has the player's name (`getMapName(team, playerName = true)`).
    assert_eq!(world.title(CAROL, "bingo_red"), "Alice");
    assert_eq!(world.title(ALICE, "bingo_red"), "Red Team", "bingo.card.team_card_title");
    assert_eq!(world.shown(ALICE), [Some("bingo_red".to_string())], "a playing team sees only its own card");

    let first = world.items(CAROL, "bingo_red")[0].clone();
    world.hold(ALICE, &[&first]);
    assert!(world.card(CAROL, "bingo_red").tiles[0].image.is_achieved);
    assert_eq!(world.card(CAROL, "bingo_blue").tiles[0].team_keys, ["bingo_red"]);
}

#[test]
fn after_the_game_everyone_sees_every_card_unhidden_without_outlines() {
    let items = World::playing(&TWO, &[]).items(ALICE, "bingo_red");
    let mut world = World::playing(&TWO, &["mode hidden_items on"]);
    world.hold(ALICE, &[&items[0]]);
    world.session.command(&mut world.host, None, "end");
    world.deliver();

    for player in [ALICE, BOB, CAROL] {
        let cards = &world.clients[&player].state.game_over_cards;
        assert_eq!(cards.len(), 2, "the end screen of {player} has both cards");
        for (key, card) in cards.iter() {
            assert!(card.tiles.iter().all(|tile| !tile.is_hidden), "{key:?}: nothing is hidden in POSTGAME");
            assert!(card.tiles.iter().all(|tile| tile.team_keys.is_empty()), "{key:?}: no outlines in POSTGAME");
        }
    }
}

#[test]
fn the_game_opens_no_card_screen_by_itself() {
    // The original sends `open_card` only from `CardViewService.openCard` (`/bingo card` and the map item).
    let mut world = World::lobby(&TWO, &[]);
    world.session.command(&mut world.host, Some(ALICE), "start ignore_warnings");
    world.session.tick(&mut world.host);
    assert!(!world.host.sent.iter().any(|(_, path, _)| path == "open_card"));
}

/// The lines the card screen's status widget shows (`MessageHistoryWidget.resize`).
fn status(world: &World, player: u128) -> Vec<String> {
    status_lines(world.clients[&player].state.game_status.as_ref(), &|_| None)
        .iter()
        .map(|line| line.runs.iter().map(|run| run.text.as_str()).collect())
        .collect()
}

#[test]
fn the_card_screens_time_and_the_boss_bar_run_down_with_a_time_limit() {
    let mut world = World::lobby(&TWO, &["timelimit 30", "prefs bossbar on"]);
    world.session.on_join(&mut world.host, &Player { uuid: CAROL, name: "Carol".to_string() });
    world.deliver();
    // Before play: the whole limit, and `Waiting to start...` since there is no time in game.
    assert_eq!(status(&world, CAROL), ["Time left: 30m 00s", "Waiting to start..."]);
    world.session.command(&mut world.host, Some(ALICE), "start ignore_warnings");
    world.ticks(1);
    // 30 minutes less 2 seconds.
    world.ticks(40);
    assert_eq!(status(&world, ALICE), ["Time left: 29m 58s"]);
    // The timer packet floors the time left: one tick past the second it is 1797.
    assert_eq!(world.clients[&ALICE].state.timer_seconds, Some(1797));
    let (_, title, progress, visible) = world.host.bars.iter().rev().find(|bar| bar.0 == ALICE).unwrap().clone();
    assert!(visible && title.starts_with("Time Remaining: 29m 5") && title.contains(" or 1 line"), "{title}");
    assert!(progress > 0.998 && progress < 1.0, "{progress}");
}

#[test]
fn without_a_time_limit_the_time_counts_up_and_the_bar_says_there_is_none() {
    // The bar is off by default (`PlayerSettings.bossbar = false`).
    let mut world = World::playing(&TWO, &[]);
    world.ticks(20);
    assert!(world.host.bars.is_empty());
    world.session.command(&mut world.host, Some(ALICE), "prefs bossbar on");
    world.ticks(40);
    assert_eq!(status(&world, ALICE), ["Time: 00m 03s"]);
    assert_eq!(world.clients[&ALICE].state.timer_seconds, None);
    let (_, title, progress, _) = world.host.bars.iter().rev().find(|bar| bar.0 == ALICE).unwrap().clone();
    assert_eq!(title, "Time Remaining: (No Time Limit) or 1 line");
    assert_eq!(progress, 0.0);
}

#[test]
fn the_lobby_shows_the_team_card_or_the_preview_card_and_follows_the_options() {
    let mut world = World::lobby(&TWO, &[]);
    world.ticks(10);
    assert_eq!(world.shown(ALICE), [Some("bingo_red".to_string())]);
    assert_eq!(world.title(ALICE, "bingo_red"), "Red Team");
    assert_eq!(world.shown(CAROL), [None], "a player on no team sees the preview card");
    let preview = &world.clients[&CAROL].state.cards[&None];
    assert_eq!(flatten(preview.display.team_name.as_ref().unwrap(), &|_| None), "Preview Card");
    let seen: Vec<_> = preview.tiles.iter().map(|tile| tile.id.clone()).collect();
    assert_eq!(seen.len(), 25);

    // Nothing is sent again while nothing changes.
    world.session.tick(&mut world.host);
    for _ in 0..20 {
        world.session.tick(&mut world.host);
    }
    assert!(!world.host.sent.iter().any(|(_, path, _)| path == "display_cards" || path == "update_card_tiles"));
    world.deliver();

    // `onChangeOptions`: hidden items hides the lobby's card.
    world.session.command(&mut world.host, Some(ALICE), "mode hidden_items on");
    world.ticks(10);
    assert!(world.card(ALICE, "bingo_red").tiles.iter().all(|tile| tile.is_hidden));

    // The round starts with the very card the lobby showed.
    world.session.command(&mut world.host, Some(ALICE), "mode hidden_items off");
    world.ticks(10);
    let lobby = world.items(ALICE, "bingo_red");
    assert_eq!(lobby.iter().cloned().map(Some).collect::<Vec<_>>(), seen);
    world.session.command(&mut world.host, Some(ALICE), "start ignore_warnings");
    world.ticks(1);
    assert_eq!(world.items(ALICE, "bingo_red"), lobby);
}

#[test]
fn after_a_reset_the_old_games_cards_leave_the_hud() {
    let mut world = World::playing(&TWO, &[]);
    assert_eq!(world.shown(CAROL).len(), 2);
    world.session.command(&mut world.host, None, "reset");
    world.ticks(10);
    assert_eq!(world.shown(CAROL), [None], "only the new preview card");
}

#[test]
fn replaced_goals_blink_in_on_the_card() {
    let mut world = World::playing(&TWO, &["playto replace_goals", "goal items 3"]);
    let first = world.items(ALICE, "bingo_red")[0].clone();
    world.hold(ALICE, &[&first]);
    let tile = &world.card(ALICE, "bingo_red").tiles[0];
    assert_ne!(tile.id.as_deref(), Some(first.as_str()), "the scored goal is replaced");
    // `shouldRenderReplacing`: the changed tile is left out of the card for the first half second.
    let now = world.clients[&ALICE].state.now();
    let item_at_first = |draws: &[Draw]| draws.iter().any(|draw| matches!(draw, Draw::Item { x, y, .. } if *x == 13.0 && *y == 23.0));
    assert!(!item_at_first(&world.draw(ALICE, "bingo_red", now)));
    assert!(item_at_first(&world.draw(ALICE, "bingo_red", now + 500)));
}

#[test]
fn objective_squares_are_hidden_and_locked_like_items() {
    // `objectives on` puts advancement and challenge squares on the card; `getTileState` treats them as any other.
    let rules = ["objectives on", "mode hidden_items on", "mode lockout"];
    let world = World::playing(&TWO, &rules);
    let card = world.card(ALICE, "bingo_red");
    assert_eq!(card.tiles.len(), 25);
    assert!(card.tiles.iter().all(|tile| tile.is_hidden && tile.id.is_none() && tile.name.is_none() && tile.image.item.is_none()));
}

/// The sidebar's English lines as the session would show them now.
fn sidebar(world: &World) -> Vec<String> {
    english_lines(&world.session.sidebar_rows(&world.host.online).expect("the sidebar is on"))
}

/// `formatGameModeIcons` and `formatFeaturesIcons`, for every combination the lobby's commands can set.
#[test]
fn the_sidebars_mode_and_features_lines_for_every_combination() {
    for (mode, mode_icon) in [("standard", ""), ("lockout", "\u{1F512}"), ("inventory", "\u{1F392}")] {
        for bits in 0..8u8 {
            let (hidden, consume, replace) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
            // `OptionsService`: consume items and inventory mode turn each other off.
            if consume && mode == "inventory" {
                continue;
            }
            let on = |value: bool| if value { "on" } else { "off" };
            let commands = [
                format!("mode {mode}"),
                format!("mode hidden_items {}", on(hidden)),
                format!("mode consume_items {}", on(consume)),
                format!("playto {}", if replace { "replace_goals" } else { "1" }),
            ];
            let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
            let mut icons = vec![mode_icon];
            icons.extend(hidden.then_some("\u{2753}"));
            icons.extend(consume.then_some("\u{2B1A}"));
            icons.extend(replace.then_some("\u{2612}"));
            icons.retain(|icon| !icon.is_empty());
            let expected = if icons.is_empty() { "Standard".to_string() } else { icons.join(" ") };
            for world in [World::lobby(&TWO, &commands), World::playing(&TWO, &commands)] {
                assert_eq!(sidebar(&world)[0], format!("Mode: {expected}"), "{commands:?}");
            }
        }
    }
    let names = ["elytra", "nightvision", "keepinventory", "pvp"];
    let icons = ["\u{1F987}", "\u{1F441}", "\u{1F392}", "\u{1F5E1}"];
    for bits in 0..16u8 {
        let commands: Vec<String> =
            names.iter().enumerate().map(|(i, name)| format!("{name} {}", if bits & (1 << i) != 0 { "on" } else { "off" })).collect();
        let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
        let shown: Vec<&str> = (0..4).filter(|i| bits & (1 << i) != 0).map(|i| icons[i]).collect();
        let expected = if shown.is_empty() { "None".to_string() } else { shown.join(" ") };
        assert_eq!(sidebar(&World::lobby(&TWO, &commands))[1], format!("Features: {expected}"), "{commands:?}");
    }
}

#[test]
fn the_sidebars_time_line_with_and_without_a_limit() {
    let mut limited = World::lobby(&TWO, &["timelimit 30"]);
    assert_eq!(sidebar(&limited)[3], "Time left: 30m 00s");
    limited.session.command(&mut limited.host, Some(ALICE), "start ignore_warnings");
    limited.ticks(1);
    limited.ticks(40);
    // One tick past two seconds: 29 minutes 57.95 seconds are left, shown without the fraction.
    assert_eq!(sidebar(&limited)[3], "Time left: 29m 57s");
    let mut open = World::playing(&TWO, &[]);
    open.ticks(60);
    assert_eq!(sidebar(&open)[3], "Time: 00m 03s");
}
