//! Lockout mode played end to end: the panel tile and the commands, two and three teams, what each player gets (tiles,
//! sound packets, chat), the win, and the stalemate with its three behaviours. Expected values come from the original's
//! `ObjectiveService.getPlayers`, `CardViewService.getTileState`, `ScoreUpdateService`, `ScoreService.isStalemate`,
//! `ScoredItemCheck`, `OptionsService.toggleCardMode` and `GameResumeService`.
use std::collections::HashMap;

use horizon_bingo::buf::decode;
use horizon_bingo::game_over::GameOverPacket;
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::lobby_scene::{self, Click, PanelState, Tile};
use horizon_bingo::server::options::Mode;
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::texts::PanelMode;
use horizon_bingo::server::types::Player;
use horizon_bingo::update_card_tiles::CardTilesPacket;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;
const DAVE: u128 = 4;

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    sent: Vec<(u128, String, Vec<u8>)>,
    broadcasts: Vec<String>,
    told: Vec<(u128, String)>,
    commands: Vec<String>,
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
}

impl FakeHost {
    fn clear(&mut self) {
        self.sent.clear();
        self.broadcasts.clear();
        self.told.clear();
        self.commands.clear();
    }

    fn count(&self, player: u128, path: &str) -> usize {
        self.sent.iter().filter(|(to, p, _)| *to == player && p == path).count()
    }

    /// The last card sent to the player.
    fn tiles(&self, player: u128) -> CardTilesPacket {
        let (_, _, payload) = self
            .sent
            .iter()
            .rev()
            .find(|(to, p, _)| *to == player && p == "update_card_tiles")
            .expect("a card was sent");
        decode(payload, CardTilesPacket::read).expect("update_card_tiles decodes")
    }

    fn heard(&self, player: u128) -> Vec<String> {
        let own = self.told.iter().filter(|(to, _)| *to == player).map(|(_, line)| line.clone());
        self.broadcasts.iter().cloned().chain(own).collect()
    }
}

struct Game {
    session: Session,
    host: FakeHost,
}

impl Game {
    /// A lobby with each `(player, name, team)`.
    fn lobby(players: &[(u128, &str, &str)]) -> Self {
        let mut session = Session::new(SessionOptions {
            seed: 7,
            game: GameOptions { countdown_secs: 0, time_limit_secs: None },
            ready: ReadyOptions::default(),
            spread: None,
            ..SessionOptions::default()
        });
        let mut host = FakeHost {
            online: players.iter().map(|&(uuid, name, _)| Player { uuid, name: name.to_string() }).collect(),
            ..FakeHost::default()
        };
        for player in host.online.clone() {
            session.on_join(&mut host, &player);
        }
        for &(uuid, _, team) in players {
            let answer = session.command(&mut host, Some(uuid), &format!("join {team}"));
            assert!(answer.starts_with("Moved player"), "{answer}");
        }
        host.clear();
        Game { session, host }
    }

    fn two() -> Self {
        Self::lobby(&[(ALICE, "Alice", "red"), (BOB, "Bob", "blue")])
    }

    fn run(&mut self, line: &str) -> String {
        self.session.command(&mut self.host, Some(ALICE), line)
    }

    fn panel_state(&self) -> PanelState {
        let rules = self.session.rules();
        PanelState {
            mode: rules.mode,
            hidden_items: rules.hidden_consume.hidden_items,
            consume_items: rules.hidden_consume.consume_items,
            goal: rules.goal,
            ..PanelState::default()
        }
    }

    /// A right click on the middle of a mode tile of the lobby panel, as the adapter handles it.
    fn click_mode(&mut self, mode: PanelMode) {
        let [x0, y0, x1, y1] = lobby_scene::TILES.iter().find(|(t, _)| *t == Tile::Mode(mode)).unwrap().1;
        let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let Some(Click::Panel(action)) = lobby_scene::click_at([x.floor() as i32, y.floor() as i32, -6], [x, y, -5.0])
        else {
            panic!("no mode tile at {x} {y}");
        };
        let line = lobby_scene::panel_command(action, &self.panel_state()).expect("a mode tile has a command");
        self.run(&line);
    }

    /// Starts the game and returns the item names of the card in square order.
    fn start(&mut self) -> Vec<String> {
        let answer = self.run("start ignore_warnings");
        assert_eq!(answer, "Starting the game...");
        for _ in 0..200 {
            if self.run("status").contains("Playing") {
                break;
            }
            self.session.tick(&mut self.host);
        }
        let names = names(&self.host.tiles(ALICE));
        self.host.clear();
        names
    }

