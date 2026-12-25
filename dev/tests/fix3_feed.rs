//! The message feed (`game_message`): a find is sent to the players who see it, a hidden item has no picture for the other
//! teams, and a player who joins during the game is sent the feed again on the next tick.
use std::collections::HashMap;

use horizon_bingo::buf::{decode, encode};
use horizon_bingo::game_message::{GameMessagePacket, MessageType};
use horizon_bingo::server::card_gen::Pool;
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::hidden_consume::HiddenConsume;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::options::{Goal, Options};
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::types::Player;
use horizon_bingo::update_settings::PlayerSettings;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;
const SEED: u64 = 7;

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    /// Every packet sent: the player, the channel path and the payload.
    sent: Vec<(u128, String, Vec<u8>)>,
    /// Every chat line told to one player.
    told: Vec<(u128, String)>,
}

impl ServerHost for FakeHost {
    fn send(&mut self, player: u128, path: &str, payload: Vec<u8>) {
        self.sent.push((player, path.to_string(), payload));
    }

    fn tell(&mut self, player: u128, line: &str) {
        self.told.push((player, line.to_string()));
    }

    fn broadcast(&mut self, _line: &str) {}

    fn players(&self) -> Vec<Player> {
        self.online.clone()
    }

    fn item_numeric_id(&self, item: &str) -> Option<i32> {
        Some(item.len() as i32)
    }

    fn is_operator(&self, _player: u128) -> bool {
        false
    }
}

fn player(uuid: u128, name: &str) -> Player {
    Player { uuid, name: name.to_string() }
}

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

/// Alice on red and Bob on blue, the game started, and what the start sent is forgotten.
fn start(host: &mut FakeHost, rules: Options) -> Session {
    host.online = vec![player(ALICE, "Alice"), player(BOB, "Bob")];
    let options = SessionOptions {
        seed: SEED,
        game: GameOptions { countdown_secs: 0, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: None,
        rules,
        ..SessionOptions::default()
    };
    let mut session = Session::new(options);
    session.set_pool(card_pool());
    for p in host.online.clone() {
        session.on_join(host, &p);
    }
    assert!(session.command(host, Some(ALICE), "join red").starts_with("Moved player"));
    assert!(session.command(host, Some(BOB), "join blue").starts_with("Moved player"));
    assert_eq!(session.command(host, None, "start ignore_warnings"), "Starting the game...");
    for uuid in [ALICE, BOB] {
        session.on_inventory(host, uuid, &HashMap::new());
    }
    host.sent.clear();
    session
}

fn inventory(items: &[&str]) -> HashMap<String, u32> {
    items.iter().map(|item| (item.to_string(), 1)).collect()
}

/// The feed packets a player was sent, in order.
fn feed_of(host: &FakeHost, player: u128) -> Vec<GameMessagePacket> {
    host.sent
        .iter()
        .filter(|(to, path, _)| *to == player && path == "game_message")
        .map(|(_, _, payload)| decode(payload, GameMessagePacket::read).expect("a game_message packet"))
        .collect()
}

/// The scored-item messages of a player's feed. A leader change sends a message of its own, which is not checked here.
fn items_of(host: &FakeHost, player: u128) -> Vec<GameMessagePacket> {
    feed_of(host, player).into_iter().filter(|m| m.message_type == MessageType::ItemScored).collect()
}

#[test]
fn a_find_is_kept_in_the_feed_of_every_player_who_sees_it() {
    let mut host = FakeHost::default();
    let mut session = start(&mut host, Options { goal: Goal::Items(25), ..Options::default() });

    session.on_inventory(&mut host, ALICE, &inventory(&["minecraft:plain_0"]));

    for uuid in [ALICE, BOB] {
        let feed = items_of(&host, uuid);
        assert_eq!(feed.len(), 1, "one item message for {uuid}, got {feed:?}");
        assert_eq!(feed[0].message_type, MessageType::ItemScored);
        assert_eq!(feed[0].team, "bingo_red", "the finding team");
        assert!(!feed[0].is_update, "a new message, not a resend");
        assert!(feed[0].image.item.is_some(), "the item's picture is shown");
    }
}

#[test]
fn a_player_who_joins_during_the_game_gets_the_feed_again_on_the_next_tick() {
    let mut host = FakeHost::default();
    let mut session = start(&mut host, Options { goal: Goal::Items(25), ..Options::default() });
    session.on_inventory(&mut host, ALICE, &inventory(&["minecraft:plain_0"]));
    host.sent.clear();

    let carol = player(CAROL, "Carol");
    host.online.push(carol.clone());
    session.on_join(&mut host, &carol);
    assert!(feed_of(&host, CAROL).is_empty(), "the resend waits for the next tick");
    session.tick(&mut host);

    let feed = items_of(&host, CAROL);
    assert_eq!(feed.len(), 1, "the kept find is sent, got {feed:?}");
    assert!(feed[0].is_update, "a resend is an update");
}

#[test]
fn a_hidden_item_has_no_picture_for_a_player_on_another_team() {
    let mut host = FakeHost::default();
    let rules = Options {
        goal: Goal::Items(25),
        hidden_consume: HiddenConsume { hidden_items: true, ..HiddenConsume::default() },
        ..Options::default()
    };
    let mut session = start(&mut host, rules);

    session.on_inventory(&mut host, ALICE, &inventory(&["minecraft:plain_0"]));

    let alice = items_of(&host, ALICE);
    let bob = items_of(&host, BOB);
    assert_eq!(alice.len(), 1);
    assert_eq!(bob.len(), 1, "the other team still gets the message, with the item hidden");
    assert!(alice[0].image.item.is_some(), "Alice sees the item's picture");
    assert!(bob[0].image.item.is_none(), "Bob gets no picture of the hidden item");
}


#[test]
fn a_client_with_the_feed_gets_no_chat_line_and_one_without_it_does() {
    let mut host = FakeHost::default();
    let mut session = start(&mut host, Options { goal: Goal::Items(25), ..Options::default() });
    session.on_packet(&mut host, ALICE, "update_settings", &encode(|w| PlayerSettings::default().write(w)));
    host.told.clear();

    session.on_inventory(&mut host, ALICE, &inventory(&["minecraft:plain_0"]));

    let finds = |uuid: u128| host.told.iter().filter(|(to, line)| *to == uuid && line.contains(" got ")).count();
    assert_eq!(items_of(&host, ALICE).len(), 1, "Alice's client lists the find");
    assert_eq!(finds(ALICE), 0, "and does not get it in the chat as well");
    assert_eq!(finds(BOB), 1, "Bob's client has no feed: the chat line is all he sees");
}
