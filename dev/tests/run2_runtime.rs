//! What happens to players during and around a round, played through a `Session` as the server drives it. Expected
//! behaviour is the original's: `PlayerController`, `SpawnService`, `ElytraService`, `NightVisionController`,
//! `SpreadPlayers`, `JoinCommand` and `SpectatorCommand`.
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::types::Player;
use horizon_bingo::server::world_reset::{Mode, ResetRefusal, WorldPort};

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
    ender_cleared: Vec<u128>,
    sent: Vec<(u128, String, Vec<u8>)>,
    /// What each player carries of a tagged kind; `None` is a host that cannot read inventories.
    tagged: Option<std::collections::HashMap<(u128, String), u32>>,
    worn_chest: Vec<u128>,
    /// Commands can be run at once and answer; the spreadplayers that fail first.
    runs_now: bool,
    failing_spreads: u32,
    lobby: Option<Lobby>,
}

impl ServerHost for FakeHost {
    fn send(&mut self, player: u128, path: &str, payload: Vec<u8>) {
        self.sent.push((player, path.to_string(), payload));
    }
    fn clear_ender_chest(&mut self, player: u128) {
        self.ender_cleared.push(player);
    }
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
    fn clear_advancements(&mut self, player: u128, name: &str) {
        self.forgotten.push(player);
        self.commands.push(format!("advancement revoke {name} everything"));
    }
    fn command_result(&mut self, line: &str) -> Option<i32> {
        if !self.runs_now {
            return None;
        }
        self.commands.push(line.to_string());
        if line.contains(" run spreadplayers ") && self.failing_spreads > 0 {
            self.failing_spreads -= 1;
            return Some(0);
        }
        Some(1)
    }
    fn world_port(&mut self) -> Option<&mut dyn WorldPort> {
        self.lobby.as_mut().map(|lobby| lobby as &mut dyn WorldPort)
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

/// A lobby flow where every move works. A player not listed in `in_vanilla` is in the lobby; nobody is ever at the
/// new world's spawn, as after a spread.
#[derive(Default)]
struct Lobby {
    in_vanilla: Vec<u128>,
    sent_to_spawn: u32,
    sent_one_to_spawn: Vec<u128>,
    modes: std::collections::HashMap<u128, Mode>,
}

impl WorldPort for Lobby {
    fn lobby_is_open(&mut self) -> bool {
        true
    }
    fn vanilla_players(&self) -> Vec<u128> {
        self.in_vanilla.clone()
    }
    fn reset_vanilla(&mut self, _seed: u64) -> Result<(), ResetRefusal> {
        Ok(())
    }
    fn teleport_all_to_lobby(&mut self) -> bool {
        self.in_vanilla.clear();
        true
    }
    fn teleport_to_lobby(&mut self, _player: u128) -> bool {
        true
    }
    fn teleport_all_to_staging(&mut self) -> bool {
        true
    }
    fn overworld_spawn_known(&self) -> bool {
        true
    }
    fn teleport_all_to_overworld_spawn(&mut self) -> bool {
        self.sent_to_spawn += 1;
        true
    }
    fn teleport_to_overworld_spawn(&mut self, player: u128) -> bool {
        self.sent_one_to_spawn.push(player);
        true
    }
    fn online_players(&self) -> Vec<u128> {
        Vec::new()
    }
    fn player_mode(&self, player: u128) -> Option<Mode> {
        self.modes.get(&player).copied()
    }
    fn set_player_mode(&mut self, player: u128, mode: Mode) -> bool {
        self.modes.insert(player, mode);
        true
    }
    fn player_away_from_overworld_spawn(&self, _blocks: f64) -> bool {
        true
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
    // Back in the lobby everyone picks a team again (`TeamController` clears them on entering PREGAME).
    run(&mut session, &mut host, ALICE, "join red");
    run(&mut session, &mut host, BOB, "join blue");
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

/// The `x z` of each `spreadplayers`, in order.
fn spread_places(commands: &[String]) -> Vec<(i32, i32, String)> {
    commands
        .iter()
        .filter_map(|c| c.strip_prefix("execute in minecraft:overworld run spreadplayers "))
        .map(|rest| {
            let words: Vec<&str> = rest.split(' ').collect();
            assert_eq!(&words[2..5], ["0", "7", "false"], "{rest}");
            (words[0].parse().unwrap(), words[1].parse().unwrap(), words[5].to_string())
        })
        .collect()
}

fn spread_options() -> SessionOptions {
    SessionOptions { spread: Some((0, 1000)), ..options() }
}

#[test]
fn teams_spawn_apart_on_the_ring_with_the_chunk_loaded_first() {
    let mut host = FakeHost { runs_now: true, ..Default::default() };
    let mut session = Session::new(spread_options());
    for (uuid, name) in [(ALICE, "Alice"), (BOB, "Bob"), (CAROL, "Carol")] {
        join(&mut session, &mut host, uuid, name);
    }
    run(&mut session, &mut host, ALICE, "join red");
    run(&mut session, &mut host, BOB, "join blue");
    run(&mut session, &mut host, CAROL, "join red");
    host.take();
    assert_eq!(run(&mut session, &mut host, ALICE, "start"), "Starting the game...");

    let places = spread_places(&host.commands);
    assert_eq!(places.len(), 2, "one place per team: {:#?}", host.commands);
    // The original's ring for 2 teams at 25 chunks: radius 25 * 2 / (2 pi) = 7.96 chunks, the teams opposite.
    for (x, z, _) in &places {
        let from_origin = (f64::from(*x).powi(2) + f64::from(*z).powi(2)).sqrt();
        assert!((from_origin - 127.0).abs() < 30.0, "{x} {z}");
    }
    let apart = (f64::from(places[0].0 - places[1].0).powi(2) + f64::from(places[0].1 - places[1].1).powi(2)).sqrt();
    assert!(apart > 200.0, "{places:?}");
    let (x, z, first) = &places[0];
    let load = host.at(&format!("execute in minecraft:overworld run forceload add {x} {z}"));
    let spread = host.at(&format!("execute in minecraft:overworld run spreadplayers {x} {z} 0 7 false {first}"));
    let unload = host.at(&format!("execute in minecraft:overworld run forceload remove {x} {z}"));
    assert!(load < spread && spread < unload);
    // The teammate goes to the placed member's block plus their own offset (not onto the same block), then gets
    // their respawn point there.
    let mate = host
        .commands
        .iter()
        .position(|c| c.starts_with("execute at Alice run tp Carol ~"))
        .expect("teammate moved");
    assert!(mate < host.at("execute at Carol run spawnpoint Carol ~ ~ ~"));
}

#[test]
fn a_place_with_nowhere_to_stand_moves_four_chunks_along_x() {
    let (_, host) = started(spread_options(), &[]);
    // A host that cannot run commands at once still gets them queued.
    assert_eq!(spread_places(&host.commands).len(), 2);

    let mut host = FakeHost { runs_now: true, failing_spreads: 2, ..Default::default() };
    let mut session = Session::new(spread_options());
    join(&mut session, &mut host, ALICE, "Alice");
    run(&mut session, &mut host, ALICE, "join red");
    run(&mut session, &mut host, ALICE, "start");
    let places = spread_places(&host.commands);
    assert_eq!(places.len(), 3, "{places:?}");
    assert_eq!(places[0].1, places[2].1);
    assert_eq!((places[1].0 - places[0].0).abs(), 64);
    assert_eq!((places[2].0 - places[0].0).abs(), 128);
}

#[test]
fn spawn_distance_zero_keeps_everyone_together() {
    let (_, host) = started(spread_options(), &["spawndistance 0"]);
    assert!(!host.commands.iter().any(|c| c.contains("spreadplayers")), "{:#?}", host.commands);
}

#[test]
fn the_lobby_flow_does_not_pull_spread_teams_back_to_the_world_spawn() {
    let mut host = FakeHost { runs_now: true, lobby: Some(Lobby::default()), ..Default::default() };
    let mut session = Session::new(spread_options());
    join(&mut session, &mut host, ALICE, "Alice");
    join(&mut session, &mut host, BOB, "Bob");
    run(&mut session, &mut host, ALICE, "join red");
    run(&mut session, &mut host, BOB, "join blue");
    assert_eq!(run(&mut session, &mut host, ALICE, "start"), "Starting the game...");
    session.tick(&mut host);
    session.levels_reset(&mut host);
    session.tick(&mut host);
    assert_eq!(spread_places(&host.commands).len(), 2, "{:#?}", host.commands);
    let sent = host.lobby.as_ref().unwrap().sent_to_spawn;
    for _ in 0..60 {
        session.tick(&mut host);
    }
    assert_eq!(host.lobby.as_ref().unwrap().sent_to_spawn, sent, "the spread players stay where they were put");
}

#[test]
fn an_operator_joining_a_running_game_starts_clean_equipped_and_with_the_team() {
    let (mut session, mut host) = started(options(), &["kit add torch 4"]);
    host.operators = vec![CAROL];
    join(&mut session, &mut host, CAROL, "Carol");
    assert!(host.has("gamemode spectator Carol"));
    host.take();
    host.stats_reset.clear();
    assert!(run(&mut session, &mut host, CAROL, "join red").starts_with("Moved player"));
    assert!(host.at("clear Carol") < host.at("give Carol minecraft:torch 4"), "{:#?}", host.commands);
    for line in ["advancement revoke Carol everything", "gamemode survival Carol", "tp Carol Alice", "execute at Carol run spawnpoint Carol ~ ~ ~"] {
        assert!(host.has(line), "missing `{line}`: {:#?}", host.commands);
    }
    assert_eq!(host.stats_reset, [CAROL]);
}

#[test]
fn only_an_operator_may_join_a_running_game() {
    let (mut session, mut host) = started(options(), &[]);
    join(&mut session, &mut host, CAROL, "Carol");
    host.take();
    assert_eq!(run(&mut session, &mut host, CAROL, "join red"), "Cannot join a team - The game has already started!");
    assert!(host.take().is_empty());
}

#[test]
fn a_member_who_missed_the_start_begins_clean_and_one_who_only_reconnects_keeps_everything() {
    // Bob leaves during the countdown and comes back once play has begun.
    let mut host = FakeHost::default();
    let countdown = SessionOptions { game: GameOptions { countdown_secs: 1, time_limit_secs: None }, ..options() };
    let mut session = Session::new(countdown);
    join(&mut session, &mut host, ALICE, "Alice");
    join(&mut session, &mut host, BOB, "Bob");
    run(&mut session, &mut host, ALICE, "join red");
    run(&mut session, &mut host, BOB, "join red");
    run(&mut session, &mut host, ALICE, "start");
    host.online.retain(|p| p.uuid != BOB);
    session.on_leave(&mut host, BOB);
    for _ in 0..200 {
        session.tick(&mut host);
    }
    assert!(host.has("gamemode survival Alice"), "play has begun");
    host.take();
    join(&mut session, &mut host, BOB, "Bob");
    for line in ["clear Bob", "gamemode survival Bob", "tp Bob Alice", "recipe give Bob *"] {
        assert!(host.has(line), "missing `{line}`: {:#?}", host.commands);
    }
    // A later reconnect is only a reconnect.
    host.online.retain(|p| p.uuid != BOB);
    session.on_leave(&mut host, BOB);
    host.take();
    join(&mut session, &mut host, BOB, "Bob");
    assert!(!host.commands.iter().any(|c| c.starts_with("clear ")), "{:#?}", host.commands);
}

#[test]
fn a_spectator_whose_player_is_still_in_the_lobby_is_brought_to_the_game() {
    let mut host = FakeHost { lobby: Some(Lobby::default()), ..Default::default() };
    let mut session = Session::new(options());
    join(&mut session, &mut host, ALICE, "Alice");
    run(&mut session, &mut host, ALICE, "join red");
    run(&mut session, &mut host, ALICE, "start");
    session.tick(&mut host);
    session.levels_reset(&mut host);
    session.tick(&mut host);
    host.take();
    join(&mut session, &mut host, CAROL, "Carol");
    assert!(host.has("gamemode spectator Carol"), "{:#?}", host.commands);
    assert_eq!(host.lobby.as_ref().unwrap().sent_one_to_spawn, [CAROL]);
}

#[test]
fn a_player_may_leave_a_running_game_to_watch_it() {
    let (mut session, mut host) = started(options(), &[]);
    host.take();
    assert_eq!(run(&mut session, &mut host, BOB, "join spectators"), "You are now a spectator.");
    for line in ["team leave Bob", "clear Bob", "gamemode spectator Bob"] {
        assert!(host.has(line), "missing `{line}`: {:#?}", host.commands);
    }
}

#[test]
fn after_a_game_players_are_creative_without_the_card_hud_and_survival_again_on_keep_playing() {
    let (mut session, mut host) = started(options(), &[]);
    host.take();
    run(&mut session, &mut host, ALICE, "end");
    assert!(host.has("gamemode creative Alice") && host.has("gamemode creative Bob"), "{:#?}", host.commands);
    host.take();
    run(&mut session, &mut host, ALICE, "resume");
    assert!(host.has("gamemode survival Alice") && host.has("gamemode survival Bob"), "{:#?}", host.commands);
    assert!(!host.commands.iter().any(|c| c.starts_with("clear ")), "keep playing keeps the inventory");
}

#[test]
fn ending_a_game_by_command_leaves_the_players_in_the_world() {
    let mut host = FakeHost { lobby: Some(Lobby::default()), ..Default::default() };
    let mut session = Session::new(options());
    join(&mut session, &mut host, ALICE, "Alice");
    run(&mut session, &mut host, ALICE, "join red");
    run(&mut session, &mut host, ALICE, "start");
    session.tick(&mut host);
    session.levels_reset(&mut host);
    session.tick(&mut host);
    host.lobby.as_mut().unwrap().in_vanilla = vec![ALICE];
    run(&mut session, &mut host, ALICE, "end");
    session.tick(&mut host);
    assert_eq!(host.lobby.as_ref().unwrap().in_vanilla, [ALICE]);
}

#[test]
fn after_a_game_the_spectator_command_switches_between_spectator_and_creative() {
    let mut host = FakeHost { lobby: Some(Lobby::default()), ..Default::default() };
    let mut session = Session::new(options());
    join(&mut session, &mut host, ALICE, "Alice");
    run(&mut session, &mut host, ALICE, "join red");
    run(&mut session, &mut host, ALICE, "start");
    session.tick(&mut host);
    session.levels_reset(&mut host);
    session.tick(&mut host);
    run(&mut session, &mut host, ALICE, "end");
    host.take();
    host.lobby.as_mut().unwrap().modes.insert(ALICE, Mode::Creative);
    run(&mut session, &mut host, ALICE, "spectator");
    assert_eq!(host.take(), ["gamemode spectator Alice"]);
    host.lobby.as_mut().unwrap().modes.insert(ALICE, Mode::Spectator);
    run(&mut session, &mut host, ALICE, "spectator");
    assert_eq!(host.take(), ["gamemode creative Alice"]);
}

#[test]
fn the_ender_chest_is_emptied_with_the_inventory() {
    let (_, host) = started(options(), &[]);
    assert!(host.ender_cleared.contains(&ALICE) && host.ender_cleared.contains(&BOB));
}

/// The client's own state, fed what the server sends: what Alice's HUD shows.
#[test]
fn back_in_the_lobby_the_last_rounds_card_leaves_the_hud() {
    let (mut session, mut host) = started(options(), &[]);
    let mut client = horizon_bingo::state::HudState::default();
    let feed = |client: &mut horizon_bingo::state::HudState, host: &mut FakeHost| {
        for (player, path, payload) in host.sent.drain(..) {
            if player == ALICE {
                client.on_packet(&format!("yet-another-minecraft-bingo:{path}"), &payload).expect("decodes");
            }
        }
    };
    feed(&mut client, &mut host);
    assert!(client.selected_card().is_some(), "the round's card is on the HUD");
    run(&mut session, &mut host, ALICE, "end");
    run(&mut session, &mut host, ALICE, "reset");
    for _ in 0..30 {
        session.tick(&mut host);
    }
    feed(&mut client, &mut host);
    assert!(client.selected_card().is_none(), "no card of the last round in the lobby");
}