    fn hold(&mut self, player: u128, names: &[String], squares: &[usize]) {
        let held: HashMap<String, u32> = squares.iter().map(|&square| (names[square].clone(), 1)).collect();
        self.session.on_inventory(&mut self.host, player, &held);
    }

    fn playing(&mut self) -> bool {
        self.run("status").contains("Playing")
    }

    fn game_over(&self, player: u128) -> GameOverPacket {
        let (_, _, payload) = self
            .host
            .sent
            .iter()
            .rev()
            .find(|(to, p, _)| *to == player && p == "game_over_v2")
            .expect("the game ended");
        decode(payload, GameOverPacket::read_v2).expect("game_over_v2 decodes")
    }
}

fn names(tiles: &CardTilesPacket) -> Vec<String> {
    tiles.tiles.iter().map(|(_, tile)| tile.id.clone().expect("every tile has an item")).collect()
}

fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

#[test]
fn the_lockout_and_inventory_tiles_are_two_independent_switches() {
    let mut game = Game::two();
    game.click_mode(PanelMode::Lockout);
    assert_eq!(game.session.rules().mode, Mode::Lockout);
    game.click_mode(PanelMode::Inventory);
    assert_eq!(game.session.rules().mode, Mode::LockoutInventory);
    game.click_mode(PanelMode::Lockout);
    assert_eq!(game.session.rules().mode, Mode::Inventory);
    game.click_mode(PanelMode::Lockout);
    game.click_mode(PanelMode::Inventory);
    assert_eq!(game.session.rules().mode, Mode::Lockout);
    // Consume items excludes inventory only; lockout stays.
    game.click_mode(PanelMode::ConsumeItems);
    assert!(game.session.rules().hidden_consume.consume_items);
    assert_eq!(game.session.rules().mode, Mode::Lockout);
    game.click_mode(PanelMode::Inventory);
    assert!(!game.session.rules().hidden_consume.consume_items);
    assert_eq!(game.session.rules().mode, Mode::LockoutInventory);
    game.click_mode(PanelMode::ConsumeItems);
    assert_eq!(game.session.rules().mode, Mode::Lockout);
}

#[test]
fn a_lines_goal_in_lockout_warns_before_the_start_unless_stalemates_do_nothing() {
    let mut game = Game::two();
    game.click_mode(PanelMode::Lockout);
    let warning = game.run("start");
    assert!(warning.contains("Lockout") && warning.contains("stalemate do_nothing"), "{warning}");
    assert!(!game.playing());
    game.run("stalemate do_nothing");
    assert_eq!(game.run("start"), "Starting the game...");
}

#[test]
fn a_taken_square_is_locked_for_the_other_team() {
    let mut game = Game::two();
    game.click_mode(PanelMode::Lockout);
    game.run("goal items 3");
    let card = game.start();

    game.hold(ALICE, &card, &[0]);
    // The other team's card: locked, no progress, the owner in the team keys.
    let (_, blue) = game.host.tiles(BOB).tiles[0].clone();
    assert!(blue.is_locked, "locked for blue");
    assert_eq!((blue.progress, blue.image.is_achieved), (0.0, false));
    assert_eq!(blue.team_keys, ["bingo_red"]);
    let (_, red) = game.host.tiles(ALICE).tiles[0].clone();
    assert!(!red.is_locked && red.image.is_achieved);
    assert!(!game.host.tiles(BOB).tiles[1].1.is_locked, "a free square is not locked");

    // Blue holds the same item: nothing for blue, no chat, no sound.
    game.host.clear();
    game.hold(BOB, &card, &[0]);
    assert!(game.host.sent.is_empty() && game.host.broadcasts.is_empty() && game.host.told.is_empty());

    // Blue takes another: red hears of it and sees it locked.
    game.hold(BOB, &card, &[0, 1]);
    let line = format!("Bob got [{}]", short(&card[1]));
    assert!(game.host.heard(ALICE).contains(&line), "{:?}", game.host.heard(ALICE));
    assert_eq!(game.host.count(ALICE, "score_update"), 1);
    assert!(game.host.tiles(ALICE).tiles[1].1.is_locked);
    assert!(!game.host.tiles(ALICE).tiles[0].1.is_locked);

    // Items 3: blue's two squares and one more win; the taken square 0 never counts for blue.
    game.hold(BOB, &card, &[0, 1, 2]);
    assert!(game.playing(), "two of blue's squares only");
    game.hold(BOB, &card, &[0, 1, 2, 3]);
    assert!(!game.playing());
    assert_eq!(game.game_over(BOB).winner.as_deref(), Some("bingo_blue"));
}

