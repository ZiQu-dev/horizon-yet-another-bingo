//! Team members at the round's start (`SpawnService.teleportPlayer`): every member of a team goes to the team's block plus
//! their own offset inside it, and the teams stay apart on the ring. The expected offsets are the range of
//! `BingoTeam.Player.randomOffset` (`Random.nextDouble()` on x and z, so in `[0, 1)`).
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::ready::ReadyOptions;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::types::Player;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;

#[derive(Default)]
struct RecordingHost {
    online: Vec<Player>,
    commands: Vec<String>,
}

impl ServerHost for RecordingHost {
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
}

fn options() -> SessionOptions {
    SessionOptions {
        seed: 7,
        game: GameOptions { countdown_secs: 0, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: Some((25, 0)),
        ..SessionOptions::default()
    }
}

/// The offsets `(x, z)` of the relative teleport `execute at <first> run tp <name> ~x ~ ~z`.
fn teleport_offset(commands: &[String], first: &str, name: &str) -> Option<(f64, f64)> {
    let prefix = format!("execute at {first} run tp {name} ~");
    let line = commands.iter().find_map(|c| c.strip_prefix(&prefix))?;
    let mut parts = line.split(" ~ ~");
    let x: f64 = parts.next()?.parse().ok()?;
    let z: f64 = parts.next()?.trim_start_matches('~').parse().ok()?;
    Some((x + 0.5, z + 0.5))
}

#[test]
fn team_members_stand_on_the_team_block_at_their_own_offsets() {
    let mut host = RecordingHost {
        online: vec![
            Player { uuid: ALICE, name: "Alice".to_string() },
            Player { uuid: BOB, name: "Bob".to_string() },
            Player { uuid: CAROL, name: "Carol".to_string() },
        ],
        ..RecordingHost::default()
    };
    let mut session = Session::new(options());
    for p in host.online.clone() {
        session.on_join(&mut host, &p);
    }
    session.command(&mut host, Some(ALICE), "join red");
    session.command(&mut host, Some(CAROL), "join red");
    session.command(&mut host, Some(BOB), "join blue");
    host.commands.clear();
    assert_eq!(session.command(&mut host, Some(ALICE), "start"), "Starting the game...");

    // Carol is not sent to Alice's block with no offset: she has her own offset inside it.
    let alice = teleport_offset(&host.commands, "Alice", "Alice").expect("Alice is placed on the team block");
    let carol = teleport_offset(&host.commands, "Alice", "Carol").expect("Carol is placed on the team block");
    for (x, z) in [alice, carol] {
        assert!((0.0..1.0).contains(&x) && (0.0..1.0).contains(&z), "offset {x},{z} is inside the block");
    }
    assert_ne!(alice, carol, "two team members do not share an offset");
    assert!(!host.commands.iter().any(|c| c == "tp Carol Alice"), "Carol is not teleported onto Alice's block");

    // Each placed member's block becomes their spawn point.
    assert!(host.commands.iter().any(|c| c == "execute at Carol run spawnpoint Carol ~ ~ ~"));

    // The other team is spread to a different place on the ring.
    let spread_of = |name: &str| {
        host.commands
            .iter()
            .find(|c| c.contains("spreadplayers") && c.ends_with(name))
            .cloned()
    };
    assert_ne!(spread_of("Alice"), spread_of("Bob"), "the teams start at different places");
}
