//! Chat command parsing for the bingo game. Pure: the input is the text after the `bingo` word, and the caller decides
//! who may run the result (see [`requires_op`]). Command and keyword words ignore case; team names are kept as typed.

use super::difficulty;
use super::hidden_consume::CardMode;
use super::kit::{self, KitCommand};
use super::multicard::{StalemateBehavior, WinCondition};
use super::options::{EndWhen, Goal, Mode, Toggle};
use super::prefs::Setting;
use super::teams::PRESETS as TEAM_PRESETS;

/// One parsed command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help,
    Status,
    Start { ignore_warnings: bool },
    /// `start allow_spectators`: players on no team watch (the original's sneak click on START); every other warning
    /// still stops the start.
    StartSpectators,
    End,
    Reset,
    /// `defaults`: every round rule back to its default, before the game starts.
    Defaults,
    ShuffleTeams(usize),
    Join(String),
    /// `join <team> <player>`: moves another player (operators).
    JoinPlayer(String, String),
    Spectator,
    Ready,
    ReadyCancel,
    /// Limit in minutes, or `None` for `off`.
    TimeLimit(Option<u32>),
    Card,
    /// `goal lines|items <n>` or `goal full_card`.
    Goal(Goal),
    /// `mode standard|inventory|lockout`, or `mode lockout|inventory [on]`.
    Mode(Mode),
    /// `mode lockout|inventory on`: that flag on, the other one kept (the original's two flags are independent).
    ModeOn(Mode),
    /// `mode lockout|inventory off`: back to standard, but only when that mode is the current one (the original's
    /// per-mode toggle leaves the other modes alone).
    ModeOff(Mode),
    /// `mode hidden_items on|off` or `mode consume_items on|off`: the card flag, on (true) or off (false).
    CardMode(CardMode, bool),
    /// `mode hidden_items` or `mode consume_items` with no value: flips the flag (`executesToggle`).
    CardModeToggle(CardMode),
    /// `endwhen never|first_win|all_win` or `endwhen teams_win <n>`.
    EndWhen(EndWhen),
    /// `pvp`, `keepinventory`, `elytra` or `nightvision`, with `on` (true) or `off` (false).
    Toggle(Toggle, bool),
    /// Distance between team spawns in chunks, 0 or more (the original's `spawn_distance` has no cap).
    SpawnDistance(u32),
    /// `playto cards <n>`, `playto infinite` or `playto replace_goals`: the win condition.
    PlayTo(WinCondition),
    /// `stalemate end_game|reroll_card|do_nothing`: what a stalemate does.
    Stalemate(StalemateBehavior),
    /// Show the current round options.
    Options,
    /// A player's vote at the end of a round.
    Vote(VoteChoice),
    /// Extends a round that has reached its end.
    Resume,
    /// Your own game statistics.
    Stats,
    /// `difficulty <easy|medium|hard|extreme|impossible>` or `difficulty <S> <A> <B> <C> <D>`: the tier counts of the card.
    Difficulty([usize; 5]),
    /// `reroll`: a new seed for the card, before the game starts.
    Reroll,
    /// `teams <n>`: how many teams the auto shuffle makes.
    TeamCount(usize),
    /// Another online player's game statistics (`stats <player>`, operators only).
    StatsOf(String),
    /// The lobby menu (a chest). Opened for a player by the mod's adapter; a console has no chest.
    Menu,
    /// `kit`, `kit add <item> [count]`, `kit remove <item>` or `kit clear`: the starting kit of team players.
    Kit(KitCommand),
    /// `book`: the tutorial book, for a player (only when `lobby_tutorial_book` is off, as the original).
    Book,
    /// `prefs <setting> [on|off]`: a player's own setting, the value given or its opposite (`None`).
    Prefs { setting: Setting, value: Option<bool> },
    /// `coords [message]`: saves the player's position in the team's list and sends it to the team, with the message
    /// when there is one (the original's `/coords`).
    Coords(Option<String>),
    /// `coords list`: the team's saved coordinates.
    CoordsList,
    /// `lobby`: the warnings before Lobby Mode; in a lobby world, back to the lobby as `reset`.
    Lobby,
    /// `lobby confirm`: turns Lobby Mode on for a dedicated server's world.
    LobbyConfirm,
}