#[test]
fn a_hidden_square_taken_by_another_team_is_locked_too() {
    let mut game = Game::two();
    game.click_mode(PanelMode::Lockout);
    game.click_mode(PanelMode::HiddenItems);
    game.run("goal items 3");
    let answer = game.run("start ignore_warnings");
    assert_eq!(answer, "Starting the game...");
    // The names come from the same seed played without hidden items.
    let mut open = Game::two();
    open.run("goal items 3");
    let card = open.start();
    for _ in 0..200 {
        game.session.tick(&mut game.host);
    }
    game.host.clear();
    game.hold(ALICE, &card, &[0]);
    // Blue only gets a new card when it has something new to see, so ask for it by seeing a square.
    game.hold(BOB, &card, &[1]);
    let blue = game.host.tiles(BOB);
    assert!(blue.tiles[0].1.is_hidden && blue.tiles[0].1.is_locked);
}

#[test]
fn consume_items_takes_nothing_from_the_team_that_came_second() {
    let mut game = Game::two();
    game.click_mode(PanelMode::Lockout);
    game.click_mode(PanelMode::ConsumeItems);
    game.run("goal items 3");
    let card = game.start();
    game.hold(ALICE, &card, &[0]);
    game.host.clear();
    game.hold(BOB, &card, &[0]);
    assert!(game.host.commands.iter().all(|line| !line.starts_with("clear Bob")), "{:?}", game.host.commands);
}

#[test]
fn lockout_with_inventory_frees_a_dropped_square_for_the_team_still_holding_it() {
    let mut game = Game::two();
    game.click_mode(PanelMode::Lockout);
    game.click_mode(PanelMode::Inventory);
    game.run("goal items 3");
    let card = game.start();
    game.hold(ALICE, &card, &[0]);
    game.hold(BOB, &card, &[0]);
    assert!(game.host.tiles(BOB).tiles[0].1.is_locked);

    game.host.clear();
    game.hold(ALICE, &card, &[]);
    let (_, blue) = game.host.tiles(BOB).tiles[0].clone();
    assert!(blue.image.is_achieved && !blue.is_locked, "blue holds it, so it is blue's now");
    assert!(game.host.tiles(ALICE).tiles[0].1.is_locked);
    let lost = format!("Red lost [{}]", short(&card[0]));
    assert!(game.host.heard(ALICE).contains(&lost), "{:?}", game.host.heard(ALICE));
    // The loss is the lost packet to the team that lost it; only blue's gain is a score packet.
    assert_eq!(game.host.count(ALICE, "scored_item_lost"), 1);
    assert_eq!(game.host.count(BOB, "scored_item_lost"), 0);
    assert_eq!(game.host.count(ALICE, "score_update"), 1);
    assert_eq!(game.host.count(BOB, "score_update"), 1);
}

#[test]
fn losing_a_square_in_inventory_mode_plays_no_capture_sound() {
    let mut game = Game::two();
    game.click_mode(PanelMode::Inventory);
    game.run("goal items 3");
    let card = game.start();
    game.hold(ALICE, &card, &[0]);
    game.host.clear();
    game.hold(ALICE, &card, &[]);
    assert_eq!(game.host.count(ALICE, "scored_item_lost"), 1);
    assert_eq!(game.host.count(ALICE, "score_update") + game.host.count(BOB, "score_update"), 0);
    assert_eq!(game.host.count(BOB, "scored_item_lost"), 0);
}

#[test]
fn full_card_lockout_is_won_by_the_team_the_other_cannot_catch() {
    let mut game = Game::two();
    game.click_mode(PanelMode::Lockout);
    game.run("goal full_card");
    let card = game.start();
    let twelve: Vec<usize> = (0..12).collect();
    game.hold(ALICE, &card, &twelve);
    assert!(game.playing(), "12 of 25: blue can still get 13");
    game.host.clear();
    let thirteen: Vec<usize> = (0..13).collect();
    game.hold(ALICE, &card, &thirteen);
    assert!(!game.playing(), "13 of 25: blue can get 12 at most");
    let over = game.game_over(ALICE);
    assert_eq!(over.winner.as_deref(), Some("bingo_red"));
    assert!(over.is_winner);
    // GameOverService.getMessage: an automatic win says so.
    let heard = format!("{:?} {:?}", over.subtitle, game.host.heard(ALICE));
    assert!(heard.contains("won by stalemate"), "{heard}");
    // GameResumeService.isResumeAvailable: a game won by stalemate cannot be resumed.
    let answer = game.run("resume");
    assert!(!game.playing(), "{answer}");
}

