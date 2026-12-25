//! The server's chat lines in one place, in English. A line a client can translate is a [`Line`]: a translation key,
//! its English template (`%s` takes the next argument, `%%` is a percent sign) and the arguments. The adapter sends it
//! as a translatable component with the English as its fallback, so a client that has no translation for the key shows
//! the English, as vanilla does. Replies to a command are plain English for now.
//!
//! The keys are `bingo.native.*`, so the original mod's own `bingo.*` keys keep their meaning.
use super::options::{EndWhen, Goal};
use super::teams;

/// A line with a translation key: the English template and the arguments that fill its `%s` places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub key: &'static str,
    pub template: &'static str,
    pub args: Vec<String>,
    /// Per argument, the translation key a client shows in its place (an item's name), when the argument is one. The
    /// argument itself is the English of that key.
    pub arg_keys: Vec<Option<String>>,
    /// The game clock in front of the line, as `GameMessageService.formatWithTime` writes it, when set.
    pub elapsed_ms: Option<i64>,
    /// The colour of the whole line (a vanilla formatting name in lower case), when set.
    pub color: Option<String>,
    /// Per argument, its colour (a vanilla formatting name in lower case), when it has one.
    pub arg_colors: Vec<Option<String>>,
}

impl Line {
    pub fn new(key: &'static str, template: &'static str, args: &[&str]) -> Self {
        Self {
            key,
            template,
            args: args.iter().map(|arg| arg.to_string()).collect(),
            arg_keys: vec![None; args.len()],
            elapsed_ms: None,
            color: None,
            arg_colors: vec![None; args.len()],
        }
    }

    /// Puts the game clock in front of the line.
    pub fn timed(mut self, elapsed_ms: i64) -> Self {
        self.elapsed_ms = Some(elapsed_ms);
        self
    }

    /// Colours the whole line.
    pub fn colored(mut self, color: &str) -> Self {
        self.color = Some(color.to_owned());
        self
    }

    /// Colours argument `index`.
    pub fn with_arg_color(mut self, index: usize, color: &str) -> Self {
        if let Some(slot) = self.arg_colors.get_mut(index) {
            *slot = Some(color.to_owned());
        }
        self
    }

    /// Marks argument `index` as the translation `key` (its English is the argument).
    pub fn with_arg_key(mut self, index: usize, key: String) -> Self {
        if let Some(slot) = self.arg_keys.get_mut(index) {
            *slot = Some(key);
        }
        self
    }

    /// The English line, without the game clock and the colours (a host that shows the line as text gets those from
    /// the fields): each `%s` takes the next argument (left as `%s` when there is none), `%%` is `%`. An argument
    /// that is a translation key (an item's name) is in brackets, as the original's item names are.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let mut args = self.args.iter().enumerate();
        let mut chars = self.template.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match chars.peek() {
                Some('%') => {
                    chars.next();
                    out.push('%');
                }
                Some('s') => {
                    chars.next();
                    match args.next() {
                        Some((index, arg)) if self.arg_keys.get(index).is_some_and(Option::is_some) => {
                            out.push('[');
                            out.push_str(arg);
                            out.push(']');
                        }
                        Some((_, arg)) => out.push_str(arg),
                        None => out.push_str("%s"),
                    }
                }
                _ => out.push('%'),
            }
        }
        out
    }
}

