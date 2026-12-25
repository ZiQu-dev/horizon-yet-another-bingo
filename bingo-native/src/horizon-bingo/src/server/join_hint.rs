//! The join hint for a player who may configure the game: the original's `LobbyModeController.kt`. The player gets a
//! dialog when the client can show one, else the same lines in chat, then a link that hides the hint for good.
//!
//! A dedicated server's operator is pointed to Lobby Mode; a single player's operator to the title screen's Bingo
//! button. The port has no Lobby Mode, so the original's guard on it never holds, and the "Activate Lobby Mode" button
//! runs `/bingo lobby`, which the port does not have yet.
//!
//! The English is the original's `en_us` text under the same `bingo.installed.*` keys. A piece is sent as a translatable
//! component (its English as the fallback), so a client that has the translation shows it.
use super::host::ServerHost;
use super::prefs::{self, Setting};
use super::texts::Line;
use super::types::Player;
use crate::nbt::Nbt;

/// The original's `LOBBY_COMMAND` and `START_COMMAND`.
pub const LOBBY_COMMAND: &str = "/bingo lobby";
pub const START_COMMAND: &str = "/bingo start";
/// The original's `URL_WIKI_SERVER_SETUP` and `URL_WIKI_GETTING_STARTED`.
pub const URL_WIKI_SERVER_SETUP: &str = "https://horrific.dev/bingo/server-setup/";
pub const URL_WIKI_GETTING_STARTED: &str = "https://horrific.dev/bingo/getting-started/";
/// The link mark the original puts before a wiki link (`\uD83D\uDD17`).
const LINK_PREFIX: &str = "  \u{1F517} ";

/// Where the player plays: a dedicated server, or the single player world they opened (`server.isDedicated`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dedicated,
    Singleplayer,
}