/// Red takes {0, 8, 11, 19, 22} and blue {4, 6, 10, 17, 23}: each set has a square in every row, column and diagonal,
/// so neither team can complete a line. The last of blue's squares makes the goal impossible.
fn soft_lock(game: &mut Game, card: &[String]) {
    let red = [0, 8, 11, 19, 22];
    let blue = [4, 6, 10, 17, 23];
    for count in 1..=5 {
        game.hold(ALICE, card, &red[..count]);
        if count == 5 {
            assert!(game.playing(), "red can still make a line before blue's last square");
            game.host.clear();
        }
        game.hold(BOB, card, &blue[..count]);
    }
}

#[test]
fn stalemate_end_game_ends_without_a_winner_and_keep_playing_turns_stalemates_off() {
    let mut game = Game::two();
    game.click_mode(PanelMode::Lockout);
    let card = game.start();
    soft_lock(&mut game, &card);
    assert!(!game.playing());
    assert_eq!(game.game_over(ALICE).winner, None);
    assert!(format!("{:?}", game.game_over(ALICE).title).contains("Soft-locked!"));
    // GameResumeService.resume: the stalemate behaviour becomes "do nothing" until the game is reset.
    game.run("resume");
    assert!(game.playing());
    game.hold(ALICE, &card, &[0, 8, 11, 19, 22, 24]);
    assert!(game.playing(), "the stalemate does not end the resumed game");
    game.run("reset");
    assert!(game.run("options").contains("Mode: lockout"));
    assert!(!game.run("options").contains("Stalemate:"), "end game, the default, is back");
}

#[test]
fn stalemate_do_nothing_plays_on() {
    let mut game = Game::two();
    game.click_mode(PanelMode::Lockout);
    game.run("stalemate do_nothing");
    let card = game.start();
    soft_lock(&mut game, &card);
    assert!(game.playing());
    assert_eq!(game.host.count(ALICE, "card_reset"), 0);
}

#[test]
fn stalemate_reroll_card_deals_a_fresh_card_that_can_be_won() {
    let mut game = Game::two();
    game.click_mode(PanelMode::Lockout);
    game.run("stalemate reroll_card");
    let card = game.start();
    soft_lock(&mut game, &card);
    assert!(game.playing());
    for player in [ALICE, BOB] {
        assert_eq!(game.host.count(player, "card_reset"), 1);
        let heard = game.host.heard(player);
        // ScoredItemCheck: `bingo.game.not_ending_stalemate_new_card` naming "Stalemate: End Game".
        let notice = "It looks like you've reached a stalemate. The game will continue on a new card because \
                      'Stalemate: End Game' is turned off.";
        assert!(heard.iter().any(|line| line == notice), "{heard:?}");
    }
    let fresh = game.host.tiles(ALICE);
    assert!(fresh.tiles.iter().all(|(_, tile)| !tile.is_locked && tile.team_keys.is_empty() && tile.progress == 0.0));
    let next = names(&fresh);
    assert_ne!(next, card);
    // Blue claims a square red had on the old card, then wins the new card with a row.
    game.host.clear();
    game.hold(BOB, &next, &[0, 1, 2, 3]);
    assert!(game.playing());
    assert!(game.host.tiles(ALICE).tiles[0].1.is_locked);
    game.hold(BOB, &next, &[0, 1, 2, 3, 4]);
    assert!(!game.playing());
    assert_eq!(game.game_over(BOB).winner.as_deref(), Some("bingo_blue"));
}

#[test]
fn a_full_board_with_tied_leaders_is_a_lockout() {
    let mut game = Game::lobby(&[(ALICE, "Alice", "red"), (BOB, "Bob", "blue"), (CAROL, "Carol", "green")]);
    game.click_mode(PanelMode::Lockout);
    game.run("goal items 10");
    let card = game.start();
    let green: Vec<usize> = (0..7).collect();
    let red: Vec<usize> = (7..16).collect();
    let blue: Vec<usize> = (16..25).collect();
    game.hold(CAROL, &card, &green);
    game.hold(ALICE, &card, &red);
    game.hold(BOB, &card, &blue[..8]);
    assert!(game.playing());
    game.host.clear();
    game.hold(BOB, &card, &blue);
    assert!(!game.playing());
    assert_eq!(game.game_over(DAVE.min(ALICE)).winner, None);
    assert!(format!("{:?}", game.game_over(ALICE).title).contains("Lockout!"));
}
