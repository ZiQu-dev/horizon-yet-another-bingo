//! Lobby Mode (the original's `state.isLobbyMode`): in an ordinary world a whole game touches nothing of the world's or the
//! players', in a lobby world it does all of it; what makes a save a lobby world; and `/bingo lobby`.
use horizon_bingo::lobby_world::{install, install_into_world, is_lobby_world, turn_on_lobby_mode, Install};
use horizon_bingo::nbt::Nbt;
use horizon_bingo::server::commands::{parse, requires_op};
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::lobby_mode::command_allowed;
use horizon_bingo::server::options::{Goal, Options};
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::sidebar::Shown;
use horizon_bingo::server::types::Player;
use horizon_bingo::server::world_reset::{Mode, ResetRefusal, WorldPort};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;

#[derive(Default)]
struct Fake {
    online: Vec<Player>,
    commands: Vec<String>,
    /// Every call that moves someone, clears something or changes the world.
    touched: Vec<String>,
    sent: Vec<(u128, String)>,
    told: Vec<(u128, String)>,
    removed: Vec<String>,
    files: HashMap<String, String>,
    dedicated: bool,
    dialogs: bool,
    turned_on: u32,
    now: i64,
}

impl ServerHost for Fake {
    fn send(&mut self, player: u128, path: &str, _: Vec<u8>) {
        self.sent.push((player, path.to_string()));
    }
    fn tell(&mut self, player: u128, line: &str) {
        self.told.push((player, line.to_string()));
    }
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
    fn command_result(&mut self, line: &str) -> Option<i32> {
        self.commands.push(line.to_string());
        Some(1)
    }
    fn set_game_rule(&mut self, rule: &str, value: bool) {
        self.touched.push(format!("gamerule {rule} {value}"));
    }
    fn clear_ender_chest(&mut self, _: u128) {
        self.touched.push("ender chest".into());
    }
    fn reset_stats(&mut self, _: u128) {
        self.touched.push("stats".into());
    }
    fn clear_advancements(&mut self, _: u128, _: &str) {
        self.touched.push("advancements".into());
    }
    fn remove_tagged(&mut self, _: u128, tag: &str) {
        self.removed.push(tag.to_string());
    }
    fn tagged_items(&self, _: u128, _: &str) -> Option<u32> {
        Some(0)
    }
    fn read_file(&mut self, name: &str) -> Option<String> {
        self.files.get(name).cloned()
    }
    fn write_file(&mut self, name: &str, content: &str) {
        self.files.insert(name.to_string(), content.to_string());
    }
    fn append_line(&mut self, name: &str, line: &str) {
        let lines = self.files.entry(format!("{name}.lines")).or_default();
        let _ = line;
        lines.push('.');
    }
    fn is_operator(&self, player: u128) -> bool {
        player == ALICE
    }
    fn now_ms(&self) -> i64 {
        self.now
    }
    fn show_dialog(&mut self, _: u128, _: &Nbt) -> bool {
        self.dialogs
    }
    fn is_dedicated_server(&self) -> bool {
        self.dedicated
    }
    fn turn_on_lobby_mode(&mut self) -> bool {
        self.turned_on += 1;
        true
    }
    fn world_port(&mut self) -> Option<&mut dyn WorldPort> {
        Some(self)
    }
}

impl WorldPort for Fake {
    fn lobby_is_open(&mut self) -> bool {
        true
    }
    fn vanilla_players(&self) -> Vec<u128> {
        Vec::new()
    }
    fn reset_vanilla(&mut self, _: u64) -> Result<(), ResetRefusal> {
        self.touched.push("reset".into());
        Ok(())
    }
    fn teleport_all_to_lobby(&mut self) -> bool {
        self.touched.push("tp all lobby".into());
        true
    }
    fn teleport_to_lobby(&mut self, _: u128) -> bool {
        self.touched.push("tp lobby".into());
        true
    }
    fn teleport_all_to_staging(&mut self) -> bool {
        self.touched.push("tp staging".into());
        true
    }
    fn overworld_spawn_known(&self) -> bool {
        true
    }
    fn teleport_all_to_overworld_spawn(&mut self) -> bool {
        self.touched.push("tp all spawn".into());
        true
    }
    fn teleport_to_overworld_spawn(&mut self, _: u128) -> bool {
        self.touched.push("tp spawn".into());
        true
    }
    fn online_players(&self) -> Vec<u128> {
        self.online.iter().map(|player| player.uuid).collect()
    }
    fn player_mode(&self, _: u128) -> Option<Mode> {
        Some(Mode::Survival)
    }
    fn set_player_mode(&mut self, _: u128, mode: Mode) -> bool {
        self.touched.push(format!("mode {mode:?}"));
        true
    }
    fn player_away_from_overworld_spawn(&self, _: f64) -> bool {
        true
    }
}

