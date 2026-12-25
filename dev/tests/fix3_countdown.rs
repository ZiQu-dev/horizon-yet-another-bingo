//! The start countdown locks the players' actions (`CountdownController.shouldPreventActions`): from the start until the
//! game plays, use, attack and interact are cancelled. Before the start and once the game plays, they are not.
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

    fn command(&mut self, _line: &str) {}
}

fn options(countdown_secs: i32) -> SessionOptions {
    SessionOptions {
        seed: 7,
        game: GameOptions { countdown_secs, time_limit_secs: None },
        ready: ReadyOptions::default(),
        spread: None,
        ..SessionOptions::default()
    }
}

#[test]
fn actions_are_locked_from_the_start_until_the_game_plays() {
    let mut host = FakeHost::default();
    let mut session = Session::new(options(5));
    host.online = vec![Player { uuid: ALICE, name: "Alice".to_string() }, Player { uuid: BOB, name: "Bob".to_string() }];
    for p in host.online.clone() {
        session.on_join(&mut host, &p);
    }
    assert!(session.command(&mut host, Some(ALICE), "join red").starts_with("Moved player"));
    assert!(session.command(&mut host, Some(BOB), "join blue").starts_with("Moved player"));
    assert!(!session.prevents_actions(), "nothing is locked before the start");

    assert_eq!(session.command(&mut host, Some(ALICE), "start"), "Starting the game...");
    assert!(session.prevents_actions(), "the countdown locks the actions");

    // Five seconds of countdown after its delay: the lock ends well before 1000 ticks.
    let mut ticks = 0;
    while session.prevents_actions() && ticks < 1000 {
        session.tick(&mut host);
        ticks += 1;
    }
    assert!(!session.prevents_actions(), "the lock ends when the game plays");
    assert!(ticks >= 100, "the lock held through the countdown's delay, ended after {ticks} ticks");
}
