//! Teams and ready, played as players do it, against the original's `TeamService`, `JoinCommand`, `ReadyService`,
//! `ReadyController` and `GameService.start`. 600 s countdown, 20 ticks per second.
use horizon_bingo::buf::{decode, encode};
use horizon_bingo::ready::SetReadyPacket;
use horizon_bingo::ready_update::ReadyUpdatePacket;
use horizon_bingo::server::commands::VoteChoice;
use horizon_bingo::server::game::GameOptions;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::lobby_scene::{self, Click};
use horizon_bingo::server::ready::{vote_id, ReadyOptions};
use horizon_bingo::server::session::{Session, SessionOptions};
use horizon_bingo::server::texts::Line;
use horizon_bingo::server::types::Player;

const ALICE: u128 = 1;
const BOB: u128 = 2;
const CAROL: u128 = 3;

#[derive(Default)]
struct FakeHost {
    online: Vec<Player>,
    operators: Vec<u128>,
    sent: Vec<(u128, String, Vec<u8>)>,
    told: Vec<(u128, String)>,
    commands: Vec<String>,
    titles: Vec<(u128, String, String)>,
}

impl ServerHost for FakeHost {
    fn send(&mut self, player: u128, path: &str, payload: Vec<u8>) {
        self.sent.push((player, path.to_string(), payload));
    }
    fn tell(&mut self, player: u128, line: &str) {
        self.told.push((player, line.to_string()));
    }
    fn tell_line(&mut self, player: u128, line: &Line) {
        self.told.push((player, line.render()));
    }
    fn show_title(&mut self, player: u128, title: &Line, subtitle: &Line, _color: Option<&str>) {
        self.titles.push((player, title.render(), subtitle.render()));
    }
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
    fn boss_bar(&mut self, _: u128, _: &str, _: &str, _: f32, _: bool) {}
    fn is_operator(&self, player: u128) -> bool {
        self.operators.contains(&player)
    }
}

struct Server {
    session: Session,
    host: FakeHost,
}

impl Server {
    fn new() -> Self {
        let options = SessionOptions {
            seed: 7,
            game: GameOptions { countdown_secs: 0, time_limit_secs: None },
            ready: ReadyOptions::default(),
            spread: None,
            ..SessionOptions::default()
        };
        Self { session: Session::new(options), host: FakeHost::default() }
    }

    fn connect(&mut self, uuid: u128, name: &str) {
        let player = Player { uuid, name: name.to_string() };
        self.host.online.push(player.clone());
        self.session.on_join(&mut self.host, &player);
    }

    fn run(&mut self, player: u128, line: &str) -> String {
        self.session.command(&mut self.host, Some(player), line)
    }

    /// A right click on a team's pad, as the adapter turns it into a command.
    fn pad(&mut self, player: u128, team: &str) -> String {
        let (_, pos) = lobby_scene::PADS.iter().find(|(key, _)| *key == team).copied().expect("a pad");
        let point = [pos[0] as f64 + 0.5, pos[1] as f64 + 0.5, pos[2] as f64 + 0.5];
        match lobby_scene::click_at(pos, point) {
            Some(Click::Join(team)) => self.run(player, &format!("join {team}")),
            other => panic!("the pad gave {other:?}"),
        }
    }

    /// The client's `set_ready_v2` (sneak and the card key, or a button of the end screen).
    fn packet(&mut self, player: u128, is_ready: bool, option_id: Option<u128>) {
        let payload = encode(|w| SetReadyPacket { is_ready, option_id }.write_v2(w));
        self.session.on_packet(&mut self.host, player, "set_ready_v2", &payload);
    }

    fn ticks(&mut self, n: u32) {
        for _ in 0..n {
            self.session.tick(&mut self.host);
        }
    }

    /// The latest ready packet the player got.
    fn ready_screen(&self, player: u128) -> ReadyUpdatePacket {
        let (_, _, payload) = self
            .host
            .sent
            .iter()
            .rev()
            .find(|(to, path, _)| *to == player && path == "ready_timer_update_v2")
            .expect("a ready packet");
        decode(payload, ReadyUpdatePacket::read_v2).expect("decodes")
    }

