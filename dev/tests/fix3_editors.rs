//! Tier steppers of the lobby menu's Items page: the original's `ItemDistribution` tiles (`+` and `-` per tier, the count
//! between them, `allowInvalid`: a draft that does not add up to the card's 25 squares is kept and not run).
use horizon_bingo::server::menu::{self, Action, Outcome, Page, View};
use horizon_bingo::server::options::Options;

fn view(rules: &Options, operator: bool) -> View<'_> {
    View {
        rules,
        pregame: true,
        operator,
    }
}

fn rules_with(counts: [usize; 5]) -> Options {
    let mut rules = Options::default();
    rules.tier_counts = counts;
    rules
}

#[test]
fn items_page_links_to_tier_steppers_opened_on_the_round_counts() {
    let rules = rules_with([0, 0, 0, 9, 16]);
    let link = menu::contents(&Page::Items, &view(&rules, true))[20]
        .clone()
        .expect("the Items page has a tier counts link at slot 20");
    assert_eq!(link.name, "Tier counts");
    assert_eq!(link.action, Action::Open(Page::Tiers([0, 0, 0, 9, 16])));
}

#[test]
fn a_stepper_that_leaves_the_total_off_25_keeps_a_draft() {
    // 24 squares on the card: adding one to A makes 25 and runs the command, but one more to A makes 26.
    let rules = rules_with([0, 0, 0, 9, 16]);
    let draft = Page::Tiers([0, 0, 0, 9, 15]);
    assert_eq!(
        menu::click(&draft, 3, &view(&rules, true)),
        Outcome::Commit {
            page: Page::Tiers([0, 1, 0, 9, 15]),
            line: "difficulty 0 1 0 9 15".to_string(),
        }
    );

    let over = Page::Tiers([0, 0, 0, 9, 16]);
    assert_eq!(
        menu::click(&over, 3, &view(&rules, true)),
        Outcome::Show(Page::Tiers([0, 1, 0, 9, 16]))
    );
}

#[test]
fn minus_takes_a_square_away_and_stops_at_zero() {
    let rules = rules_with([0, 0, 0, 9, 16]);
    // Tier D's minus is slot 18 + 6 = 24; from 16 down to 15 the total is 24, so the draft is kept.
    assert_eq!(
        menu::click(&Page::Tiers([0, 0, 0, 9, 16]), 24, &view(&rules, true)),
        Outcome::Show(Page::Tiers([0, 0, 0, 9, 15]))
    );
    // Tier S is empty: its minus changes nothing.
    assert_eq!(
        menu::click(&Page::Tiers([0, 0, 0, 9, 16]), 20, &view(&rules, true)),
        Outcome::Show(Page::Tiers([0, 0, 0, 9, 16]))
    );
}

#[test]
fn only_an_operator_before_the_round_moves_a_stepper() {
    let rules = rules_with([0, 0, 0, 9, 16]);
    assert_eq!(
        menu::click(&Page::Tiers([0, 0, 0, 9, 16]), 3, &view(&rules, false)),
        Outcome::Tell(menu::NOT_OPERATOR.to_string())
    );
}