/// The answer to the end-of-round vote: play another round, keep playing, or return to the lobby.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoteChoice {
    NextRound,
    KeepPlaying,
    ReturnToLobby,
}

const USAGE: &str = "start [ignore_warnings] | end | reset | defaults | shuffleteams <n> | join <team> | spectator | ready [cancel] | timelimit <minutes|off> | card | status | goal lines <n>|items <n>|full_card | mode standard|inventory|lockout|hidden_items on|off|consume_items on|off | endwhen never|first_win|all_win|teams_win <n> | pvp on|off | keepinventory on|off | elytra on|off | nightvision on|off | unlockrecipes on|off | spawndistance <chunks> | playto cards <n>|infinite|replace_goals | stalemate end_game|reroll_card|do_nothing | options | vote next|keep|lobby | resume | stats [player] | difficulty easy|medium|hard|extreme|impossible | difficulty <S> <A> <B> <C> <D> | reroll | teams <n> | autoshuffle on|off | objectives on|off | menu | kit | kit add <item> [count] | kit remove <item> | kit clear | book | prefs <setting> [on|off] | coords [list|<message>] | lobby [confirm]";

/// The original's `integer("chunks", min = 0)` is a Brigadier integer, so the top is `Int.MAX_VALUE`.
/// `BingoGoal.MAX_LINES` of the original.
const MAX_LINES: u32 = 11;

const SPAWN_DISTANCE_MAX: u32 = i32::MAX as u32;

/// The original nests the round settings under `options <name>` with snake_case names (`BingoOptionsCommands.kt`).
/// These are the port's flat names for them, so that both spellings are accepted.
const OPTIONS_NAMES: [(&str, &str); 8] = [
    ("play_to", "playto"),
    ("end_when", "endwhen"),
    ("stalemate", "stalemate"),
    ("pvp", "pvp"),
    ("elytra", "elytra"),
    ("night_vision", "nightvision"),
    ("keep_inventory", "keepinventory"),
    ("spawn_distance", "spawndistance"),
];

/// The list of commands, for replies to a bad command.
pub fn usage() -> String {
    USAGE.to_string()
}

