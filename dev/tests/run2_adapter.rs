//! The console command lines the game's own parser and sound rules have to accept (Horizon's command tree and
//! `PlaySoundCommand`).
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::types::Player;

#[derive(Default)]
struct Host {
    commands: Vec<String>,
}

impl ServerHost for Host {
    fn send(&mut self, _: u128, _: &str, _: Vec<u8>) {}
    fn tell(&mut self, _: u128, _: &str) {}
    fn broadcast(&mut self, _: &str) {}
    fn players(&self) -> Vec<Player> {
        vec![Player { uuid: 1, name: "Alice".to_string() }]
    }
    fn item_numeric_id(&self, item: &str) -> Option<i32> {
        Some(item.len() as i32)
    }
    fn command(&mut self, line: &str) {
        self.commands.push(line.to_string());
    }
}

/// A console `playsound` without a place plays at the overworld spawn, so only a player within 16 blocks of it hears it:
/// every sound line runs at its player. The sources are vanilla's names (`block`, not `blocks`).
#[test]
fn the_sounds_of_a_team_join_and_a_repeated_reroll_play_at_the_player_with_vanilla_source_names() {
    let mut host = Host::default();
    let mut session = Session::new(SessionOptions::default());
    session.command(&mut host, Some(1), "join red");
    session.command(&mut host, Some(1), "reroll");
    session.command(&mut host, Some(1), "reroll");
    let sounds: Vec<&String> = host.commands.iter().filter(|line| line.contains("playsound")).collect();
    assert_eq!(sounds.len(), 2, "{sounds:?}");
    assert_eq!(sounds[0], "execute at Alice run playsound minecraft:item.lodestone_compass.lock master Alice");
    assert!(
        sounds[1].starts_with("execute at Alice run playsound minecraft:entity.tnt.primed block Alice ~ ~ ~ "),
        "{sounds:?}"
    );
}
