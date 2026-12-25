//! The look tooltip for the entity the crosshair is on, whatever its kind: the original keys `tooltipsByEntity` by the
//! UUID of an interaction entity (a menu button), not a player, and `TooltipHudRenderer` shows it after 20 ticks on that
//! entity. The adapter answers `looked_at_player` with the crosshair entity's UUID, so this path must take any UUID.
//! Expected values are worked out from the Kotlin (`tick`, 20 ticks), never from the code under test.
use horizon_bingo::hud_tooltip::LookTooltip;
use horizon_bingo::state::HudState;
use horizon_bingo::text::Text;
use horizon_bingo::text_plain::Lang;
use horizon_bingo::tooltip_v2::TooltipPacket;
use horizon_bingo::ui_draw::UiDraw;

const GUI: (i32, i32) = (853, 481);
/// An interaction entity's UUID, as the server sends it in `tooltip_v2` (not a player's).
const BUTTON: u128 = 0x0123_4567_89ab_cdef_fedc_ba98_7654_3210;

fn no_lang(_: &str) -> Option<String> {
    None
}

fn lang() -> Lang<'static> {
    &no_lang
}

fn width6(s: &str) -> i32 {
    6 * s.chars().count() as i32
}

fn at(tick: u64) -> u64 {
    1000 + 50 * (tick - 100)
}

#[test]
fn a_button_entity_tooltip_shows_on_the_20th_tick_of_looking_at_it_and_not_before() {
    let mut hud = HudState::new();
    let text = vec![Text::plain("Auto Shuffle"), Text::plain("Shuffles the teams")];
    hud.tooltips_by_entity.insert(BUTTON, TooltipPacket { text, entity_id: BUTTON });
    let mut tip = LookTooltip::default();
    for tick in 100..=119 {
        tip.update(Some(BUTTON), &hud, tick, at(tick));
        assert!(tip.draw(&hud, at(tick), GUI, lang(), &width6).is_empty(), "tick {tick}");
    }
    tip.update(Some(BUTTON), &hud, 120, at(120));
    match tip.draw(&hud, at(120), GUI, lang(), &width6).as_slice() {
        [UiDraw::Tooltip { lines, .. }] => assert_eq!(lines, &["Auto Shuffle", "Shuffles the teams"]),
        other => panic!("expected one tooltip, got {other:?}"),
    }
}

#[test]
fn a_block_under_the_crosshair_never_shows_an_entity_tooltip() {
    let mut hud = HudState::new();
    hud.tooltips_by_entity.insert(BUTTON, TooltipPacket { text: vec![Text::plain("x")], entity_id: BUTTON });
    let mut tip = LookTooltip::default();
    for tick in 100..=140 {
        tip.update(None, &hud, tick, at(tick));
    }
    assert!(tip.draw(&hud, at(140), GUI, lang(), &width6).is_empty());
}
