//! Closing the card screen slides the entrance card back to its HUD spot (`BingoHudScreen.requestClose`, which runs the
//! cards widget's X, Y and scale interpolations with `EXP_OUT_REVERSE`). The expected frames are the ones the opening
//! slide gives at its two ends, `elapsed = 0` (the HUD spot, scale 1) and no entrance (the row), so the close is checked
//! against the opening's own numbers.
use horizon_bingo::card_draw::{ItemNames, TeamColors};
use horizon_bingo::screen_cards::*;
use horizon_bingo::state::{empty_tile, ClientCard};

struct Names;
impl ItemNames for Names {
    fn item_name(&self, id: i32) -> Option<String> {
        Some(format!("item_{id}"))
    }
}

fn width6(s: &str) -> i32 {
    6 * s.chars().count() as i32
}

fn no_outline(_: &str) -> u32 {
    0
}

fn card() -> ClientCard {
    let mut c = ClientCard::new_for_tests();
    c.tiles = vec![empty_tile(); 25];
    c.tile_updated_at = vec![None; 25];
    c
}

/// Two cards, A (the entrance card) and B, in the same 400 x 200 widget as the screen tests.
fn frame_of(entrance: bool, elapsed_ms: u64, leaving: Option<f32>) -> CardsFrame {
    let c = card();
    let col = TeamColors::default();
    let slots = [
        CardSlot { team: Some("A".into()), card: &c, colors: &col, team_name: None },
        CardSlot { team: Some("B".into()), card: &c, colors: &col, team_name: None },
    ];
    let (o, n, w) = (no_outline, Names, width6);
    let lang = |_: &str| None;
    let input = CardsInput {
        area: Area { x: 200.0, y: 100.0, width: 400, height: 200 },
        slots: &slots,
        winner: None,
        entrance: entrance.then(|| Entrance {
            team: Some("A".into()),
            from_x: 0.0,
            from_y: 0.0,
            from_scale: 1.0,
            duration_ms: 150,
        }),
        elapsed_ms,
        now_ms: 0,
        opacity: 1.0,
        selectable: true,
        mouse: (-1, -1),
        show_outlines: false,
        team_outline: &o,
        items: &n,
        images: None,
        lang: &lang,
        text_width: &w,
    };
    let scroll = CardsScroll::starting_at(0.0);
    match leaving {
        Some(progress) => frame_leaving(&input, &scroll, progress),
        None => frame(&input, &scroll),
    }
}

#[test]
fn closing_ends_with_the_card_at_its_hud_spot_as_the_opening_started() {
    // Progress 0 is the end of the close: the cards are where the opening slide starts (top left, scale 1).
    let at_hud = frame_of(true, 0, None);
    assert_eq!(frame_of(true, 0, Some(0.0)).draws, at_hud.draws);
    assert_ne!(frame_of(true, 0, Some(0.0)).draws, frame_of(false, 0, None).draws, "the HUD spot is not the row");
}

#[test]
fn closing_starts_from_the_row_where_the_card_stands() {
    // Progress 1 is the start of the close: the layout is unchanged, so the first closing frame matches the row.
    let row = frame_of(false, 0, None);
    assert_eq!(frame_of(true, 0, Some(1.0)).draws, row.draws);
}

#[test]
fn a_closing_frame_between_the_two_ends_moves_the_card_part_way() {
    let row = frame_of(false, 0, None);
    let hud = frame_of(true, 0, None);
    let mid = frame_of(true, 0, Some(0.5));
    assert_ne!(mid.draws, row.draws);
    assert_ne!(mid.draws, hud.draws);
}