    fn playing(&self) -> bool {
        !self.session.is_pregame() && !self.session.is_postgame()
    }
}

fn two_on_teams() -> Server {
    let mut s = Server::new();
    s.connect(ALICE, "Alice");
    s.connect(BOB, "Bob");
    s.pad(ALICE, "bingo_red");
    s.pad(BOB, "bingo_blue");
    s
}

#[test]
fn a_spectator_can_ready_up_and_counts_towards_the_countdown() {
    let mut s = two_on_teams();
    s.connect(CAROL, "Carol");
    s.run(CAROL, "join spectators");
    assert_eq!(s.run(CAROL, "ready"), "Carol is ready!");
    // One of three ready: (1 - 1/3) * 600 s = 400 s.
    assert!((399_900..=400_100).contains(&s.ready_screen(ALICE).remaining_millis));
}

#[test]
fn the_countdown_waits_until_every_player_has_chosen_a_team() {
    let mut s = Server::new();
    s.connect(ALICE, "Alice");
    s.connect(BOB, "Bob");
    s.run(BOB, "join spectators");
    s.ticks(20);
    assert!(!s.ready_screen(ALICE).is_running, "Alice has not chosen");
    s.run(ALICE, "autoshuffle on");
    s.ticks(20);
    assert!(!s.ready_screen(ALICE).is_running, "auto shuffle does not stand in for choosing");
    s.pad(ALICE, "bingo_red");
    s.ticks(20);
    assert!(s.ready_screen(ALICE).is_running);
}

#[test]
fn changing_teams_keeps_ready_and_spectating_drops_it() {
    let mut s = two_on_teams();
    s.run(ALICE, "ready");
    s.pad(ALICE, "bingo_green");
    s.ticks(10);
    assert!(s.ready_screen(ALICE).is_ready);
    s.run(ALICE, "join spectators");
    s.ticks(10);
    assert!(!s.ready_screen(ALICE).is_ready);
}

#[test]
fn the_sneak_ready_packet_follows_the_command_rules_and_starts_the_game() {
    let mut s = two_on_teams();
    s.connect(CAROL, "Carol");
    s.packet(CAROL, true, None);
    assert_eq!(s.host.told.last().unwrap().0, CAROL);
    assert!(s.host.told.last().unwrap().1.starts_with("You cannot ready up without joining a team!"));
    s.pad(CAROL, "bingo_green");
    for player in [ALICE, BOB, CAROL] {
        s.packet(player, true, None);
    }
    s.ticks(2);
    assert!(s.playing(), "everyone ready starts the game at once");
}

#[test]
fn an_operator_taking_ready_back_clears_everyones_and_an_option_change_resets_the_timer() {
    let mut s = two_on_teams();
    s.connect(CAROL, "Carol");
    s.pad(CAROL, "bingo_green");
    s.host.operators.push(ALICE);
    s.run(ALICE, "ready");
    s.run(BOB, "ready");
    s.run(ALICE, "ready");
    assert_eq!(s.ready_screen(CAROL).ready_players, 0);
    s.run(BOB, "ready");
    s.ticks(400);
    s.run(ALICE, "goal lines 2");
    s.ticks(10);
    let screen = s.ready_screen(BOB);
    assert!(!screen.is_ready);
    assert!(screen.remaining_millis > 599_000, "the countdown began again: {}", screen.remaining_millis);
}

/// Two players on their teams in a game that Alice (an operator) started and ended.
fn ended_game(players: &[(u128, &str, &str)]) -> Server {
    let mut s = Server::new();
    for (uuid, name, team) in players {
        s.connect(*uuid, name);
        s.pad(*uuid, team);
    }
    s.run(ALICE, "start");
    s.ticks(5);
    s.run(ALICE, "end");
    s.ticks(5);
    assert!(s.session.is_postgame());
    s
}

const THREE: [(u128, &str, &str); 3] = [(ALICE, "Alice", "bingo_red"), (BOB, "Bob", "bingo_blue"), (CAROL, "Carol", "bingo_green")];