fn session(lobby_mode: bool) -> Session {
    let rules = Options { goal: Goal::Items(1), pvp: false, keep_inventory: true, elytra: true, ..Options::default() };
    Session::new(SessionOptions {
        seed: 7,
        game: GameOptions { countdown_secs: 3, time_limit_secs: None },
        spread: Some((0, 1000)),
        rules,
        lobby_mode,
        ..SessionOptions::default()
    })
}

fn join(session: &mut Session, host: &mut Fake, uuid: u128, name: &str) {
    let player = Player { uuid, name: name.to_string() };
    host.online.push(player.clone());
    session.on_join(host, &player);
}

fn ticks(session: &mut Session, host: &mut Fake, count: u32) {
    for _ in 0..count {
        session.tick(host);
    }
}

/// Everything the pool can put on a card, so the holder scores whatever the seed deals.
fn holds_everything() -> HashMap<String, u32> {
    let pool = horizon_bingo::server::card_gen::load_pool();
    let card = |seed| horizon_bingo::server::card_gen::generate_card(seed, &pool, Options::default().tier_counts);
    (0..400).flat_map(|seed| card(seed).squares).map(|square| (square.item, 64)).collect()
}

/// Joins, starts, plays, dies, leaves, rejoins and ends a game, then plays a second one, with every command on the way that
/// could reset something.
fn whole_game(session: &mut Session, host: &mut Fake) {
    join(session, host, ALICE, "Alice");
    join(session, host, BOB, "Bob");
    join(session, host, CAROL, "Carol");
    ticks(session, host, 100);
    for round in 0..2 {
        session.command(host, Some(ALICE), "join red");
        session.command(host, Some(BOB), "join blue");
        for line in ["pvp on", "keepinventory off", "nightvision on", "unlockrecipes off", "mode consume_items on", "kit add torch 4", "ready"] {
            session.command(host, Some(ALICE), line);
        }
        session.command(host, Some(ALICE), "start");
        session.command(host, Some(ALICE), "start ignore_warnings");
        // The engine resets the worlds between two ticks.
        ticks(session, host, 2);
        session.levels_reset(host);
        ticks(session, host, 400);
        session.on_respawn(host, BOB);
        session.command(host, Some(ALICE), "join green Carol");
        session.command(host, Some(CAROL), "join spectators");
        session.command(host, Some(CAROL), "spectator");
        let bob = host.online.remove(1);
        session.on_leave(host, BOB);
        ticks(session, host, 10);
        host.online.insert(1, bob.clone());
        session.on_join(host, &bob);
        if round == 0 {
            session.on_inventory(host, ALICE, &holds_everything());
        } else {
            session.command(host, Some(ALICE), "end");
        }
        ticks(session, host, 2);
        for line in ["vote next", "resume", "spectator", "ready", "reset", "reroll", "reroll", "reroll"] {
            session.command(host, Some(ALICE), line);
        }
        ticks(session, host, 300);
    }
    session.on_server_stopping(host);
}

#[test]
fn a_whole_game_in_an_ordinary_world_touches_nothing() {
    let (mut session, mut host) = (session(false), Fake::default());
    let mut shown = Shown::new();
    whole_game(&mut session, &mut host);
    assert_eq!(host.touched, Vec::<String>::new());
    let refused: Vec<&String> = host.commands.iter().filter(|line| !command_allowed(line)).collect();
    assert_eq!(refused, Vec::<&String>::new(), "the adapter's guard has nothing to refuse");
    assert_eq!(host.commands.iter().filter(|line| line.starts_with("clear ")).count(), 0);

    // It was a game all the same: a start, a card, a score, an end for each round, and back before play.
    let got = |path: &str| host.sent.iter().filter(|(_, sent)| sent == path).count();
    assert!(got("score_update") > 0 && got("update_card_tiles") > 0, "{:?}", host.sent.iter().map(|(_, p)| p).collect::<std::collections::BTreeSet<_>>());
    assert_eq!(host.files["history.jsonl.lines"].len(), 2);
    assert_eq!((got("game_reset"), got("card_reset")), (0, 0), "these would close the end screen");
    assert!(session.is_pregame() && !session.prevents_actions());
    assert!(host.removed.iter().all(|tag| tag == "bingo_elytra" || tag == "bingo_rocket") && !host.removed.is_empty());

    // The sidebar goes to the teams' own slots, and the server's is left alone.
    host.commands.clear();
    session.command(&mut host, Some(ALICE), "join red");
    let rows = session.sidebar_rows(&host.online);
    shown.update_for_teams(&mut host, rows, &session.sidebar_colors());
    shown.update_for_teams(&mut host, None, &[]);
    assert!(host.commands.iter().all(|line| command_allowed(line)), "{:#?}", host.commands);
    assert!(host.commands.contains(&"scoreboard objectives setdisplay sidebar.team.red bingo_sidebar".to_string()));
}