/// Parses one command line (the text after `bingo`). An empty line is `Help`.
pub fn parse(line: &str) -> Result<Command, String> {
    let mut words: Vec<&str> = line.split_whitespace().collect();
    // `bingo options ...` typed as part of the line: a leading `bingo` word before another word is the command root and
    // is skipped. `bingo` alone stays an unknown command.
    if words.len() > 1 && words[0].eq_ignore_ascii_case("bingo") {
        words.remove(0);
    }
    let mut words = words.into_iter();
    let Some(name) = words.next() else {
        return Ok(Command::Help);
    };
    let args: Vec<&str> = words.collect();
    // The original's `options <name> ...` spelling: the same command as the flat name (`options end_when never` is
    // `endwhen never`). `options preview_card` is only in this spelling. A bare `options` still shows the options.
    if name.eq_ignore_ascii_case("options") {
        if let Some((sub, rest)) = args.split_first() {
            let sub = sub.to_lowercase();
            if sub == "preview_card" {
                return parse_toggle("options preview_card", Toggle::PreviewCard, rest);
            }
            if let Some((_, flat)) = OPTIONS_NAMES.iter().find(|(nested, _)| *nested == sub) {
                let mut line = flat.to_string();
                for word in rest {
                    line.push(' ');
                    line.push_str(word);
                }
                return parse(&line);
            }
            return Err("'options' takes no arguments.".to_string());
        }
    }
    match name.to_lowercase().as_str() {
        "help" => no_args(name, &args, Command::Help),
        "status" => no_args(name, &args, Command::Status),
        "end" => no_args(name, &args, Command::End),
        "reset" => no_args(name, &args, Command::Reset),
        "defaults" => no_args(name, &args, Command::Defaults),
        "spectator" => no_args(name, &args, Command::Spectator),
        "card" => no_args(name, &args, Command::Card),
        "reroll" => no_args(name, &args, Command::Reroll),
        "difficulty" => difficulty::parse_args(&args).map(Command::Difficulty),
        "teams" => match args.as_slice() {
            [] => Err(format!("Usage: teams <n> (1 to {})", TEAM_PRESETS.len())),
            [value] => match value.parse::<usize>() {
                Ok(teams) if (1..=TEAM_PRESETS.len()).contains(&teams) => Ok(Command::TeamCount(teams)),
                _ => Err(format!("teams needs a whole number of teams from 1 to {}, got '{value}'", TEAM_PRESETS.len())),
            },
            _ => Err(format!("Too many arguments for 'teams'. Usage: teams <n> (1 to {})", TEAM_PRESETS.len())),
        },
        "autoshuffle" => parse_toggle(name, Toggle::AutoShuffle, &args),
        "objectives" => parse_toggle(name, Toggle::Objectives, &args),
        "stats" => match args.as_slice() {
            [] => Ok(Command::Stats),
            [player] => Ok(Command::StatsOf(player.to_string())),
            _ => Err("Too many arguments for 'stats'. Usage: stats [player]".to_string()),
        },
        "menu" => no_args(name, &args, Command::Menu),
        "book" => no_args(name, &args, Command::Book),
        "coords" => Ok(match args.as_slice() {
            [] => Command::Coords(None),
            ["list"] => Command::CoordsList,
            words => Command::Coords(Some(words.join(" "))),
        }),
        "prefs" => parse_prefs(&args),
        "options" => no_args(name, &args, Command::Options),
        "resume" => no_args(name, &args, Command::Resume),
        "lobby" => match args.as_slice() {
            [] => Ok(Command::Lobby),
            [option] if option.eq_ignore_ascii_case("confirm") => Ok(Command::LobbyConfirm),
            _ => Err("Usage: lobby [confirm]".to_string()),
        },
        "start" => match args.as_slice() {
            [] => Ok(Command::Start { ignore_warnings: false }),
            [option] if option.eq_ignore_ascii_case("ignore_warnings") => Ok(Command::Start { ignore_warnings: true }),
            [option] if option.eq_ignore_ascii_case("allow_spectators") => Ok(Command::StartSpectators),
            [option] => Err(format!("Unknown option '{option}' for start. Usage: start [ignore_warnings]")),
            _ => Err("Too many arguments for 'start'. Usage: start [ignore_warnings]".to_string()),
        },
        "ready" => match args.as_slice() {
            [] => Ok(Command::Ready),
            [option] if option.eq_ignore_ascii_case("cancel") => Ok(Command::ReadyCancel),
            // The original's postgame votes (`ReadyCommand`).
            [option] if option.eq_ignore_ascii_case("next_round") => Ok(Command::Vote(VoteChoice::NextRound)),
            [option] if option.eq_ignore_ascii_case("keep_playing") => Ok(Command::Vote(VoteChoice::KeepPlaying)),
            [option] if option.eq_ignore_ascii_case("lobby") => Ok(Command::Vote(VoteChoice::ReturnToLobby)),
            [option] => Err(format!("Unknown option '{option}' for ready. Usage: ready [cancel]")),
            _ => Err("Too many arguments for 'ready'. Usage: ready [cancel]".to_string()),
        },
        "shuffleteams" => match args.as_slice() {
            [] => Err("Usage: shuffleteams <n>".to_string()),
            [count] => match count.parse::<usize>() {
                Ok(teams) if teams >= 1 => Ok(Command::ShuffleTeams(teams)),
                _ => Err(format!("shuffleteams needs a whole number of at least 1, got '{count}'")),
            },
            _ => Err("Too many arguments for 'shuffleteams'. Usage: shuffleteams <n>".to_string()),
        },
        "join" => match args.as_slice() {
            [] => Err("Usage: join <team>".to_string()),
            [team] => Ok(Command::Join(team.to_string())),
            [team, player] => Ok(Command::JoinPlayer(team.to_string(), player.to_string())),
            _ => Err("Too many arguments for 'join'. Usage: join <team> [player]".to_string()),
        },
        "timelimit" => match args.as_slice() {
            [] => Err("Usage: timelimit <minutes|off>".to_string()),
            [value] if value.eq_ignore_ascii_case("off") => Ok(Command::TimeLimit(None)),
            [value] => match value.parse::<u32>() {
                Ok(minutes) if minutes >= 1 => Ok(Command::TimeLimit(Some(minutes))),
                _ => Err(format!("timelimit needs a number of minutes of at least 1, or 'off', got '{value}'")),
            },
            _ => Err("Too many arguments for 'timelimit'. Usage: timelimit <minutes|off>".to_string()),
        },
        "goal" => parse_goal(&args),
        "mode" => match args.as_slice() {
            [] => Err("Usage: mode standard|inventory|lockout".to_string()),
            [kind] if kind.eq_ignore_ascii_case("hidden_items") => Ok(Command::CardModeToggle(CardMode::HiddenItems)),
            [kind] if kind.eq_ignore_ascii_case("consume_items") => Ok(Command::CardModeToggle(CardMode::ConsumeItems)),
            [kind, value] if kind.eq_ignore_ascii_case("hidden_items") => parse_card_mode("hidden_items", CardMode::HiddenItems, value),
            [kind, value] if kind.eq_ignore_ascii_case("consume_items") => parse_card_mode("consume_items", CardMode::ConsumeItems, value),
            [kind, value] if kind.eq_ignore_ascii_case("lockout") || kind.eq_ignore_ascii_case("inventory") => {
                let mode = if kind.eq_ignore_ascii_case("lockout") { Mode::Lockout } else { Mode::Inventory };
                match value.to_lowercase().as_str() {
                    "on" | "true" => Ok(Command::ModeOn(mode)),
                    "off" | "false" => Ok(Command::ModeOff(mode)),
                    _ => Err(format!("mode {} needs on or off, got '{value}'", kind.to_lowercase())),
                }
            }
            [value] => match value.to_lowercase().as_str() {
                "standard" => Ok(Command::Mode(Mode::Standard)),
                "inventory" => Ok(Command::Mode(Mode::Inventory)),
                "lockout" => Ok(Command::Mode(Mode::Lockout)),
                _ => Err(format!("Unknown mode '{value}'. Usage: mode standard|inventory|lockout")),
            },
            _ => Err("Too many arguments for 'mode'. Usage: mode standard|inventory|lockout".to_string()),
        },
        "endwhen" => parse_end_when(&args),
        "playto" => parse_play_to(&args),
        "stalemate" => parse_stalemate(&args),
        "pvp" => parse_toggle(name, Toggle::Pvp, &args),
        "keepinventory" => parse_toggle(name, Toggle::KeepInventory, &args),
        "elytra" => parse_toggle(name, Toggle::Elytra, &args),
        "nightvision" => parse_toggle(name, Toggle::NightVision, &args),
        "unlockrecipes" => parse_toggle(name, Toggle::UnlockRecipes, &args),
        "spawndistance" => match args.as_slice() {
            [] => Err("Usage: spawndistance <chunks> (0 or more)".to_string()),
            [value] => match value.parse::<u32>() {
                Ok(chunks) if chunks <= SPAWN_DISTANCE_MAX => Ok(Command::SpawnDistance(chunks)),
                _ => Err(format!("spawndistance needs a whole number of chunks, 0 or more, got '{value}'")),
            },
            _ => Err("Too many arguments for 'spawndistance'. Usage: spawndistance <chunks> (0 or more)".to_string()),
        },
        "kit" => kit::parse(&args).map(Command::Kit),
        "vote" => match args.as_slice() {
            [] => Err("Usage: vote next|keep|lobby".to_string()),
            [value] => match value.to_lowercase().as_str() {
                "next" => Ok(Command::Vote(VoteChoice::NextRound)),
                "keep" => Ok(Command::Vote(VoteChoice::KeepPlaying)),
                "lobby" => Ok(Command::Vote(VoteChoice::ReturnToLobby)),
                _ => Err(format!("Unknown vote '{value}'. Usage: vote next|keep|lobby")),
            },
            _ => Err("Too many arguments for 'vote'. Usage: vote next|keep|lobby".to_string()),
        },
        _ => Err(format!("Unknown command '{name}'. Allowed: {}", usage())),
    }
}