#[test]
fn a_split_vote_waits_for_the_countdown_and_then_takes_the_leading_one() {
    let mut s = ended_game(&THREE);
    s.ticks(100);
    assert!(!s.ready_screen(BOB).is_running, "the countdown waits for the first vote");
    assert_eq!(s.run(BOB, "ready lobby"), "Bob is ready!");
    s.run(CAROL, "ready next_round");
    s.ticks(10);
    // One of three ready for the leading vote (lobby, voted first): 400 s.
    let screen = s.ready_screen(ALICE);
    assert!(screen.is_running);
    assert!((399_000..=400_000).contains(&screen.remaining_millis), "{}", screen.remaining_millis);
    assert!(s.session.is_postgame());
    s.ticks(20 * 400);
    assert!(s.session.is_pregame(), "back in the lobby when the time is up");
}

#[test]
fn everyone_ready_in_postgame_runs_the_pending_vote_at_once_and_a_second_ready_takes_it_back() {
    let mut s = ended_game(&THREE[..2]);
    s.run(ALICE, "ready");
    assert!(s.ready_screen(BOB).is_running);
    assert_eq!(s.run(ALICE, "ready"), "Alice is no longer ready!");
    s.packet(ALICE, true, None);
    s.packet(BOB, true, None);
    assert!(s.playing(), "the default is the next round");
}

#[test]
fn spectators_count_in_the_postgame_vote() {
    let mut s = ended_game(&THREE[..2]);
    s.connect(CAROL, "Carol");
    s.run(ALICE, "ready lobby");
    s.run(BOB, "ready lobby");
    assert!(s.session.is_postgame(), "two of three: a third of the time is left");
    s.run(CAROL, "ready lobby");
    assert!(s.session.is_pregame());
}

#[test]
fn an_operators_vote_locks_the_choice_and_ready_cancel_stops_the_countdown() {
    let mut s = ended_game(&THREE);
    s.host.operators.push(ALICE);
    s.run(BOB, "ready lobby");
    s.run(ALICE, "ready next_round");
    let offered: Vec<i32> = s.ready_screen(BOB).vote_options.iter().map(|o| o.votes).collect();
    assert_eq!(offered, [1], "only the operator's option, and the others' votes are dropped");
    assert_eq!(s.ready_screen(ALICE).vote_options.len(), 3);
    assert_eq!(s.run(ALICE, "ready cancel"), "Cancelled the ready-up timer!");
    s.ticks(20 * 700);
    assert!(s.session.is_postgame());
    assert!(!s.ready_screen(BOB).is_running);
}

#[test]
fn joining_in_the_lobby_colours_the_name_at_once_and_a_return_to_the_lobby_clears_the_teams() {
    let mut s = Server::new();
    s.connect(ALICE, "Alice");
    s.pad(ALICE, "bingo_red");
    for line in ["team add bingo_red", "team modify bingo_red color red", "team join bingo_red Alice"] {
        assert!(s.host.commands.iter().any(|c| c == line), "{line}");
    }
    s.run(ALICE, "join spectators");
    assert!(s.host.commands.iter().any(|c| c == "team leave Alice"));

    let mut s = ended_game(&THREE[..2]);
    s.packet(ALICE, true, Some(vote_id(VoteChoice::ReturnToLobby)));
    s.run(BOB, "ready lobby");
    assert!(s.session.is_pregame());
    s.ticks(20);
    assert!(!s.ready_screen(ALICE).is_running, "nobody has a team any more");
    assert!(s.run(ALICE, "ready").starts_with("You cannot ready up"));
}

#[test]
fn the_next_round_keeps_the_teams() {
    let mut s = ended_game(&THREE[..2]);
    s.host.commands.clear();
    s.run(ALICE, "ready next_round");
    s.run(BOB, "ready next_round");
    s.ticks(5);
    assert!(s.playing());
    for line in ["team join bingo_red Alice", "team join bingo_blue Bob"] {
        assert!(s.host.commands.iter().any(|c| c == line), "{line}");
    }
}

