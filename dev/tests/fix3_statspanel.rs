//! The lobby stats panel (`StatsLobbyController`): the favourite team and its share, the `N of M` win streak, who the panel
//! shows as players step on the plate (5 s before another player takes over, 10 s after nobody stands on it), and where the
//! panel's texts stand around the armour stand. Expected values are worked out by hand from the original's rules.
use horizon_bingo::server::stats_panel::{self, Showing, Step};
use horizon_bingo::server::store::{HistoryEntry, HistoryPlayer, HistoryTeam};

const ALICE: u128 = 0xa1;

/// A round Alice played on `team`; her team won it when `won`, the other team (blue, or red for blue) otherwise.
fn round(id: u128, team: &str, won: bool) -> HistoryEntry {
    let winner = if won { team.to_string() } else if team == "bingo_blue" { "bingo_red".to_string() } else { "bingo_blue".to_string() };
    HistoryEntry {
        id,
        ended_at_ms: 1_700_000_000_000,
        duration_ms: 60_000,
        winner: Some(winner.clone()),
        forfeit: false,
        teams: vec![HistoryTeam { key: winner, name: "Team".into(), items: 0, lines: 0, won: true }],
        players: vec![HistoryPlayer { uuid: ALICE, name: "Alice".into(), team: team.into(), items: 0 }],
        rules: None,
    }
}

#[test]
fn favourite_team_is_the_most_played_with_its_share_and_the_lower_key_on_a_tie() {
    // Red twice, blue once: red, a share of two rounds in three, shown as 66 percent.
    let history = [round(1, "bingo_red", true), round(2, "bingo_blue", false), round(3, "bingo_red", false)];
    let summary = stats_panel::summary(&history, ALICE, (2023, 11));
    let (team, share) = summary.favorite.clone().expect("a favourite team");
    assert_eq!(team, "bingo_red");
    assert_eq!(stats_panel::favorite_percent(share), 66);

    // One round each: the tie goes to `bingo_blue`, the lower key.
    let tie = [round(1, "bingo_red", true), round(2, "bingo_blue", true)];
    let summary = stats_panel::summary(&tie, ALICE, (2023, 11));
    assert_eq!(summary.favorite.map(|(team, _)| team), Some("bingo_blue".to_string()));
}

#[test]
fn win_streak_reads_current_of_best_only_once_a_best_exists() {
    // Won three, lost one, won two: the current streak is 2, the best 3.
    let history = [
        round(1, "bingo_red", true),
        round(2, "bingo_red", true),
        round(3, "bingo_red", true),
        round(4, "bingo_red", false),
        round(5, "bingo_red", true),
        round(6, "bingo_red", true),
    ];
    let summary = stats_panel::summary(&history, ALICE, (2023, 11));
    assert_eq!(stats_panel::win_streak_text(&summary), "2 of 3");

    // Never a win: no best row, so the panel shows the bare current streak.
    let losses = [round(1, "bingo_red", false)];
    let summary = stats_panel::summary(&losses, ALICE, (2023, 11));
    assert_eq!(stats_panel::win_streak_text(&summary), "0");
}

#[test]
fn panel_follows_the_plate_with_the_original_delays() {
    const P: u128 = 0x51;
    const Q: u128 = 0x52;
    let mut panel = Showing::default();
    assert_eq!(panel.step(0, Some(P)), Step::Show(P));
    // Q steps on 2 s after P's change: P is still in charge for 5 s.
    assert_eq!(panel.step(2_000, Some(Q)), Step::Keep);
    // P is still standing at 3 s: that refreshes P's change time to 3 s.
    assert_eq!(panel.step(3_000, Some(P)), Step::Keep);
    assert_eq!(panel.step(3_500, None), Step::Keep);
    // Q at 7 s is 4 s after the last change (3 s): still too soon.
    assert_eq!(panel.step(7_000, Some(Q)), Step::Keep);
    // Q at 8.5 s is 5.5 s after it: Q takes the panel.
    assert_eq!(panel.step(8_500, Some(Q)), Step::Show(Q));
    // Nobody stands from 8.6 s: exactly 10 s after the change is not yet past the reset, 10.1 s is.
    assert_eq!(panel.step(8_600, None), Step::Keep);
    assert_eq!(panel.step(18_500, None), Step::Keep);
    assert_eq!(panel.step(18_600, None), Step::Clear);
    // With the panel clear, the next player on the plate is shown at once.
    assert_eq!(panel.step(18_700, Some(P)), Step::Show(P));
}

#[test]
fn texts_stand_beside_the_armour_stand_turned_by_its_yaw() {
    let stand = [10.0, 20.0, 30.0];
    // Facing yaw 0: the all-time column 1.8 blocks to the left of the stand's middle, the name 2.2 up.
    let left = stats_panel::stand_point(stand, 0.0, [-1.8, 0.5, 0.0]);
    assert_close(left, [8.2, 20.5, 30.0]);
    assert_close(stats_panel::stand_point(stand, 0.0, [0.0, 2.2, 0.0]), [10.0, 22.2, 30.0]);
    // Yaw 90: the same local offset turns to the other axis.
    assert_close(stats_panel::stand_point(stand, 90.0, [-1.8, 0.5, 0.0]), [10.0, 20.5, 28.2]);
    // The texts keep the stand's yaw within a quarter turn.
    assert!((stats_panel::display_yaw(30.0) - 30.0).abs() < 1e-4);
}

fn assert_close(actual: [f64; 3], expected: [f64; 3]) {
    for axis in 0..3 {
        assert!((actual[axis] - expected[axis]).abs() < 1e-9, "axis {axis}: {actual:?} != {expected:?}");
    }
}

#[test]
fn the_columns_use_the_originals_rule_and_the_bare_team_name() {
    // `StatsLobbyController`: the divider is the escape \uD83E\uDF2D (U+1FB2D, a horizontal bar) 28 times, and the
    // favourite team is `getName(teamNameKey = null)`: its bare name, not "Red Team".
    let summary = stats_panel::Summary {
        all: Default::default(),
        monthly: Default::default(),
        favorite: Some(("bingo_red".into(), 0.5)),
        win_streak: 1,
        best_streak: Some(3),
    };
    let commands = stats_panel::show_commands([0.0; 3], 0.0, "Alice", &summary).join("\n");
    assert!(commands.contains(&"\u{1FB2D}".repeat(28)));
    assert!(commands.contains("bingo.team.red") && !commands.contains("bingo.team.name"));
}
