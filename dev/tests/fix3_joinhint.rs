//! The join hint (the original's `LobbyModeController`): who gets it, the dialog a client shows, and the chat lines
//! sent when it cannot. The expected texts are the original's `en_us` lines and commands.
use horizon_bingo::nbt::Nbt;
use horizon_bingo::server::host::ServerHost;
use horizon_bingo::server::join_hint::{self, Kind};
use horizon_bingo::server::types::Player;

#[derive(Default)]
struct Fake {
    dialog_ok: bool,
    dialogs: Vec<(u128, Nbt)>,
    commands: Vec<String>,
}

impl ServerHost for Fake {
    fn send(&mut self, _: u128, _: &str, _: Vec<u8>) {}
    fn tell(&mut self, _: u128, _: &str) {}
    fn broadcast(&mut self, _: &str) {}
    fn players(&self) -> Vec<Player> {
        Vec::new()
    }
    fn item_numeric_id(&self, _: &str) -> Option<i32> {
        None
    }
    fn command(&mut self, line: &str) {
        self.commands.push(line.to_owned());
    }
    fn show_dialog(&mut self, player: u128, dialog: &Nbt) -> bool {
        self.dialogs.push((player, dialog.clone()));
        self.dialog_ok
    }
}

fn text<'a>(nbt: Option<&'a Nbt>) -> &'a str {
    match nbt {
        Some(Nbt::String(value)) => value.as_str(),
        other => panic!("expected a string, got {other:?}"),
    }
}

fn ada() -> Player {
    Player { uuid: 7, name: "Ada".to_owned() }
}

#[test]
fn an_operator_is_asked_unless_the_prompt_is_hidden() {
    assert!(join_hint::wanted(true, false));
    assert!(!join_hint::wanted(true, true), "a player who hid the prompt gets nothing");
    assert!(!join_hint::wanted(false, false), "a player who cannot configure the game gets nothing");
}

#[test]
fn a_dedicated_server_shows_the_lobby_dialog_with_its_button_and_hide_checkbox() {
    let mut host = Fake { dialog_ok: true, ..Fake::default() };
    join_hint::send(&mut host, &ada(), Kind::Dedicated);

    assert!(host.commands.is_empty(), "a dialog that opens sends no chat");
    let (uuid, dialog) = &host.dialogs[0];
    assert_eq!(*uuid, 7);
    assert_eq!(text(dialog.get("type")), "minecraft:multi_action");
    assert_eq!(text(dialog.get("title").and_then(|t| t.get("fallback"))), "Yet Another Bingo");

    let Some(Nbt::List { items: actions, .. }) = dialog.get("actions") else {
        panic!("a multi-action dialog lists its buttons");
    };
    assert_eq!(actions.len(), 1);
    let action = actions[0].get("action").expect("the button's action");
    assert_eq!(text(action.get("type")), "minecraft:run_command");
    assert_eq!(text(action.get("command")), "/bingo lobby");

    let exit = dialog.get("exit_action").and_then(|b| b.get("action")).expect("the close button");
    assert_eq!(text(exit.get("type")), "minecraft:dynamic/run_command");
    assert_eq!(text(exit.get("template")), "/bingo prefs hide_lobby_prompt $(never_show_again)");
}

#[test]
fn a_single_player_operator_gets_a_notice_with_only_a_close_button() {
    let mut host = Fake { dialog_ok: true, ..Fake::default() };
    join_hint::send(&mut host, &ada(), Kind::Singleplayer);

    let (_, dialog) = &host.dialogs[0];
    assert_eq!(text(dialog.get("type")), "minecraft:notice");
    assert!(dialog.get("actions").is_none(), "a notice has no lobby button");
    assert!(dialog.get("action").is_some(), "a notice has its close button");
}

#[test]
fn without_a_dialog_the_same_lines_go_to_chat_in_order_ending_with_the_hide_link() {
    let mut host = Fake::default();
    join_hint::send(&mut host, &ada(), Kind::Dedicated);

    assert_eq!(host.commands.len(), 5, "two survival lines, start a game, the wiki link, never show again");
    assert!(host.commands.iter().all(|line| line.starts_with("tellraw Ada [")));
    // The start line's English, with the two commands the original puts in it.
    assert!(host.commands[2].contains(r#""fallback":"Use '/bingo lobby' to set up Lobby Mode, or '/bingo start' to start a game here.""#));
    assert!(host.commands[3].contains(r#""value":"https://horrific.dev/bingo/server-setup/""#));
    assert!(host.commands[4].contains(r#""value":"/bingo prefs hide_lobby_prompt true""#));
}
