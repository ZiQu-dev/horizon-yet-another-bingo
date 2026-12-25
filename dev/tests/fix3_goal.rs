//! Keep Playing after a win raises the goal, as the original's `GameResumeService.getResumeInfo` does. Expected values
//! come from the original: `BingoGoal.MAX_ITEMS` (25) and `MAX_LINES` (11), the `+2 lines / +8 items` and
//! `+5 lines / +25 items` (Replace Goals) steps, and the button text `bingo.world.extend_goal_to` ("Extend goal to %s").
use horizon_bingo::server::options::Goal;
use horizon_bingo::server::resume::{choose, description, raised_goal, Resume, Situation};

fn won(goal: Goal, replace_goals: bool) -> Situation {
    Situation {
        no_team_finished: false,
        unfinished_teams: true,
        near_time_limit: false,
        winner_goal: Some(goal),
        replace_goals,
    }
}

#[test]
fn a_win_raises_the_goal_by_the_original_steps() {
    assert_eq!(raised_goal(Goal::Lines(3), false), Some(Goal::Lines(5)));
    assert_eq!(raised_goal(Goal::Items(10), false), Some(Goal::Items(18)));
    // Items grow by 8 but stop at a full card (25 items).
    assert_eq!(raised_goal(Goal::Items(20), false), Some(Goal::Items(25)));
    assert_eq!(raised_goal(Goal::Lines(4), true), Some(Goal::Lines(9)));
    assert_eq!(raised_goal(Goal::Items(3), true), Some(Goal::Items(28)));
    assert_eq!(raised_goal(Goal::FullCard, true), Some(Goal::Items(50)));
    // A full card (11 lines, 25 items) does not grow unless goals are replaced.
    assert_eq!(raised_goal(Goal::Lines(11), false), None);
    assert_eq!(raised_goal(Goal::FullCard, false), None);
}

#[test]
fn a_won_goal_that_can_grow_is_raised_before_the_game_waits_for_all_teams() {
    assert_eq!(choose(won(Goal::Lines(3), false)), Resume::IncreaseGoal { goal: Goal::Lines(5), supports_full_card: true });
    // The time limit does not come first once a goal can grow (`canResumeAllCards` is false after a win).
    let near = Situation { near_time_limit: true, ..won(Goal::Lines(3), false) };
    assert_eq!(choose(near), Resume::IncreaseGoal { goal: Goal::Lines(5), supports_full_card: true });
    // A full card cannot grow, so the game waits for every team.
    assert_eq!(choose(won(Goal::FullCard, false)), Resume::WaitUntilAllWin);
}

#[test]
fn the_button_names_the_raised_goal() {
    let raised = |goal, supports_full_card| description(Resume::IncreaseGoal { goal, supports_full_card }, 900).render();
    assert_eq!(raised(Goal::Items(18), true), "Extend goal to 18 items");
    assert_eq!(raised(Goal::Lines(5), true), "Extend goal to 5 lines");
    // A raised goal that reaches a full card reads as one, unless goals are replaced.
    assert_eq!(raised(Goal::Lines(12), true), "Extend goal to Full Card");
    assert_eq!(raised(Goal::Lines(16), false), "Extend goal to 16 lines");
}