#[test]
fn a_shuffle_and_an_operators_move_tell_the_moved_player() {
    let mut s = two_on_teams();
    s.host.operators.push(ALICE);
    assert_eq!(s.run(ALICE, "join green Bob"), "Moved player Bob onto team Green!");
    assert!(s.host.told.contains(&(BOB, "\u{27be} You have been moved to [Green Team]".to_string())), "{:?}", s.host.told);
    s.run(ALICE, "join spectators Bob");
    assert!(s.host.told.contains(&(BOB, "\u{27be} You have been moved to spectators".to_string())), "{:?}", s.host.told);
}

fn playing_three() -> Server {
    let mut s = Server::new();
    for (uuid, name, team) in THREE {
        s.connect(uuid, name);
        s.pad(uuid, team);
    }
    s.run(ALICE, "start");
    s.ticks(5);
    assert!(s.playing());
    s
}

#[test]
fn only_an_operator_may_join_a_team_once_the_game_runs() {
    let mut s = playing_three();
    s.connect(4, "Dan");
    assert_eq!(s.run(4, "join red"), "Cannot join a team - The game has already started!");
    s.host.operators.push(ALICE);
    s.host.commands.clear();
    assert_eq!(s.run(ALICE, "join red Dan"), "Moved player Dan onto team Red!");
    for line in ["team join bingo_red Dan", "gamemode survival Dan", "clear Dan", "tp Dan Alice"] {
        assert!(s.host.commands.iter().any(|c| c == line), "{line}: {:?}", s.host.commands);
    }
}

#[test]
fn a_team_emptied_during_the_round_stays_in_the_round_and_the_ranking() {
    let mut s = playing_three();
    s.host.commands.clear();
    assert_eq!(s.run(CAROL, "join spectators"), "You are now a spectator.");
    assert!(s.host.commands.iter().any(|c| c == "gamemode spectator Carol"));
    s.ticks(40);
    assert!(s.playing(), "the others play on");
    let rows = s.session.sidebar_rows(&s.host.online).expect("a sidebar");
    assert!(format!("{rows:?}").contains("Green"), "{rows:?}");
    let saved = s.session.snapshot_json();
    let mut restored = Server::new();
    restored.session.restore_from_json(&saved).expect("the round restores");
    assert!(format!("{:?}", restored.session.sidebar_rows(&s.host.online)).contains("Green"));
    s.host.sent.clear();
    s.run(ALICE, "end");
    s.ticks(2);
    let (_, _, payload) = s.host.sent.iter().find(|(to, path, _)| *to == ALICE && path.starts_with("game_over")).expect("the end screen");
    assert!(String::from_utf8_lossy(payload).contains("bingo_green"), "the empty team is ranked");
}

#[test]
fn the_ready_line_is_taken_off_every_screen_when_the_game_starts_and_resumes() {
    // Found live: the lobby's countdown stayed over the game. `ReadyController.onStateChange` sends a stopped timer.
    for countdown_secs in [0, 3] {
        let mut s = two_on_teams();
        s.session = Session::new(SessionOptions {
            game: GameOptions { countdown_secs, time_limit_secs: None },
            ..SessionOptions::default()
        });
        s.pad(ALICE, "bingo_red");
        s.pad(BOB, "bingo_blue");
        s.run(ALICE, "ready");
        assert!(s.ready_screen(BOB).is_running);
        s.run(ALICE, "start");
        s.ticks(20 * 12);
        assert!(s.playing());
        for player in [ALICE, BOB] {
            let screen = s.ready_screen(player);
            assert!(!screen.is_running && !screen.can_send_ready && screen.subtitle.is_none(), "{screen:?}");
        }
    }
    let mut s = ended_game(&THREE[..2]);
    s.run(ALICE, "ready keep_playing");
    s.run(BOB, "ready keep_playing");
    assert!(s.playing());
    assert!(!s.ready_screen(BOB).is_running);
    assert!(s.ready_screen(BOB).vote_options.is_empty());
}
