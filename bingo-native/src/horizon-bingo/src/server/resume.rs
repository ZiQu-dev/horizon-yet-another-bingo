//! What Keep Playing (`/bingo resume` and the postgame vote) does to an ended game, and the button text that names it
//! (`GameResumeService.getResumeInfo` and `getResumeDescription`). The port keeps one goal for every team, so a goal
//! raised by Keep Playing raises it for every team, where the original raises only the winning card's goal.

use super::options::Goal;
use super::texts::{self, duration_text, Line};

/// The original's `GameResumeInfo` choices this port carries out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resume {
    /// Play on as before (no team has finished and the time limit is not near).
    KeepPlaying,
    /// No team has finished and the time limit is nearly over: the limit grows by the extension.
    IncreaseTimeLimit,
    /// A team has won a goal that can grow: the goal becomes `goal`. `supports_full_card` is false with `ReplaceGoals`,
    /// where a goal never reads as a full card (`BingoGoal.format`).
    IncreaseGoal { goal: Goal, supports_full_card: bool },
    /// A team has won but some teams are still playing: the game ends only when every team has won.
    WaitUntilAllWin,
    /// Every team has finished: the game goes on with no card limit.
    InfiniteMode,
}

/// What the ended game looks like, from the state the choice reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Situation {
    /// No team has finished its card (`canResumeAllCards`).
    pub no_team_finished: bool,
    /// Some team has not finished its card.
    pub unfinished_teams: bool,
    /// A time limit is set and under 30 seconds away, or already run out (`isNearTimeLimit`).
    pub near_time_limit: bool,
    /// The goal of the round when a team has won it (`canIncreaseCardGoal`); `None` when no team has won.
    pub winner_goal: Option<Goal>,
    /// The round's win condition is `ReplaceGoals`.
    pub replace_goals: bool,
}

/// The choice for a situation, in the original's order.
pub fn choose(situation: Situation) -> Resume {
    if situation.no_team_finished {
        if situation.near_time_limit {
            Resume::IncreaseTimeLimit
        } else {
            Resume::KeepPlaying
        }
    } else if let Some(goal) = situation.winner_goal.and_then(|goal| raised_goal(goal, situation.replace_goals)) {
        Resume::IncreaseGoal { goal, supports_full_card: !situation.replace_goals }
    } else if situation.unfinished_teams {
        Resume::WaitUntilAllWin
    } else {
        Resume::InfiniteMode
    }
}

/// Whether a goal is a full card (`BingoGoal.isFullCard`): 25 items or 11 lines or more, and `FullCard` (25 items).
pub fn is_full_card(goal: Goal) -> bool {
    match goal {
        Goal::Lines(lines) => lines >= 11,
        Goal::Items(items) => items >= 25,
        Goal::FullCard => true,
    }
}

/// The goal a winning card's goal grows to (`GameResumeService.getResumeInfo`), or `None` when it cannot grow: a full
/// card does not, unless goals are replaced. Replaced goals grow by 5 lines or 25 items, others by 2 lines or 8 items
/// (at most a full card). `FullCard` is `Items(25)`.
pub fn raised_goal(goal: Goal, replace_goals: bool) -> Option<Goal> {
    if !replace_goals && is_full_card(goal) {
        return None;
    }
    Some(match (goal, replace_goals) {
        (Goal::Lines(lines), true) => Goal::Lines(lines + 5),
        (Goal::Lines(lines), false) => Goal::Lines(lines + 2),
        (Goal::Items(items), true) => Goal::Items(items + 25),
        (Goal::FullCard, true) => Goal::Items(25 + 25),
        (Goal::Items(items), false) => Goal::Items((items + 8).min(25)),
        (Goal::FullCard, false) => return None,
    })
}

/// Whether a time limit is near its end, given the time left in milliseconds (`None` without a limit).
pub fn near_time_limit(remaining_ms: Option<i64>) -> bool {
    remaining_ms.is_some_and(|ms| ms < 30_000)
}

/// The Keep Playing button's text for a choice (`getResumeDescription`). `extend_secs` is the time the limit grows by.
pub fn description(resume: Resume, extend_secs: i32) -> Line {
    match resume {
        Resume::KeepPlaying => texts::keep_playing(),
        Resume::IncreaseTimeLimit => texts::extend_time_limit_by(&duration_text(extend_secs.max(0) as i64 * 1000)),
        Resume::IncreaseGoal { goal, supports_full_card } => {
            let shown = if supports_full_card && is_full_card(goal) { Goal::FullCard } else { goal };
            texts::extend_goal_to(&texts::lobby_panel_goal_value(shown).render())
        }
        Resume::WaitUntilAllWin => texts::extend_game_to_all_win(&texts::all_teams_win().render()),
        Resume::InfiniteMode => texts::extend_game_to_infinite(),
    }
}