#[test]
fn a_lobby_world_still_does_all_of_it() {
    let (mut session, mut host) = (session(true), Fake::default());
    whole_game(&mut session, &mut host);
    for call in ["reset", "ender chest", "stats", "advancements", "tp lobby", "tp all lobby", "gamerule pvp true"] {
        assert!(host.touched.iter().any(|touched| touched == call), "no {call}: {:?}", host.touched);
    }
    for line in ["clear Alice", "xp set Alice 0 levels", "gamemode survival Alice", "time set 0"] {
        assert!(host.commands.iter().any(|command| command == line), "no `{line}`");
        assert!(!command_allowed(line), "the guard refuses `{line}` in an ordinary world");
    }
}

#[test]
fn what_a_player_already_holds_scores_in_an_ordinary_world() {
    let (mut session, mut host) = (session(false), Fake::default());
    join(&mut session, &mut host, ALICE, "Alice");
    // The inventory was reported before the game and does not change again.
    session.on_inventory(&mut host, ALICE, &holds_everything());
    session.command(&mut host, Some(ALICE), "start");
    assert!(!session.prevents_actions(), "nobody is held during the countdown");
    ticks(&mut session, &mut host, 400);
    assert!(host.files.contains_key("history.jsonl.lines"), "the held items won the game");
}

#[test]
fn a_game_saved_as_ended_goes_back_before_play_in_an_ordinary_world() {
    let (mut lobby, mut host) = (session(true), Fake::default());
    join(&mut lobby, &mut host, ALICE, "Alice");
    lobby.command(&mut host, Some(ALICE), "start");
    ticks(&mut lobby, &mut host, 2);
    lobby.levels_reset(&mut host);
    ticks(&mut lobby, &mut host, 400);
    lobby.command(&mut host, Some(ALICE), "end");
    assert!(lobby.is_postgame());

    let mut after = Fake { files: host.files, ..Fake::default() };
    let mut ordinary = session(false);
    join(&mut ordinary, &mut after, ALICE, "Alice");
    ticks(&mut ordinary, &mut after, 2);
    assert!(ordinary.is_pregame());
    assert_eq!(after.touched, Vec::<String>::new());
    assert!(after.commands.iter().all(|line| command_allowed(line)), "{:?}", after.commands);
}

#[test]
fn the_join_hint_is_never_for_a_lobby_world() {
    assert!(session(false).wants_lobby_prompt(ALICE, true));
    assert!(!session(false).wants_lobby_prompt(BOB, false));
    assert!(!session(true).wants_lobby_prompt(ALICE, true));
}

#[test]
fn the_guard_refuses_what_could_take_move_or_change() {
    for line in [
        "clear Alice",
        "clear Alice minecraft:dirt 1",
        "clear Alice minecraft:filled_map",
        "tp Alice 0 70 0",
        "gamemode adventure Alice",
        "gamerule pvp false",
        "xp set Alice 0 points",
        "effect clear Alice",
        "effect give Alice minecraft:slowness 5 255 true",
        "advancement revoke Alice everything",
        "recipe take Alice *",
        "time set 0",
        "execute in minecraft:overworld run spreadplayers 0 0 0 7 false Alice",
        "execute at Alice run clear Alice",
        "execute at Alice run spawnpoint Alice ~ ~ ~",
        "item replace entity Alice armor.chest with minecraft:air",
        "team remove builders",
        "scoreboard objectives setdisplay sidebar",
        "scoreboard objectives remove deaths",
        "kill @e",
        "stop",
        "",
    ] {
        assert!(!command_allowed(line), "`{line}` must be refused");
    }
}

