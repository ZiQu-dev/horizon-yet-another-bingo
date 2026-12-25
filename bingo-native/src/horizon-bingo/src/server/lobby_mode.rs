//! Lobby Mode (the original's `state.isLobbyMode`): a property of the world. In a lobby world a start resets the vanilla
//! dimensions and every player's things; in any other world ("survival mode") a game is played where the players are, and
//! nothing of theirs is touched.
//!
//! This file has the two parts that belong to no other: `/bingo lobby` with its confirmation (`LobbyCommand.kt`,
//! `LobbyModeService.kt`), and `command_allowed`, the adapter's own guard. The guard does not ask the session: outside
//! Lobby Mode it lets through only the console commands a survival game needs, and refuses every other one.
use std::collections::HashMap;

use super::commands::Command;
use super::hidden_consume::CardMode;
use super::host::ServerHost;
use super::join_hint::LOBBY_COMMAND;
use super::map_items::CARD_ITEMS;
use super::options::Toggle;
use super::sidebar::OBJECTIVE;
use super::texts::{self, Line, Span};
use crate::nbt::Nbt;

/// `CONFIRM_COMMAND`.
pub const CONFIRM_COMMAND: &str = "/bingo lobby confirm";
/// How long after the warnings the confirmation is taken.
const CONFIRM_WITHIN_MS: i64 = 5 * 60 * 1000;
/// The original's `emptyUuid`: the console's entry among the warned.
const CONSOLE: u128 = 0;

/// Whether the console command `line` may run in a world that is not a lobby world. An allow list: a command nobody
/// thought of is refused.
pub fn command_allowed(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    match words.as_slice() {
        ["tellraw" | "title" | "playsound" | "give", _, _, ..] => true,
        ["execute", "at", _, "run", "playsound", _, _, ..] => true,
        ["team", "add" | "modify" | "remove" | "join", team, ..] => team.starts_with("bingo_"),
        ["team", "leave", _] => true,
        ["effect", "give" | "clear", _, "night_vision", ..] => true,
        // The mod's own map items only.
        ["clear", _, items] => *items == CARD_ITEMS,
        ["item", "replace", "entity", _, "armor.chest", "with", item] => {
            item.starts_with("minecraft:elytra[") && item.contains("bingo_elytra:1b")
        }
        ["scoreboard", "objectives", "add" | "remove" | "modify", objective, ..] => *objective == OBJECTIVE,
        ["scoreboard", "objectives", "setdisplay", slot, objective] => {
            slot.starts_with("sidebar.team.") && *objective == OBJECTIVE
        }
        ["scoreboard", "players", "set" | "reset", _, objective, ..] => *objective == OBJECTIVE,
        ["scoreboard", "players", "display", "name" | "numberformat", _, objective, ..] => *objective == OBJECTIVE,
        _ => false,
    }
}

/// The commands the original offers only with `hasLobby()`, and the port's own settings of what is not touched outside the
/// lobby (keep inventory, the recipes).
pub fn needs_lobby(command: &Command) -> bool {
    matches!(
        command,
        Command::Reset
            | Command::Resume
            | Command::Ready
            | Command::ReadyCancel
            | Command::Vote(_)
            | Command::Spectator
            | Command::SpawnDistance(_)
            | Command::CardMode(CardMode::ConsumeItems, _)
            | Command::CardModeToggle(CardMode::ConsumeItems)
            | Command::Toggle(Toggle::Pvp | Toggle::KeepInventory | Toggle::NightVision | Toggle::UnlockRecipes, _)
    )
}

/// `/bingo lobby`: who has read the warnings, and when (`LobbyModeService.readWarnings`).
#[derive(Debug, Default)]
pub struct LobbyPrompt {
    warned: HashMap<u128, i64>,
}

impl LobbyPrompt {
    /// Shows the warnings, in a dialog when the client has one, and remembers that they were shown. The console reads them
    /// in the answer.
    pub fn warn(&mut self, host: &mut dyn ServerHost, player: Option<u128>) -> String {
        self.warned.insert(player.unwrap_or(CONSOLE), host.now_ms());
        let lines = chat_warnings();
        let Some(uuid) = player else {
            return lines.iter().map(|line| line.iter().map(Span::plain).collect()).collect::<Vec<String>>().join("\n");
        };
        if !host.show_dialog(uuid, &dialog()) {
            for line in &lines {
                host.tell_spans(uuid, line);
            }
        }
        String::new()
    }

    /// Whether the caller was warned in the last five minutes. The warning is used up.
    pub fn accept(&mut self, player: Option<u128>, now_ms: i64) -> bool {
        self.warned
            .remove(&player.unwrap_or(CONSOLE))
            .is_some_and(|at| (0..CONFIRM_WITHIN_MS).contains(&now_ms.saturating_sub(at)))
    }
}

/// `getWarnings`: the three warnings, with an empty line before the last.
fn warnings() -> [Option<Line>; 4] {
    let [first, second, third] = texts::lobby_warnings();
    [Some(first), Some(second), None, Some(third)]
}

fn gold(line: Option<Line>) -> Vec<Span> {
    line.map(|line| Span::translate(line.key, line.template, Vec::new()).in_color("gold")).into_iter().collect()
}

/// `getCommandWarnings`: the warnings between empty lines, then the command that confirms them.
fn chat_warnings() -> Vec<Vec<Span>> {
    let confirm = texts::lobby_warning_confirm(CONFIRM_COMMAND);
    let confirm = Span::translate(confirm.key, confirm.template, vec![Span::text(CONFIRM_COMMAND)]).in_color("gray");
    let mut lines = vec![Vec::new()];
    lines.extend(warnings().map(gold));
    lines.extend([Vec::new(), vec![confirm]]);
    lines
}

fn translated(key: &str, english: &str, color: Option<&str>) -> Nbt {
    let mut entries = vec![("translate", Nbt::string(key)), ("fallback", Nbt::string(english))];
    if let Some(color) = color {
        entries.push(("color", Nbt::string(color)));
    }
    Nbt::compound(entries)
}

/// `createLobbyDialog`: the warnings with Yes, which runs the confirmation, and No, which does nothing.
pub fn dialog() -> Nbt {
    let body = warnings()
        .into_iter()
        .map(|line| {
            let contents = match line {
                Some(line) => translated(line.key, line.template, Some("gold")),
                None => Nbt::compound(vec![("text", Nbt::string(""))]),
            };
            Nbt::compound(vec![
                ("type", Nbt::string("minecraft:plain_message")),
                ("contents", contents),
                ("width", Nbt::Int(200)),
            ])
        })
        .collect();
    let confirm = Nbt::compound(vec![
        ("type", Nbt::string("minecraft:run_command")),
        ("command", Nbt::string(CONFIRM_COMMAND)),
    ]);
    Nbt::compound(vec![
        ("type", Nbt::string("minecraft:confirmation")),
        ("title", translated("bingo.full_name", "Yet Another Bingo", None)),
        ("body", Nbt::list(body)),
        ("can_close_with_escape", Nbt::Byte(1)),
        ("pause", Nbt::Byte(0)),
        ("after_action", Nbt::string("close")),
        ("yes", Nbt::compound(vec![("label", translated("gui.yes", "Yes", None)), ("action", confirm)])),
        ("no", Nbt::compound(vec![("label", translated("gui.no", "No", None))])),
    ])
}

/// The refusal of a confirmation without the warnings.
pub fn must_run() -> Line {
    texts::lobby_must_run(LOBBY_COMMAND)
}