/// The game clock as the original writes it (`Duration.formatHHMMSS`): `h:mm:ss` from an hour on, else `m:ss`.
pub fn elapsed_clock(millis: i64) -> String {
    let total = millis.max(0) / 1000;
    let (hours, minutes, seconds) = (total / 3600, total % 3600 / 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// A finder's name as `getSymbolText` shows it: the team's symbol before the name, when the team has more than one
/// player. A one-player team shows its player's head there in the original; the head is not drawn here (PORT-GAP: the
/// player profile is not built), so the name alone is shown.
pub fn team_symbol_name(team: &str, name: &str, team_size: usize) -> String {
    match teams::preset(team) {
        Some(preset) if team_size != 1 => format!("{} {name}", preset.symbol),
        _ => name.to_owned(),
    }
}

/// The team's colour as a vanilla formatting name in lower case (`RED` is `red`), or `None` for an unknown team.
pub fn team_color(team: &str) -> Option<String> {
    teams::preset(team).map(|preset| preset.color.to_lowercase())
}

/// The boss bar's name (`BossBarController`): `Time Remaining: %s or %s`, the time left and the goal.
pub fn bossbar_title(time: &str, goal: &str) -> Line {
    Line::new("bingo.bossbar.time_remaining_or_goal", "Time Remaining: %s or %s", &[time, goal])
}

/// `%s got %s`: a player's find (`GameMessageService.createItemScoredMessage`, the original's `captured_item`). The item is
/// its name in brackets, which a client shows in its own language: `item_key` is that name's translation key, and `item`
/// the item's English path, such as `copper_torch`.
pub fn item_captured(finder: &str, item: &str, item_key: String) -> Line {
    Line::new("bingo.game.message.captured_item", "%s got %s", &[finder, item]).with_arg_key(1, item_key)
}

/// `%s got %s`, for an objective square a player completed: the objective's English text, in brackets, is not an item.
pub fn objective_captured(finder: &str, label: &str) -> Line {
    Line::new("bingo.game.message.captured_item", "%s got %s", &[finder, label])
}

/// `%s has scored %s!`, for a team that scored lines (`GameMessageService`). `lines` is the count, as [`count_text`] writes it.
pub fn scored_line(team: &str, lines: &str) -> Line {
    Line::new("bingo.game.message.scored_line", "%s has scored %s!", &[team, lines])
}

/// The leading team's message (`GameMessageService.createLeadingTeamMessage`): `%s is in the lead!` and its tied form,
/// with the score when `with_score` (the original's `showCompletedItems`).
pub fn leading_team(team: &str, score: &str, tied: bool, with_score: bool) -> Line {
    match (tied, with_score) {
        (true, true) => Line::new("bingo.game.message.leading_tied_with_score", "%s is tied in the lead with %s!", &[team, score]),
        (true, false) => Line::new("bingo.game.message.leading_tied", "%s is tied in the lead!", &[team]),
        (false, true) => Line::new("bingo.game.message.leading_with_score", "%s is in the lead with %s!", &[team, score]),
        (false, false) => Line::new("bingo.game.message.leading", "%s is in the lead!", &[team]),
    }
}

/// The score a leading-team message shows: the cards when the team has one, else its lines on a lines goal when it has
/// any, else its items (`createLeadingTeamMessage`). `1 line`, `3 items`.
pub fn leading_score(score: crate::score_update::TeamScore, lines_goal: bool) -> String {
    if score.cards > 0 {
        count_text(score.cards as u32, "card", "cards")
    } else if lines_goal && score.lines > 0 {
        count_text(score.lines as u32, "line", "lines")
    } else {
        count_text(score.items.max(0) as u32, "item", "items")
    }
}

/// The replies to a command the original answers with a translation key (`CommandStartSuccess` and the rest).
pub fn start_success() -> Line {
    Line::new("bingo.command.start.success", "Starting the game...", &[])
}

pub fn end_success() -> Line {
    Line::new("bingo.command.end.success", "Stopped the game!", &[])
}

pub fn reset_success() -> Line {
    Line::new("bingo.command.reset.success", "Resetting the game...", &[])
}

pub fn shuffle_success() -> Line {
    Line::new("bingo.command.shuffleteams.success", "Teams have been shuffled!", &[])
}

pub fn ready_cancelled() -> Line {
    Line::new("bingo.command.ready.cancelled", "Cancelled the ready-up timer!", &[])
}

/// `%s is ready!` and `%s is no longer ready!`, for the player who toggled their ready flag (`CommandReadyTrue`/`False`).
pub fn ready_true(player: &str) -> Line {
    Line::new("bingo.command.ready.true", "%s is ready!", &[player])
}

pub fn ready_false(player: &str) -> Line {
    Line::new("bingo.command.ready.false", "%s is no longer ready!", &[player])
}

/// `Cannot ready up - other players need to join a team!`, when the countdown cannot run (`CommandReadyNotRunning`).
pub fn ready_not_running() -> Line {
    Line::new("bingo.command.ready.not_running", "Cannot ready up - other players need to join a team!", &[])
}

/// `Team '%s' does not exist!`, for a join to a team that is not one of the presets (`CommandJoinDoesNotExist`).
pub fn team_does_not_exist(team: &str) -> Line {
    Line::new("bingo.command.join.does_not_exist", "Team '%s' does not exist!", &[team])
}

/// `Moved player %s to spectators!`, for the operator who moved another player (`CommandJoinSpectators`).
pub fn joined_spectators(player: &str) -> Line {
    Line::new("bingo.command.join.spectators", "Moved player %s to spectators!", &[player])
}

/// `The player is already on team %s!` (`CommandJoinAlreadyOnTeam`).
pub fn already_on_team(team: &str) -> Line {
    Line::new("bingo.command.join.already_on_team", "The player is already on team %s!", &[team])
}

/// `You have been moved to %s`, to a player whose team changed (`LobbyTeamChanged`).
pub fn team_changed(team: &str) -> Line {
    Line::new("bingo.lobby.team_changed", "\u{27be} You have been moved to %s", &[team])
}

/// `LobbyTeamSpectators`.
pub fn moved_to_spectators() -> Line {
    Line::new("bingo.lobby.team_spectators", "\u{27be} You have been moved to spectators", &[])
}

/// `Moved player %s onto team %s!`, for a player who joined a team (`CommandJoinSuccess`).
pub fn joined_team(player: &str, team: &str) -> Line {
    Line::new("bingo.command.join.success", "Moved player %s onto team %s!", &[player, team])
}

/// `%s lost %s`, for a scored item that left a team's inventory (`GameMessageService`, `sendItemLost`). The team is named,
/// not a player; the item is in brackets as a find's is.
pub fn item_lost(team: &str, item: &str, item_key: String) -> Line {
    Line::new("bingo.game.message.lost_item", "%s lost %s", &[team, item]).with_arg_key(1, item_key)
}

/// `%s got *****`: a find that hidden items mode keeps from a player who is on no team or on another team.
pub fn hidden_item_captured(finder: &str) -> Line {
    Line::new("bingo.game.message.captured_item", "%s got %s", &[finder, "*****"])
}

/// `%s lost *****`: a loss that hidden items mode keeps from a player who is on no team or on another team.
pub fn hidden_item_lost(team: &str) -> Line {
    Line::new("bingo.game.message.lost_item", "%s lost %s", &[team, "*****"])
}

/// `You've finished the game! Wait for other teams to complete their cards...`, for the players of a team that reached the
/// goal while the game goes on. Aqua and bold in the original; a span has no bold, so only the colour is kept.
pub fn not_ending_complete() -> Span {
    Span::translate(
        "bingo.game.not_ending_complete",
        "You've finished the game! Wait for other teams to complete their cards...",
        Vec::new(),
    )
    .in_color("aqua")
}

/// `(End Game is set to '%s'. Use '%s' if you're ready to end the game.)`, for the operators after the wait line. Gray.
pub fn not_ending_operator(end_when: &str, end_command: &str) -> Span {
    Span::translate(
        "bingo.game.not_ending_complete_operator",
        "(End Game is set to '%s'. Use '%s' if you're ready to end the game.)",
        vec![Span::text(end_when), Span::text(end_command)],
    )
    .in_color("gray")
}

/// The end condition as the original's options name it (`bingo.options.end_when.*`).
pub fn end_when_name(end_when: EndWhen) -> String {
    match end_when {
        EndWhen::Never => "Never".to_string(),
        EndWhen::FirstWin => "First Win".to_string(),
        EndWhen::TeamsWin(n) => format!("{n} Teams Win"),
        EndWhen::AllWin => "All Teams Win".to_string(),
    }
}

pub fn game_continues() -> Line {
    Line::new("bingo.native.game_continues", "The game continues.", &[])
}

pub fn stalemate_no_team_can_win() -> Line {
    Line::new("bingo.native.stalemate_no_team_can_win", "A stalemate: no team can win the card, so the game ends.", &[])
}

pub fn stalemate_lockout() -> Line {
    Line::new(
        "bingo.native.stalemate_lockout",
        "A stalemate: every square is claimed and no team leads, so the game ends.",
        &[],
    )
}

pub fn stalemate_impossible_goal() -> Line {
    Line::new("bingo.native.stalemate_impossible_goal", "A stalemate: no team can reach the goal, so the game ends.", &[])
}

impl Line {
    /// The line as a component (`{translate, fallback, with}`): the key is looked up in the player's language, the
    /// English template is the fallback, and the arguments fill its `%s` places, as vanilla's translatable text does.
    pub fn text(&self) -> crate::text::Text {
        use crate::nbt::Nbt;
        crate::text::Text(Nbt::compound(vec![
            ("translate", Nbt::string(self.key)),
            ("fallback", Nbt::string(self.template)),
            ("with", Nbt::list(self.args.iter().map(|arg| Nbt::string(arg)).collect())),
        ]))
    }
}

// The lobby's ready screen (`ReadyService.getMessage`). The keys are the original's where its English is the same.

/// `%s of %s ready!`: shown to a player who is ready while the timer runs.
pub fn players_ready(ready: usize, total: usize) -> Line {
    let (ready, total) = (ready.to_string(), total.to_string());
    Line::new("bingo.lobby.vote.players_ready", "%s of %s ready!", &[ready.as_str(), total.as_str()])
}

/// `type %s to speed up!`: the hint to a player who is not ready yet, with the command to type.
pub fn ready_up_command(command: &str) -> Line {
    Line::new("bingo.lobby.vote.ready_up_command", "type %s to speed up!", &[command])
}

/// `Starting in %s`: the countdown while the timer runs, with the time as `clock_text` writes it.
pub fn starting_in(clock: &str) -> Line {
    Line::new("bingo.lobby.vote.starting_time_remaining", "Starting in %s", &[clock])
}

/// The postgame countdown's line for the vote that is pending (`VoteType.timeRemainingKey`).
pub fn vote_time_remaining(choice: super::commands::VoteChoice, clock: &str) -> Line {
    use super::commands::VoteChoice;
    let (key, english) = match choice {
        VoteChoice::NextRound => ("bingo.lobby.vote.next_round_time_remaining", "Next round in %s"),
        VoteChoice::KeepPlaying => ("bingo.lobby.vote.resuming_time_remaining", "Resuming game in %s"),
        VoteChoice::ReturnToLobby => ("bingo.lobby.vote.leaving_time_remaining", "Leaving in %s"),
    };
    Line::new(key, english, &[clock])
}

/// `Waiting to start...`: the countdown line while the timer does not run.
pub fn waiting_to_start() -> Line {
    Line::new("bingo.game.waiting_to_start", "Waiting to start...", &[])
}

// The start (`GameService.start`): the title every player gets, and the banner in chat.

/// `BINGO`, the title at the start, in the team's colour.
pub fn start_title() -> Line {
    Line::new("bingo.game.announce.bingo", "BINGO", &[])
}

/// `Game is starting!`, the subtitle at the start.
pub fn start_subtitle() -> Line {
    Line::new("bingo.game.announce.starting", "Game is starting!", &[])
}

/// `Game has started!`, the subtitle when the countdown reaches zero.
pub fn started_subtitle() -> Line {
    Line::new("bingo.game.announce.started", "Game has started!", &[])
}

/// A countdown number (`3`, `2`, `1`) as a title; the number is its own text in every language.
pub fn countdown_number(seconds: i32) -> Line {
    Line::new("bingo.native.countdown_number", "%s", &[&seconds.to_string()])
}

/// The empty line: a title's subtitle when there is none.
pub fn no_subtitle() -> Line {
    Line::new("", "", &[])
}

/// `Click to join!`, under a team's name on its lobby pad (`LobbyClickToJoin`).
pub fn click_to_join() -> Line {
    Line::new("bingo.lobby.click_to_join", "Click to join!", &[])
}

/// `Right click to open the menu`, the second line of the lobby menu's sign text.
pub fn lobby_menu_hint() -> Line {
    Line::new("bingo.native.lobby_menu_hint", "Right click to open the menu", &[])
}

/// `START`, the green line of the lobby menu's sign text.
pub fn lobby_menu_start() -> Line {
    Line::new("bingo.native.lobby_menu_start", "START", &[])
}

/// `BINGO`, the title tile of the lobby's in-world panel.
pub fn lobby_panel_title() -> Line {
    Line::new("bingo.native.lobby_panel_title", "BINGO", &[])
}

/// `Players`, the info tile of the panel.
pub fn lobby_panel_players() -> Line {
    Line::new("bingo.native.lobby_panel_players", "Players", &[])
}

/// `Teams`, the panel tile that opens the menu.
pub fn lobby_panel_teams() -> Line {
    Line::new("bingo.native.lobby_panel_teams", "Teams", &[])
}

/// `Settings`, the panel tile that opens the menu.
pub fn lobby_panel_settings() -> Line {
    Line::new("bingo.native.lobby_panel_settings", "Settings", &[])
}

/// `Re-roll Card`, the panel tile that rerolls the card.
pub fn lobby_panel_reroll() -> Line {
    Line::new("bingo.native.lobby_panel_reroll", "Re-roll Card", &[])
}

/// `Auto Shuffle: On` or `Auto Shuffle: Off`, the panel's toggle tile.
pub fn lobby_panel_auto_shuffle(on: bool) -> Line {
    if on {
        Line::new("bingo.native.lobby_panel_auto_shuffle_on", "Auto Shuffle: On", &[])
    } else {
        Line::new("bingo.native.lobby_panel_auto_shuffle_off", "Auto Shuffle: Off", &[])
    }
}

/// `N teams` (`1 team` for one), the panel's team count tile, with the original's keys.
pub fn lobby_panel_team_count(teams: usize) -> Line {
    if teams == 1 {
        return Line::new("bingo.game.team_count_1", "1 team", &[]);
    }
    let teams = teams.to_string();
    Line::new("bingo.game.team_count", "%s teams", &[teams.as_str()])
}

/// `-`, the panel tile for one team fewer.
pub fn lobby_panel_minus() -> Line {
    Line::new("bingo.native.lobby_panel_minus", "-", &[])
}

/// `+`, the panel tile for one team more.
pub fn lobby_panel_plus() -> Line {
    Line::new("bingo.native.lobby_panel_plus", "+", &[])
}

/// `Shuffle`, the panel tile that shuffles the teams.
pub fn lobby_panel_shuffle() -> Line {
    Line::new("bingo.native.lobby_panel_shuffle", "Shuffle", &[])
}

/// `Reset Defaults`, the panel tile that puts every rule back (the original's key).
pub fn lobby_panel_reset_defaults() -> Line {
    Line::new("bingo.options.reset_defaults", "Reset Defaults", &[])
}

/// `Game Mode`, the header of the panel's first column (the original's key).
pub fn lobby_panel_game_mode() -> Line {
    Line::new("bingo.options.game_mode", "Game Mode", &[])
}

/// A game mode tile's label: `Lockout`, `Inventory`, `Hidden Items`, `Consume Items` (the original's keys).
pub fn lobby_panel_mode(mode: PanelMode) -> Line {
    match mode {
        PanelMode::Lockout => Line::new("bingo.options.mode_lockout", "Lockout", &[]),
        PanelMode::Inventory => Line::new("bingo.options.mode_inventory", "Inventory", &[]),
        PanelMode::HiddenItems => Line::new("bingo.options.mode_hidden_items", "Hidden Items", &[]),
        PanelMode::ConsumeItems => Line::new("bingo.options.mode_consume_items", "Consume Items", &[]),
    }
}

/// The four game mode tiles of the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelMode {
    Lockout,
    Inventory,
    HiddenItems,
    ConsumeItems,
}

/// `Features`, the panel tile that opens the features page.
pub fn lobby_panel_features() -> Line {
    Line::new("bingo.options.features", "Features", &[])
}

/// `Goal`, the header of the goal column.
pub fn lobby_panel_goal() -> Line {
    Line::new("bingo.options.goal", "Goal", &[])
}

/// The goal as the value tile shows it: `1 line`, `3 lines`, `5 items`, `Full Card`.
pub fn lobby_panel_goal_value(goal: Goal) -> Line {
    match goal {
        Goal::Lines(1) => Line::new("bingo.game.line_count_1", "1 line", &[]),
        Goal::Lines(n) => {
            let n = n.to_string();
            Line::new("bingo.game.line_count", "%s lines", &[n.as_str()])
        }
        Goal::Items(1) => Line::new("bingo.game.item_count_1", "1 item", &[]),
        Goal::Items(n) => {
            let n = n.to_string();
            Line::new("bingo.game.item_count", "%s items", &[n.as_str()])
        }
        Goal::FullCard => Line::new("bingo.goal.full_card", "Full Card", &[]),
    }
}

/// `Lines` or `Items`, the tile that switches the goal between the two.
pub fn lobby_panel_goal_kind(goal: Goal) -> Line {
    match goal {
        Goal::Lines(_) => Line::new("bingo.native.lobby_panel_goal_lines", "Lines", &[]),
        Goal::Items(_) | Goal::FullCard => Line::new("bingo.native.lobby_panel_goal_items", "Items", &[]),
    }
}

/// `More...`, the tile that opens the goal page.
pub fn lobby_panel_more() -> Line {
    Line::new("bingo.options.more", "More...", &[])
}

/// `Time Limit`, the header over the time limit input.
pub fn lobby_panel_time_limit() -> Line {
    Line::new("bingo.options.time_limit", "Time Limit", &[])
}

/// `Set 'Time Limit' = %s` (`OptionsService.broadcastTimeLimitChanged`): the new limit as `formatString` writes it, or
/// `Off`.
pub fn time_limit_changed(secs: Option<i32>) -> Line {
    let value = match secs {
        Some(secs) => duration_text(i64::from(secs) * 1000),
        None => "Off".to_string(),
    };
    Line::new("bingo.options.notify_changed", "Set '%s' = %s", &["Time Limit", &value])
}

/// The time limit as the value tile shows it: `Off`, or hours and minutes as the original writes them (`1h 30m`).
pub fn lobby_panel_time_value(minutes: Option<u32>) -> Line {
    match minutes {
        None | Some(0) => Line::new("bingo.options.time_limit_off", "Off", &[]),
        Some(minutes) => {
            let text = format!("{}h {:02}m", minutes / 60, minutes % 60);
            Line::new("bingo.native.lobby_panel_time_value", "%s", &[text.as_str()])
        }
    }
}

/// `Difficulty`, the header of the difficulty column.
pub fn lobby_panel_difficulty() -> Line {
    Line::new("bingo.options.card_difficulty", "Difficulty", &[])
}

/// The name of one of the four difficulty presets the panel shows (`Easy`, `Medium`, `Hard`, `Extreme`).
pub fn lobby_panel_difficulty_name(index: usize) -> Line {
    match index {
        0 => Line::new("bingo.card_difficulty.easy", "Easy", &[]),
        1 => Line::new("bingo.card_difficulty.medium", "Medium", &[]),
        2 => Line::new("bingo.card_difficulty.hard", "Hard", &[]),
        _ => Line::new("bingo.card_difficulty.extreme", "Extreme", &[]),
    }
}

/// `Customize`, the tile that opens the items page.
pub fn lobby_panel_customize() -> Line {
    Line::new("bingo.options.customize", "Customize", &[])
}

/// `Shufflificator`, the header of the teams column.
pub fn lobby_panel_teams_header() -> Line {
    Line::new("bingo.options.teams", "Shufflificator", &[])
}

/// `Auto Shuffle`, the toggle's label (its state is the tile's look).
pub fn lobby_panel_auto_shuffle_label() -> Line {
    Line::new("bingo.options.teams_shuffle_auto", "Auto Shuffle", &[])
}

/// `Shuffle!`, the tile that shuffles the teams now.
pub fn lobby_panel_shuffle_now() -> Line {
    Line::new("bingo.options.teams_shuffle", "Shuffle!", &[])
}

/// `Re-roll Card` with the original's key.
pub fn lobby_panel_reroll_card() -> Line {
    Line::new("bingo.options.reroll_card", "Re-roll Card", &[])
}

/// `Best time: [Not Set]`: the panel has no best time lookup yet, so it always reads not set.
pub fn lobby_panel_best_time_not_set() -> Line {
    Line::new("bingo.stats.best_time", "Best time: %s", &["[Not Set]"])
}

/// `Players: N / M`, live.
pub fn lobby_panel_player_count(players: usize, max: u32) -> Line {
    let both = format!("{players} / {max}");
    Line::new("bingo.options.player_count", "Players: %s", &[both.as_str()])
}

/// `You cannot ready up without joining a team! (use '%s' if you want to spectate)` (`CommandReadyNotOnATeam`).
pub fn ready_not_on_team(spectate_command: &str) -> Line {
    Line::new(
        "bingo.command.ready.not_on_a_team",
        "You cannot ready up without joining a team! (use '%s' if you want to spectate)",
        &[spectate_command],
    )
}

/// The refusal of `join <team>` while a game runs, for a player who may not (`JoinCommand`).
pub fn join_game_started() -> Line {
    Line::new("bingo.native.join.game_started", "Cannot join a team - The game has already started!", &[])
}

/// `Join a team!`, the title to a player without a team when a start is refused.
pub fn join_a_team() -> Line {
    Line::new("bingo.command.start.join_a_team", "Join a team!", &[])
}

/// The subtitle under it, naming the join command.
pub fn join_a_team_message(command: &str) -> Line {
    Line::new("bingo.command.start.join_a_team_message", "Use the '%s' command or click on a team to join!", &[command])
}

/// `BINGO Start!`, the chat banner before the options of the game.
pub fn start_banner() -> Line {
    Line::new("bingo.game.start", "BINGO Start!", &[])
}

// The end of the game (`GameOverController`): the reason line, the duration, and the ranking of the teams.

/// `%s completed their card!`, the reason when a team won.
pub fn completed_card(team: &str) -> Line {
    Line::new("bingo.game.end.completed_card", "%s completed their card!", &[team])
}

/// `BINGO!`, the sidebar's reason when a team completed its card (`GameEndReason.Bingo`).
pub fn bingo_reason() -> Line {
    Line::new("bingo.game.end.reason_bingo", "BINGO!", &[])
}

/// `Next Round`: the postgame vote that starts another round, and the end screen's primary button.
pub fn next_round() -> Line {
    Line::new("bingo.world.next_round", "Next Round", &[])
}

/// `Keep Playing`: the postgame vote that resumes the game.
pub fn keep_playing() -> Line {
    Line::new("bingo.world.keep_playing", "Keep Playing", &[])
}

/// `Return to Lobby`: the postgame vote that goes back to the lobby.
pub fn return_to_lobby() -> Line {
    Line::new("bingo.world.return_to_lobby", "Return to Lobby", &[])
}

/// `Extend time by 15m 00s`: the Keep Playing button when the time limit is extended.
pub fn extend_time_limit_by(duration: &str) -> Line {
    Line::new("bingo.world.extend_time_limit_by", "Extend time by %s", &[duration])
}

/// `Extend to 'All Teams Win'`: the Keep Playing button when the game goes on until every team wins.
pub fn extend_game_to_all_win(end_when: &str) -> Line {
    Line::new("bingo.world.extend_game_to", "Extend to '%s'", &[end_when])
}

/// `Extend goal to 2 lines`: the Keep Playing button when a won goal grows (`WorldExtendGoalTo`).
pub fn extend_goal_to(goal: &str) -> Line {
    Line::new("bingo.world.extend_goal_to", "Extend goal to %s", &[goal])
}

/// `All Teams Win`: the name of the end condition `EndWhen::AllWin`.
pub fn all_teams_win() -> Line {
    Line::new("bingo.options.end_when.all_win", "All Teams Win", &[])
}

/// `Extend to Infinite Mode`: the Keep Playing button when the game goes on with no card limit.
pub fn extend_game_to_infinite() -> Line {
    Line::new("bingo.world.extend_game_to_infinite", "Extend to Infinite Mode", &[])
}

/// The vote result when the next round wins: the round starts at once.
pub fn vote_starts_next_round() -> Line {
    Line::new("bingo.native.vote_starts_next_round", "The vote is over: starting the next round.", &[])
}

/// `Out of time!`, the reason when the time limit ran out.
pub fn out_of_time() -> Line {
    Line::new("bingo.game.end.reason_timer", "Out of time!", &[])
}

/// `%s completed their card!`, a card won while the game goes on (`GameMessageCompletedCard`).
pub fn completed_card_message(team: &str) -> Line {
    Line::new("bingo.game.message.completed_card", "%s completed their card!", &[team])
}

/// `%s won the card by stalemate.`, a card won while the game goes on (`completed_card_by_stalemate`).
pub fn completed_card_by_stalemate(team: &str) -> Line {
    Line::new("bingo.game.message.completed_card_by_stalemate", "%s won the card by stalemate.", &[team])
}

/// The notice for a card rerolled by a stalemate (`not_ending_stalemate_new_card`). The original always names the end
/// game behaviour here.
pub fn not_ending_stalemate_new_card() -> Line {
    Line::new(
        "bingo.game.not_ending_stalemate_new_card",
        "It looks like you've reached a stalemate. The game will continue on a new card because '%s' is turned off.",
        &["Stalemate: End Game"],
    )
}

/// `Stalemate!`, the reason when a stalemate ended the game.
pub fn stalemate_reason() -> Line {
    Line::new("bingo.game.end.reason_stalemate", "Stalemate!", &[])
}

/// `Lockout!`, the reason when lockout ended the game with no team able to reach the goal.
pub fn lockout_reason() -> Line {
    Line::new("bingo.game.end.reason_lockout", "Lockout!", &[])
}

/// `Soft-locked!`, the reason when the goal cannot be reached any more.
pub fn soft_locked_reason() -> Line {
    Line::new("bingo.game.end.reason_impossible_goal", "Soft-locked!", &[])
}

/// `Stopped by <name>`, the reason when `bingo end` stopped the game (`GameEndReason.Command`): the sender's name, `RCON`
/// from the console.
pub fn stopped_reason(name: &str) -> Line {
    Line::new("bingo.game.end.reason_command", "Stopped by %s", &[name])
}

/// `Game over!`, the reason of an end with no better one (`GameEndReason.Error`, the default).
pub fn game_over_reason() -> Line {
    Line::new("bingo.game.end.game_over", "Game over!", &[])
}

/// `DNF`, the time of a team that did not finish.
pub const DNF: &str = "DNF";

/// A piece of a styled chat line: literal text with an optional colour (and a click that copies a value), or a translation
/// whose arguments are pieces themselves. The host shows it with its colours when it can, else as plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    Text { text: String, color: Option<&'static str>, copy: Option<String> },
    Translate { key: &'static str, template: &'static str, args: Vec<Span>, color: Option<&'static str> },
}

impl Span {
    pub fn text(text: impl Into<String>) -> Self {
        Span::Text { text: text.into(), color: None, copy: None }
    }

    pub fn colored(text: impl Into<String>, color: &'static str) -> Self {
        Span::Text { text: text.into(), color: Some(color), copy: None }
    }

    /// A translation with the English as its fallback, its `%s` places filled by `args`.
    pub fn translate(key: &'static str, template: &'static str, args: Vec<Span>) -> Self {
        Span::Translate { key, template, args, color: None }
    }

    /// The same piece in `color`.
    pub fn in_color(mut self, color: &'static str) -> Self {
        match &mut self {
            Span::Text { color: c, .. } | Span::Translate { color: c, .. } => *c = Some(color),
        }
        self
    }

    /// The English with no colours: each `%s` takes the next argument, `%%` is `%`.
    pub fn plain(&self) -> String {
        match self {
            Span::Text { text, .. } => text.clone(),
            Span::Translate { template, args, .. } => {
                let mut args = args.iter();
                let mut out = String::new();
                let mut chars = template.chars().peekable();
                while let Some(c) = chars.next() {
                    match (c, chars.peek()) {
                        ('%', Some('s')) => {
                            chars.next();
                            out.push_str(&args.next().map(Span::plain).unwrap_or_else(|| "%s".to_owned()));
                        }
                        ('%', Some('%')) => {
                            chars.next();
                            out.push('%');
                        }
                        _ => out.push(c),
                    }
                }
                out
            }
        }
    }

    /// The piece as a JSON text component (what `tellraw` takes).
    pub fn json(&self) -> String {
        match self {
            Span::Text { text, color, copy } => {
                let mut out = format!("{{\"text\":{}", json_string(text));
                if let Some(color) = color {
                    out.push_str(&format!(",\"color\":\"{color}\""));
                }
                if let Some(copy) = copy {
                    out.push_str(&format!(
                        ",\"click_event\":{{\"action\":\"copy_to_clipboard\",\"value\":{}}}",
                        json_string(copy)
                    ));
                }
                out.push('}');
                out
            }
            Span::Translate { key, template, args, color } => {
                let mut out = format!("{{\"translate\":\"{key}\",\"fallback\":{}", json_string(template));
                if !args.is_empty() {
                    let args: Vec<String> = args.iter().map(Span::json).collect();
                    out.push_str(&format!(",\"with\":[{}]", args.join(",")));
                }
                if let Some(color) = color {
                    out.push_str(&format!(",\"color\":\"{color}\""));
                }
                out.push('}');
                out
            }
        }
    }
}

/// A line of pieces as one JSON component: an array whose first element is empty, so the pieces keep their own styles.
pub fn spans_json(spans: &[Span]) -> String {
    let mut parts = vec!["\"\"".to_owned()];
    parts.extend(spans.iter().map(Span::json));
    format!("[{}]", parts.join(","))
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The end's duration line: two spaces, `Game duration: ` and the time in green (`GameOverController`).
pub fn end_duration_spans(clock: &str) -> Vec<Span> {
    vec![
        Span::text("  "),
        Span::translate("bingo.game.end.duration", "Game duration: %s", vec![Span::colored(clock, "green")]),
    ]
}

/// The end's seed line: two spaces and `Seed: [seed]`, the seed copyable on a click.
pub fn end_seed_spans(seed: i64) -> Vec<Span> {
    let value = seed.to_string();
    let seed = Span::Text { text: format!("[{value}]"), color: Some("green"), copy: Some(value) };
    vec![Span::text("  "), Span::translate("bingo.game.end.seed", "Seed: %s", vec![seed])]
}

/// A ranking row of the end's chat: gray `N. `, the team, ` - `, the score, ` - ` and the time or `DNF`.
pub fn end_row_spans(place: usize, team: &str, score: &str, duration: Option<&str>) -> Vec<Span> {
    let duration = match duration {
        Some(clock) => Span::text(clock),
        None => Span::text(DNF),
    };
    vec![Span::colored(format!("{place}. "), "gray"), Span::text(team), Span::text(" - "), Span::text(score), Span::text(" - "), duration]
}

/// The yellow rule of dashes that frames the end's chat.
pub fn end_rule_spans() -> Vec<Span> {
    vec![Span::colored(separator(), "yellow")]
}

/// A start was asked while the game is already being started (the players are being moved and the worlds reset).
pub fn already_starting() -> Line {
    Line::new("bingo.native.already_starting", "The game is already starting.", &[])
}

/// A start was asked before the lobby world is open.
pub fn lobby_not_open() -> Line {
    Line::new("bingo.native.lobby_not_open", "The lobby is not open yet, so the game cannot start.", &[])
}

/// A command that needs Lobby Mode was used in a world without it.
pub fn needs_lobby_mode() -> Line {
    Line::new("bingo.native.needs_lobby_mode", "This works only in Lobby Mode, and this world is not in it.", &[])
}

/// `LobbyModeService.getWarnings`.
pub fn lobby_warnings() -> [Line; 3] {
    [
        Line::new(
            "bingo.command.lobby.warning1",
            "Bingo is currently running in survival mode - which will not overwrite your world save.",
            &[],
        ),
        Line::new(
            "bingo.command.lobby.warning2",
            "However, turning on 'lobby mode' will DELETE YOUR WORLD FOLDER after each game to start from a fresh seed.",
            &[],
        ),
        Line::new(
            "bingo.command.lobby.warning3",
            "There is no way to recover lost data if you enable this setting. Are you sure you want to continue?",
            &[],
        ),
    ]
}

pub fn lobby_warning_confirm(command: &str) -> Line {
    Line::new("bingo.command.lobby.warning4", "(run '%s' if you understand this and would like to proceed)", &[command])
}

pub fn lobby_restarting() -> Line {
    Line::new("bingo.command.lobby.restarting", "Restarting the server...", &[])
}

pub fn lobby_must_run(command: &str) -> Line {
    Line::new("bingo.command.lobby.must_run", "Error: You must run '%s' before this command.", &[command])
}

/// Lobby Mode could not be turned on; the reason is in the server's log.
pub fn lobby_not_turned_on() -> Line {
    Line::new("bingo.native.lobby_not_turned_on", "Lobby Mode could not be turned on. The server log says why.", &[])
}

/// The server did not take the stop: Lobby Mode begins with its next start.
pub fn lobby_restart_needed() -> Line {
    Line::new("bingo.native.lobby_restart_needed", "Restart the server to begin Lobby Mode.", &[])
}

/// The game did not start. `all_in_lobby` says whether every player was sent back to the lobby: when one was not (a dead
/// player on the death screen, say), the line does not claim that everyone is there.
pub fn start_failed(all_in_lobby: bool) -> Line {
    if all_in_lobby {
        Line::new("bingo.native.start_failed", "The game did not start: the worlds could not be reset. Everyone is back in the lobby.", &[])
    } else {
        Line::new(
            "bingo.native.start_failed_some_not_moved",
            "The game did not start: the worlds could not be reset. Some players could not be sent back to the lobby yet; they are not in it.",
            &[],
        )
    }
}

/// `Game duration: %s`.
pub fn game_duration(clock: &str) -> Line {
    Line::new("bingo.game.end.duration", "Game duration: %s", &[clock])
}

/// The rule of dashes that frames the start and the end (the original's `game_start.json` and `game_end.json`).
pub fn separator() -> String {
    "┄".repeat(40)
}

/// The time as the original's `formatString` writes it: days, hours (when any), then minutes and seconds with two
/// digits, for example `1h 02m 03s`.
pub fn duration_text(millis: i64) -> String {
    let secs = millis.max(0) / 1000;
    let (days, hours) = (secs / 86_400, secs % 86_400 / 3_600);
    let (minutes, seconds) = (secs % 3_600 / 60, secs % 60);
    let mut out = String::new();
    if days > 0 {
        out.push_str(&format!("{days}d "));
    }
    if hours > 0 {
        out.push_str(&format!("{hours}h "));
    }
    out.push_str(&format!("{minutes:02}m {seconds:02}s"));
    out
}

/// The time as the lobby's countdown and the ranking write it (`formatHHMMSS`): `H:MM:SS` from an hour on, else `M:SS`.
/// The minutes are not padded there, as the original's `"%d:%02d"` does not pad them.
pub fn clock_text(millis: i64) -> String {
    let secs = millis.max(0) / 1000;
    let (hours, minutes, seconds) = (secs / 3_600, secs % 3_600 / 60, secs % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// `1 line` or `2 lines`, `1 item` or `3 items`, `1 card` or `2 cards`.
pub fn count_text(count: u32, one: &str, many: &str) -> String {
    if count == 1 {
        format!("{count} {one}")
    } else {
        format!("{count} {many}")
    }
}

/// A team's score as the ranking writes it: `2 cards, 1 line, 3 items` (the parts it has, or `0`).
pub fn score_text(score: crate::score_update::TeamScore) -> String {
    let mut parts = Vec::new();
    if score.cards > 0 {
        parts.push(count_text(score.cards as u32, "card", "cards"));
    }
    if score.lines > 0 {
        parts.push(count_text(score.lines as u32, "line", "lines"));
    }
    if score.items > 0 {
        parts.push(count_text(score.items as u32, "item", "items"));
    }
    if parts.is_empty() {
        return "0".to_string();
    }
    parts.join(", ")
}

/// One row of the ranking in the end's chat: `1. Red - 2 lines, 3 items - 1m 30s`.
pub fn score_row(place: usize, team: &str, score: &str, duration: &str) -> String {
    format!("{place}. {team} - {score} - {duration}")
}

// The start warnings (`GameService.start`) are replies to the command that starts the game, so they are plain English.

/// The lockout warning: lockout with a lines goal and more than one team may stall, so the start waits for a choice.
pub fn lockout_with_lines_goal(goal: &str) -> String {
    format!(
        "Lockout is enabled, but the card goal is {goal} - this might cause a stalemate. You may want this instead: stalemate do_nothing. Use start ignore_warnings to start anyway."
    )
}

/// The warning that the goal is met by the card before play: the start is refused even with `ignore_warnings`, as in
/// the original.
pub fn goal_already_met(goal: &str, completed: &str) -> String {
    format!("The goal is set to {goal}, but the card already has {completed} completed!")
}

// Replies to `bingo kit`: plain English.

pub const KIT_USAGE: &str = "Usage: kit [add <item> [count] | remove <item> | clear]";
pub const KIT_ADD_USAGE: &str = "Usage: kit add <item> [count]";
pub const KIT_EMPTY: &str = "Kit: none. Team players get nothing at the start.";
pub const KIT_ONLY_BEFORE_START: &str = "The kit can be changed only before the game starts.";
pub const KIT_CLEARED: &str = "Kit cleared.";

pub fn unknown_item(name: &str) -> String {
    format!("Unknown item '{name}'. Use an item id such as diamond or minecraft:diamond.")
}

pub fn kit_list(items: &str) -> String {
    format!("Kit: {items}. Team players get these at the start of each round.")
}

pub fn kit_full(max: usize) -> String {
    format!("The kit has {max} items already. Remove one first.")
}

pub fn kit_added(item: &str, count: u32) -> String {
    format!("Kit: {count} {item} set.")
}

pub fn kit_removed(item: &str) -> String {
    format!("Kit: {item} removed.")
}

pub fn not_in_kit(item: &str) -> String {
    format!("{item} is not in the kit.")
}