/// A plain chat line that is a vote, typed without `bingo`: `vote lobby`, `vote next` or `vote keep`, ignoring case and
/// the spaces at either end. Nothing else is a shortcut, so `vote return` or `bingo vote lobby` give `None`.
pub fn chat_shortcut(message: &str) -> Option<Command> {
    match message.trim().to_lowercase().as_str() {
        "vote next" => Some(Command::Vote(VoteChoice::NextRound)),
        "vote keep" => Some(Command::Vote(VoteChoice::KeepPlaying)),
        "vote lobby" => Some(Command::Vote(VoteChoice::ReturnToLobby)),
        _ => None,
    }
}

/// The permission level of an operator on a dedicated server.
pub const OP_LEVEL: u8 = 2;

/// Whether a player counts as an operator (the original's `FallbackPermissionsApi`: `isSingleplayer ||
/// hasPermissionLevel(2)`). On the integrated server of a single-player game (opened to LAN too) everyone does, whether
/// the world allows cheats or not; on a dedicated server only a player of operator level.
pub fn counts_as_operator(integrated_server: bool, permission_level: Option<u8>) -> bool {
    integrated_server || permission_level.is_some_and(|level| level >= OP_LEVEL)
}

/// Whether the command needs operator rights. Start, end, reset, shuffleteams, ready cancel, timelimit, the round
/// settings (goal, mode, card modes, endwhen, toggles, spawndistance) and resume do; the rest are open to every player.
pub fn requires_op(command: &Command) -> bool {
    match command {
        Command::Start { .. }
        | Command::StartSpectators
        | Command::End
        | Command::Reset
        | Command::Defaults
        | Command::ShuffleTeams(_)
        | Command::ReadyCancel
        | Command::TimeLimit(_)
        | Command::Goal(_)
        | Command::Mode(_)
        | Command::ModeOn(_) | Command::ModeOff(_)
        | Command::CardMode(..)
        | Command::CardModeToggle(_)
        | Command::EndWhen(_)
        | Command::Toggle(..)
        | Command::SpawnDistance(_)
        | Command::PlayTo(_)
        | Command::Stalemate(_)
        | Command::Difficulty(_)
        | Command::Reroll
        | Command::TeamCount(_)
        | Command::Resume
        | Command::StatsOf(_)
        | Command::Lobby
        | Command::LobbyConfirm
        | Command::JoinPlayer(..) => true,
        Command::Kit(command) => command.changes(),
        Command::Help
        | Command::Status
        | Command::Join(_)
        | Command::Spectator
        | Command::Ready
        | Command::Card
        | Command::Options
        | Command::Vote(_)
        | Command::Stats
        | Command::Menu
        | Command::Book
        | Command::Coords(_)
        | Command::CoordsList
        | Command::Prefs { .. } => false,
    }
}