#[test]
fn lobby_confirm_needs_the_warnings_of_the_last_five_minutes() {
    const MINUTE: i64 = 60_000;
    let (mut session, mut host) = (session(false), Fake { dedicated: true, now: MINUTE, ..Fake::default() });
    join(&mut session, &mut host, ALICE, "Alice");
    let must_run = "Error: You must run '/bingo lobby' before this command.";
    assert_eq!(session.command(&mut host, Some(ALICE), "lobby confirm"), must_run);

    // The dialog's warnings, or the same in chat for a client without dialogs.
    host.told.clear();
    assert_eq!(session.command(&mut host, Some(ALICE), "lobby"), "");
    let told: Vec<&str> = host.told.iter().map(|(_, line)| line.trim()).collect();
    assert!(told.iter().any(|line| line.contains("DELETE YOUR WORLD FOLDER")), "{told:?}");
    assert!(told.iter().any(|line| line.contains("'/bingo lobby confirm'")), "{told:?}");
    assert_eq!(session.command(&mut host, None, "lobby confirm"), must_run, "the console was not warned");
    host.now += 5 * MINUTE;
    assert_eq!(session.command(&mut host, Some(ALICE), "lobby confirm"), must_run, "too late");
    assert_eq!(host.turned_on, 0);

    host.dialogs = true;
    host.told.clear();
    session.command(&mut host, Some(ALICE), "lobby");
    assert!(host.told.is_empty(), "a dialog needs no chat");
    host.now += 4 * MINUTE;
    assert_eq!(session.command(&mut host, Some(ALICE), "lobby confirm"), "Restarting the server...");
    assert_eq!(host.turned_on, 1);
    assert!(!session.lobby_mode(), "the running world stays as it is");
    assert!(requires_op(&parse("lobby").unwrap()) && requires_op(&parse("lobby confirm").unwrap()));

    // The console reads the warnings in the answer.
    assert!(session.command(&mut host, None, "lobby").contains("There is no way to recover lost data"));
    // Single player has the title screen's button instead.
    host.dedicated = false;
    session.command(&mut host, Some(ALICE), "lobby");
    session.command(&mut host, Some(ALICE), "lobby confirm");
    assert_eq!(host.turned_on, 1);
}

/// `level.dat` with only a name, packed by Python's gzip: a compound `Data` holding the string `LevelName`.
const TEMPLATE_NAMED: &str = "1f8b08000000000000ffe36260e0626071492c4964666029484c31606060601f764c0e064e9fd4b2d41cbfc4dc5406f143cb13a39d3cfddcfd630f2d4f53f04b2d5708cf2fca496160000003b8cac70d010000";
const NEW_WORLD_NAMED: &str = "1f8b08000000000000ffe36260e0626071492c4964666029484c31606060601f764c0e064e9fd4b2d41cbfc4dc54064ebfd47285f0fca29c140606005d826deaff000000";

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bingo-lobbymode-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, file: &str, content: &[u8]) {
    fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
    fs::write(root.join(file), content).unwrap();
}

#[test]
fn only_a_world_made_a_lobby_world_on_purpose_is_one() {
    let root = scratch("decide");
    let template = root.join("lobby_world");
    write(&template, "level.dat", &bytes(TEMPLATE_NAMED));
    write(&template, "dimensions/bingo/lobby/region/r.0.0.mca", b"region");
    write(&template, "datapacks/bingo/pack.mcmeta", b"{}");

    // An ordinary world, then the same world after an earlier build of the port copied the lobby's folders into it.
    let world = root.join("survival");
    write(&world, "level.dat", &bytes(NEW_WORLD_NAMED));
    assert!(!is_lobby_world(&world));
    install_into_world(&template, &world).unwrap();
    assert!(!is_lobby_world(&world), "the two folders alone say nothing");
    // A level.dat that cannot be read is no evidence.
    for damaged in [&b""[..], b"garbage", &bytes(TEMPLATE_NAMED)[..30]] {
        write(&world, "level.dat", damaged);
        assert!(!is_lobby_world(&world));
    }
    // The operator's confirmation.
    turn_on_lobby_mode(&template, &world).unwrap();
    assert!(is_lobby_world(&world));
    fs::remove_dir_all(world.join("datapacks/bingo")).unwrap();
    assert!(!is_lobby_world(&world), "a part is missing");
    // A template without the lobby turns nothing on.
    let other = root.join("other");
    write(&other, "level.dat", &bytes(NEW_WORLD_NAMED));
    assert!(turn_on_lobby_mode(&root.join("nowhere"), &other).is_err());
    assert!(!is_lobby_world(&other));

    // The BINGO! button's save: a new one, one renamed by its player, and one from before the marker.
    let saves = root.join("saves");
    assert_eq!(install(&template, &saves, "bingo"), Ok(Install::Created));
    let save = saves.join("bingo");
    write(&save, "level.dat", &bytes(NEW_WORLD_NAMED));
    assert!(is_lobby_world(&save), "the marker stays when the world is renamed");
    fs::remove_file(save.join("horizon-mod-data/bingo/lobby-mode")).unwrap();
    assert!(!is_lobby_world(&save));
    write(&save, "level.dat", &bytes(TEMPLATE_NAMED));
    assert!(is_lobby_world(&save));
    // The player's own world that happens to be called "bingo" is left as it is.
    let own = root.join("own");
    write(&own, "bingo/level.dat", &bytes(NEW_WORLD_NAMED));
    assert_eq!(install(&template, &own, "bingo"), Ok(Install::Exists));
    assert!(!is_lobby_world(&own.join("bingo")));
    fs::remove_dir_all(&root).unwrap();
}
