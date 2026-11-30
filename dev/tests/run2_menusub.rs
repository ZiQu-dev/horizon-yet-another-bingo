//! The Features, More... and Customize pages of the lobby and their commands, played the way a player does it: the
//! panel tile through `lobby_scene::click_at`, the chest slot through `menu::click`, the command it yields through the
//! session, then a round with ticks and finds. Expected values are the original's (`Features.kt`, `ElytraService.kt`,
//! `NightVisionController.kt`, `GameRuleController.kt`, `SpawnService.kt`, `CardService.kt`).
use std::collections::HashMap;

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
}

impl FakeHost {
    fn take_commands(&mut self) -> Vec<String> {
        std::mem::take(&mut self.commands)
    }
}

impl ServerHost for FakeHost {
    fn send(&mut self, _: u128, _: &str, _: Vec<u8>) {}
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
