//! What happens to players during and around a round, played through a `Session` as the server drives it. Expected
//! behaviour is the original's: `PlayerController`, `SpawnService`, `ElytraService`, `NightVisionController`,
//! `SpreadPlayers`, `JoinCommand` and `SpectatorCommand`.
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::types::Player;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    commands: Vec<String>,
    stats_reset: Vec<u128>,
    forgotten: Vec<u128>,
    operators: Vec<u128>,
    /// What each player carries of a tagged kind; `None` is a host that cannot read inventories.
    tagged: Option<std::collections::HashMap<(u128, String), u32>>,
    worn_chest: Vec<u128>,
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
    fn reset_stats(&mut self, player: u128) {
        self.stats_reset.push(player);
    }
    fn forget_advancements(&mut self, player: u128) {
        self.forgotten.push(player);
    }
    fn tagged_items(&self, player: u128, tag: &str) -> Option<u32> {
        self.tagged.as_ref().map(|items| items.get(&(player, tag.to_string())).copied().unwrap_or(0))
    }
    fn chest_slot_empty(&self, player: u128) -> Option<bool> {
        Some(!self.worn_chest.contains(&player))
    }
    fn is_operator(&self, player: u128) -> bool {
        self.operators.contains(&player)
    }
}

impl FakeHost {
    fn take(&mut self) -> Vec<String> {
        std::mem::take(&mut self.commands)
    }
    fn has(&self, line: &str) -> bool {
        self.commands.iter().any(|c| c == line)
    }
    fn at(&self, line: &str) -> usize {
        self.commands.iter().position(|c| c == line).unwrap_or_else(|| panic!("no `{line}` in {:#?}", self.commands))
    }
}

fn player(uuid: u128, name: &str) -> Player {
    Player { uuid, name: name.to_string() }
}