fn no_args(name: &str, args: &[&str], command: Command) -> Result<Command, String> {
    if args.is_empty() {
        Ok(command)
    } else {
        Err(format!("'{name}' takes no arguments."))
    }
}

fn parse_prefs(args: &[&str]) -> Result<Command, String> {
    const PREFS_USAGE: &str = "Usage: prefs <setting> [on|off]";
    let (word, value) = match args {
        [] => return Err(PREFS_USAGE.to_string()),
        [word] => (*word, None),
        [word, value] => (*word, Some(*value)),
        _ => return Err(format!("Too many arguments for 'prefs'. {PREFS_USAGE}")),
    };
    let Some(setting) = Setting::from_word(word) else {
        return Err(format!("Unknown setting '{word}'. {PREFS_USAGE}"));
    };
    let value = match value {
        None if setting.needs_value() => return Err(format!("Usage: prefs {} on|off", setting.word())),
        None => None,
        Some(value) => match value.to_lowercase().as_str() {
            "on" | "true" => Some(true),
            "off" | "false" => Some(false),
            _ => return Err(format!("prefs {} needs on or off, got '{value}'", setting.word())),
        },
    };
    Ok(Command::Prefs { setting, value })
}

fn parse_goal(args: &[&str]) -> Result<Command, String> {
    const GOAL_USAGE: &str = "Usage: goal lines <n>|items <n>|full_card";
    match args {
        [] => Err(GOAL_USAGE.to_string()),
        [kind, value] if kind.eq_ignore_ascii_case("lines") => {
            Ok(Command::Goal(Goal::Lines(positive_count("goal lines", value, "a number of lines")?)))
        }
        [kind, value] if kind.eq_ignore_ascii_case("items") => {
            Ok(Command::Goal(Goal::Items(positive_count("goal items", value, "a number of items")?)))
        }
        // The original's `goal <n> items|lines` order.
        [value, kind] if value.parse::<u32>().is_ok() && kind.eq_ignore_ascii_case("lines") => {
            Ok(Command::Goal(Goal::Lines(positive_count("goal lines", value, "a number of lines")?)))
        }
        [value, kind] if value.parse::<u32>().is_ok() && kind.eq_ignore_ascii_case("items") => {
            Ok(Command::Goal(Goal::Items(positive_count("goal items", value, "a number of items")?)))
        }
        [kind] if kind.eq_ignore_ascii_case("full_card") => Ok(Command::Goal(Goal::FullCard)),
        [kind, what] if kind.eq_ignore_ascii_case("full_card") && what.eq_ignore_ascii_case("items") => Ok(Command::Goal(Goal::FullCard)),
        // `full_card lines`: every line of the card, the original's `BingoGoal.MAX_LINES`.
        [kind, what] if kind.eq_ignore_ascii_case("full_card") && what.eq_ignore_ascii_case("lines") => Ok(Command::Goal(Goal::Lines(MAX_LINES))),
        [kind] if kind.eq_ignore_ascii_case("lines") || kind.eq_ignore_ascii_case("items") => {
            Err(format!("Usage: goal {} <n>", kind.to_lowercase()))
        }
        [kind, ..] if kind.eq_ignore_ascii_case("full_card") => {
            Err("Too many arguments for 'goal full_card'. Usage: goal full_card".to_string())
        }
        [kind, ..] if kind.eq_ignore_ascii_case("lines") || kind.eq_ignore_ascii_case("items") => {
            Err(format!("Too many arguments for 'goal {}'. Usage: goal {} <n>", kind.to_lowercase(), kind.to_lowercase()))
        }
        [kind, ..] => Err(format!("Unknown goal '{kind}'. {GOAL_USAGE}")),
    }
}