/// One piece of a hint line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Text the client does not translate: the link mark's indent.
    Plain(&'static str),
    /// Translatable text.
    Tr(Line),
    /// Translatable, green and underlined, opens the URL on click.
    Link(Line, &'static str),
    /// Translatable, gray and underlined, runs the command on click.
    Run(Line, String),
}

/// Whether a joining player gets the hint: they may configure the game (`canUseLobbyCommand` on a dedicated server,
/// `CONFIGURE_GAME` in single player; the adapter passes the operator check) and they have not hidden it.
pub fn wanted(operator: bool, hidden: bool) -> bool {
    operator && !hidden
}

/// The hint's lines in the original's order (`createHints`).
pub fn lines(kind: Kind) -> Vec<Vec<Part>> {
    let mut out = vec![
        vec![Part::Tr(Line::new(
            "bingo.installed.survival_mode_1",
            "Yet Another Bingo is running in a very limited survival-friendly/SMP mode.",
            &[],
        ))],
        vec![Part::Tr(Line::new(
            "bingo.installed.survival_mode_2",
            "To enable the full functionality, you must opt into Lobby Mode. This will automatically start a new world after each game.",
            &[],
        ))],
    ];
    match kind {
        Kind::Dedicated => {
            out.push(vec![Part::Tr(Line::new(
                "bingo.installed.start_a_game_server",
                "Use '%s' to set up Lobby Mode, or '%s' to start a game here.",
                &[LOBBY_COMMAND, START_COMMAND],
            ))]);
            out.push(vec![
                Part::Plain(LINK_PREFIX),
                Part::Link(
                    Line::new("bingo.installed.server_setup_wiki", "Wiki: Server Setup", &[]),
                    URL_WIKI_SERVER_SETUP,
                ),
            ]);
        }
        Kind::Singleplayer => {
            out.push(vec![Part::Tr(Line::new(
                "bingo.installed.start_a_game_singleplayer",
                "Use the \"Bingo\" button on the title screen to create a singleplayer lobby, or type '%s' to start a game here.",
                &[START_COMMAND],
            ))]);
            out.push(vec![
                Part::Plain(LINK_PREFIX),
                Part::Link(
                    Line::new("bingo.installed.getting_started_wiki", "Wiki: Getting Started", &[]),
                    URL_WIKI_GETTING_STARTED,
                ),
            ]);
        }
    }
    out
}

/// The chat-only link that hides the hint from now on (`neverShowAgain`).
pub fn never_show_again() -> Vec<Part> {
    vec![
        Part::Plain("  > "),
        Part::Run(
            Line::new("bingo.installed.never_show_again", "Never show this again", &[]),
            prefs::click_command(Setting::HideLobbyPrompt, true),
        ),
    ]
}

/// The command a dialog's close button runs: the hide setting, with the checkbox's value (`$(never_show_again)`).
fn close_template() -> String {
    format!("/bingo prefs {} $(never_show_again)", Setting::HideLobbyPrompt.word())
}

fn text_nbt(parts: &[Part]) -> Nbt {
    match parts {
        [single] => part_nbt(single),
        _ => Nbt::compound(vec![
            ("text", Nbt::string("")),
            ("extra", Nbt::list(parts.iter().map(part_nbt).collect())),
        ]),
    }
}

fn part_nbt(part: &Part) -> Nbt {
    match part {
        Part::Plain(text) => Nbt::compound(vec![("text", Nbt::string(text))]),
        Part::Tr(line) => translate_nbt(line, Vec::new()),
        Part::Link(line, url) => translate_nbt(line, click_style("green", "open_url", url)),
        Part::Run(line, command) => translate_nbt(line, click_style("gray", "run_command", command)),
    }
}

fn click_style(color: &str, action: &str, value: &str) -> Vec<(&'static str, Nbt)> {
    vec![
        ("color", Nbt::string(color)),
        ("underlined", Nbt::Byte(1)),
        (
            "clickEvent",
            Nbt::compound(vec![("action", Nbt::string(action)), ("value", Nbt::string(value))]),
        ),
    ]
}

fn translate_nbt(line: &Line, style: Vec<(&'static str, Nbt)>) -> Nbt {
    let mut entries = vec![
        ("translate", Nbt::string(line.key)),
        ("fallback", Nbt::string(&line.render())),
    ];
    if !line.args.is_empty() {
        entries.push(("with", Nbt::list(line.args.iter().map(|arg| Nbt::string(arg)).collect())));
    }
    entries.extend(style);
    Nbt::compound(entries)
}

/// A button: its label and what it does.
fn button(label: Line, action: Nbt) -> Nbt {
    Nbt::compound(vec![
        ("label", text_nbt(&[Part::Tr(label)])),
        ("action", action),
    ])
}

fn run_command(command: &str) -> Nbt {
    Nbt::compound(vec![
        ("type", Nbt::string("minecraft:run_command")),
        ("command", Nbt::string(command)),
    ])
}

fn dynamic_run_command(template: &str) -> Nbt {
    Nbt::compound(vec![
        ("type", Nbt::string("minecraft:dynamic/run_command")),
        ("template", Nbt::string(template)),
    ])
}

/// The hint as a dialog: a multi-action dialog on a dedicated server, a notice in single player
/// (`createHintsDialog`). Its checkbox is `never_show_again`, read by the close button.
pub fn dialog(kind: Kind) -> Nbt {
    let body: Vec<Nbt> = lines(kind)
        .iter()
        .map(|parts| {
            Nbt::compound(vec![
                ("type", Nbt::string("minecraft:plain_message")),
                ("contents", text_nbt(parts)),
                ("width", Nbt::Int(200)),
            ])
        })
        .collect();
    let checkbox = Nbt::compound(vec![
        ("type", Nbt::string("minecraft:boolean")),
        ("key", Nbt::string("never_show_again")),
        ("label", text_nbt(&[Part::Tr(Line::new("bingo.installed.never_show_again", "Never show this again", &[]))])),
        ("initial", Nbt::Byte(0)),
        ("on_true", Nbt::string("true")),
        ("on_false", Nbt::string("false")),
    ]);
    let close = button(
        Line::new("bingo.gui.close", "Close", &[]),
        dynamic_run_command(&close_template()),
    );
    let mut entries = vec![
        (
            "title",
            text_nbt(&[Part::Tr(Line::new("bingo.full_name", "Yet Another Bingo", &[]))]),
        ),
        ("body", Nbt::list(body)),
        ("inputs", Nbt::list(vec![checkbox])),
        ("can_close_with_escape", Nbt::Byte(1)),
        ("pause", Nbt::Byte(0)),
        ("after_action", Nbt::string("close")),
    ];
    match kind {
        Kind::Dedicated => {
            entries.insert(0, ("type", Nbt::string("minecraft:multi_action")));
            entries.push((
                "actions",
                Nbt::list(vec![button(
                    Line::new("bingo.installed.activate_lobby_mode", "Activate Lobby Mode", &[]),
                    run_command(LOBBY_COMMAND),
                )]),
            ));
            entries.push(("exit_action", close));
            entries.push(("columns", Nbt::Int(2)));
        }
        Kind::Singleplayer => {
            entries.insert(0, ("type", Nbt::string("minecraft:notice")));
            entries.push(("action", close));
        }
    }
    Nbt::compound(entries)
}

/// The chat line as `tellraw` takes it: a JSON list of its pieces.
pub fn tellraw_json(parts: &[Part]) -> String {
    let mut out = String::new();
    write_json(&Nbt::list(parts.iter().map(part_nbt).collect()), &mut out);
    out
}

fn write_json(value: &Nbt, out: &mut String) {
    match value {
        Nbt::Compound(entries) => {
            out.push('{');
            for (i, (key, item)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
        Nbt::List { items, .. } => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Nbt::String(text) => write_string(text, out),
        // The only bytes here are the flags of a component, which JSON writes as booleans.
        Nbt::Byte(flag) => out.push_str(if *flag != 0 { "true" } else { "false" }),
        _ => out.push_str("null"),
    }
}

fn write_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Sends the hint to a player: a dialog if the client shows one, else the lines and the hide link in chat, in order
/// (`sendLobbyModeHints`, `sendLocalSingleplayerHints`). Chat goes through `tellraw` so it keeps that order.
pub fn send(host: &mut dyn ServerHost, player: &Player, kind: Kind) {
    if host.show_dialog(player.uuid, &dialog(kind)) {
        return;
    }
    let chat = lines(kind).into_iter().chain(std::iter::once(never_show_again()));
    for parts in chat {
        host.command(&format!("tellraw {} {}", player.name, tellraw_json(&parts)));
    }
}