fn options() -> SessionOptions {
    SessionOptions {
        seed: 7,
        game: GameOptions { countdown_secs: 0, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: None,
        ..SessionOptions::default()
    }
}

fn join(session: &mut Session, host: &mut FakeHost, uuid: u128, name: &str) {
    host.online.push(player(uuid, name));
    session.on_join(host, &player(uuid, name));
}

fn run(session: &mut Session, host: &mut FakeHost, uuid: u128, line: &str) -> String {
    session.command(host, Some(uuid), line)
}

/// Alice on red and Bob on blue, started; the commands of the start are left in the host.
fn started(session_options: SessionOptions, rules: &[&str]) -> (Session, FakeHost) {
    let mut host = FakeHost::default();
    let mut session = Session::new(session_options);
    join(&mut session, &mut host, ALICE, "Alice");
    join(&mut session, &mut host, BOB, "Bob");
    run(&mut session, &mut host, ALICE, "join red");
    run(&mut session, &mut host, BOB, "join blue");
    for rule in rules {
        run(&mut session, &mut host, ALICE, rule);
    }
    host.take();
    host.stats_reset.clear();
    host.forgotten.clear();
    assert_eq!(run(&mut session, &mut host, ALICE, "start"), "Starting the game...");
    (session, host)
}

const CLEAN: [&str; 5] = [
    "clear Alice",
    "effect clear Alice",
    "xp set Alice 0 levels",
    "xp set Alice 0 points",
    "advancement revoke Alice everything",
];

#[test]
fn a_round_starts_with_every_player_clean_before_anything_is_given() {
    let (_, host) = started(options(), &["kit add torch 4"]);
    for line in CLEAN {
        assert!(host.has(line), "missing `{line}`: {:#?}", host.commands);
    }
    assert!(host.at("clear Alice") < host.at("give Alice minecraft:torch 4"), "the kit survives the clear");
    assert!(host.has("recipe give Alice *"), "every recipe is unlocked by default");
    assert!(host.has("time set 0"));
    assert!(host.stats_reset.contains(&ALICE) && host.stats_reset.contains(&BOB));
    assert!(host.forgotten.contains(&ALICE) && host.forgotten.contains(&BOB));
}

#[test]
fn back_in_the_lobby_and_into_the_next_round_players_are_clean_again() {
    let (mut session, mut host) = started(options(), &[]);
    run(&mut session, &mut host, ALICE, "end");
    host.take();
    host.stats_reset.clear();
    run(&mut session, &mut host, ALICE, "reset");
    for line in CLEAN {
        assert!(host.has(line), "lobby: missing `{line}`: {:#?}", host.commands);
    }
    assert!(host.stats_reset.contains(&ALICE));
    host.take();
    assert_eq!(run(&mut session, &mut host, ALICE, "start"), "Starting the game...");
    for line in CLEAN {
        assert!(host.has(line), "next round: missing `{line}`: {:#?}", host.commands);
    }
}

#[test]
fn a_death_without_keep_inventory_gives_the_kit_and_night_vision_again() {
    let (mut session, mut host) = started(options(), &["kit add torch 4", "nightvision on"]);
    session.tick(&mut host);
    assert!(host.has("effect give Alice night_vision infinite 0 true"));
    host.take();
    // Effects do not survive a death.
    session.on_respawn(&mut host, ALICE);
    session.tick(&mut host);
    assert!(host.has("give Alice minecraft:torch 4"), "{:#?}", host.commands);
    assert!(host.has("effect give Alice night_vision infinite 0 true"), "{:#?}", host.commands);
    assert!(!host.has("clear Alice"), "a respawn does not clear the inventory");
}

#[test]
fn a_death_with_keep_inventory_gives_no_second_kit_and_a_spectator_gets_none() {
    let (mut session, mut host) = started(options(), &["kit add torch 4", "keepinventory on"]);
    host.take();
    session.on_respawn(&mut host, ALICE);
    assert!(!host.has("give Alice minecraft:torch 4"), "{:#?}", host.commands);

    let (mut session, mut host) = started(options(), &["kit add torch 4"]);
    join(&mut session, &mut host, CAROL, "Carol");
    host.take();
    session.on_respawn(&mut host, CAROL);
    assert!(!host.commands.iter().any(|c| c.starts_with("give Carol minecraft:torch")), "{:#?}", host.commands);
}

#[test]
fn team_players_respawn_where_the_round_put_them() {
    let (_, host) = started(options(), &[]);
    for name in ["Alice", "Bob"] {
        assert!(host.has(&format!("execute at {name} run spawnpoint {name} ~ ~ ~")), "{:#?}", host.commands);
    }
}

const ELYTRA: &str = "minecraft:elytra[unbreakable={},custom_data={bingo_vanish:1b,bingo_keep:1b,bingo_ignore:1b,bingo_elytra:1b}]";
const ROCKET: &str = "minecraft:firework_rocket[custom_data={bingo_vanish:1b,bingo_keep:1b,bingo_ignore:1b,bingo_rocket:1b}]";

#[test]
fn the_elytra_mode_equips_each_team_player_and_gives_again_what_is_lost() {
    let (mut session, mut host) = started(options(), &["elytra on"]);
    host.tagged = Some(Default::default());
    host.worn_chest = vec![BOB];
    host.take();
    session.tick(&mut host);
    session.tick(&mut host);
    assert!(host.has(&format!("item replace entity Alice armor.chest with {ELYTRA}")), "{:#?}", host.commands);
    assert!(host.has(&format!("give Bob {ELYTRA}")), "a worn chestplate is not replaced: {:#?}", host.commands);
    assert!(host.has(&format!("give Alice {ROCKET} 2")), "{:#?}", host.commands);

    // Both are there now, one rocket was fired: only the rocket is topped up.
    let items = host.tagged.as_mut().unwrap();
    for uuid in [ALICE, BOB] {
        items.insert((uuid, "bingo_elytra".to_string()), 1);
        items.insert((uuid, "bingo_rocket".to_string()), 2);
    }
    items.insert((ALICE, "bingo_rocket".to_string()), 1);
    host.take();
    session.tick(&mut host);
    assert_eq!(host.take(), [format!("give Alice {ROCKET} 1")]);

    // Dropped or lost in a death (the vanishing items are not dropped): given again.
    host.tagged.as_mut().unwrap().remove(&(ALICE, "bingo_elytra".to_string()));
    session.tick(&mut host);
    assert!(host.has(&format!("item replace entity Alice armor.chest with {ELYTRA}")), "{:#?}", host.commands);
}

#[test]
fn no_elytra_without_the_mode_or_after_the_game() {
    let (mut session, mut host) = started(options(), &[]);
    host.tagged = Some(Default::default());
    host.take();
    for _ in 0..5 {
        session.tick(&mut host);
    }
    assert!(!host.commands.iter().any(|c| c.contains("elytra")), "{:#?}", host.commands);

    let (mut session, mut host) = started(options(), &["elytra on"]);
    host.tagged = Some(Default::default());
    run(&mut session, &mut host, ALICE, "end");
    host.take();
    for _ in 0..5 {
        session.tick(&mut host);
    }
    assert!(!host.commands.iter().any(|c| c.contains("elytra")), "{:#?}", host.commands);
}