fn parse_card_mode(name: &str, mode: CardMode, value: &str) -> Result<Command, String> {
    match value.to_lowercase().as_str() {
        "on" | "true" => Ok(Command::CardMode(mode, true)),
        "off" | "false" => Ok(Command::CardMode(mode, false)),
        _ => Err(format!("mode {name} needs on or off, got '{value}'")),
    }
}

fn parse_end_when(args: &[&str]) -> Result<Command, String> {
    const END_WHEN_USAGE: &str = "Usage: endwhen never|first_win|all_win|teams_win <n>";
    match args {
        [] => Err(END_WHEN_USAGE.to_string()),
        [value] => match value.to_lowercase().as_str() {
            "never" => Ok(Command::EndWhen(EndWhen::Never)),
            "first_win" => Ok(Command::EndWhen(EndWhen::FirstWin)),
            "all_win" => Ok(Command::EndWhen(EndWhen::AllWin)),
            "teams_win" => Err("Usage: endwhen teams_win <n>".to_string()),
            _ => Err(format!("Unknown endwhen '{value}'. {END_WHEN_USAGE}")),
        },
        [kind, value] if kind.eq_ignore_ascii_case("teams_win") => {
            Ok(Command::EndWhen(EndWhen::TeamsWin(min_count("endwhen teams_win", value, "a number of teams", 2)?)))
        }
        [kind, _] => Err(format!("Unknown endwhen '{kind}'. {END_WHEN_USAGE}")),
        _ => Err(format!("Too many arguments for 'endwhen'. {END_WHEN_USAGE}")),
    }
}

fn parse_play_to(args: &[&str]) -> Result<Command, String> {
    const PLAY_TO_USAGE: &str = "Usage: playto cards <n>|infinite|replace_goals";
    match args {
        [] => Err(PLAY_TO_USAGE.to_string()),
        [kind] if kind.eq_ignore_ascii_case("cards") => Err("Usage: playto cards <n>".to_string()),
        [kind, value] if kind.eq_ignore_ascii_case("cards") => {
            Ok(Command::PlayTo(WinCondition::Cards(positive_count("playto cards", value, "a number of cards")?)))
        }
        [kind] if kind.eq_ignore_ascii_case("infinite") || kind.eq_ignore_ascii_case("infinite_cards") => Ok(Command::PlayTo(WinCondition::Infinite)),
        [kind] if kind.eq_ignore_ascii_case("replace_goals") => Ok(Command::PlayTo(WinCondition::ReplaceGoals)),
        [kind, ..] => Err(format!("Unknown playto '{kind}'. {PLAY_TO_USAGE}")),
    }
}

fn parse_stalemate(args: &[&str]) -> Result<Command, String> {
    const STALEMATE_USAGE: &str = "Usage: stalemate end_game|reroll_card|do_nothing";
    match args {
        [] => Err(STALEMATE_USAGE.to_string()),
        [value] => match value.to_lowercase().as_str() {
            "end_game" => Ok(Command::Stalemate(StalemateBehavior::EndGame)),
            "reroll_card" => Ok(Command::Stalemate(StalemateBehavior::RerollCard)),
            "do_nothing" => Ok(Command::Stalemate(StalemateBehavior::Nothing)),
            _ => Err(format!("Unknown stalemate '{value}'. {STALEMATE_USAGE}")),
        },
        _ => Err(format!("Too many arguments for 'stalemate'. {STALEMATE_USAGE}")),
    }
}

fn parse_toggle(name: &str, toggle: Toggle, args: &[&str]) -> Result<Command, String> {
    match args {
        [] => Err(format!("Usage: {name} on|off")),
        [value] => match value.to_lowercase().as_str() {
            "on" | "true" => Ok(Command::Toggle(toggle, true)),
            "off" | "false" => Ok(Command::Toggle(toggle, false)),
            _ => Err(format!("{name} needs on or off, got '{value}'")),
        },
        _ => Err(format!("Too many arguments for '{name}'. Usage: {name} on|off")),
    }
}

/// A whole number of at least 1 for a count argument; `what` names it in the error.
fn positive_count(command: &str, value: &str, what: &str) -> Result<u32, String> {
    min_count(command, value, what, 1)
}

/// A whole number of at least `min` for a count argument; `what` names it in the error.
fn min_count(command: &str, value: &str, what: &str, min: u32) -> Result<u32, String> {
    match value.parse::<u32>() {
        Ok(count) if count >= min => Ok(count),
        _ => Err(format!("{command} needs {what} of at least {min}, got '{value}'")),
    }
}
