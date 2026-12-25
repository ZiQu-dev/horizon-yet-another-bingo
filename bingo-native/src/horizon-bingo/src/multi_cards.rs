//! "Show multiple cards" on the HUD: where the cards other than the selected one are drawn.

use crate::card_draw::CARD_WIDTH;

/// `BingoHudController.drawHudCards`: the `index`-th of the other cards (in the order they are shown) is drawn at
/// `index + 1` card widths from the selected card, to its right, or to its left when the card is right-aligned. A card
/// whose far edge would lie outside the window (`window_w` GUI pixels wide) is not drawn: `None`.
pub fn extra_card_x(index: usize, card_x: f32, scale: f32, right_aligned: bool, window_w: f32) -> Option<f32> {
    let direction = if right_aligned { -1.0 } else { 1.0 };
    let step = CARD_WIDTH as f32 * scale;
    let x = card_x + (index as f32 + 1.0) * direction * step;
    let far_edge = card_x + (index as f32 + 2.0) * direction * step;
    if far_edge < 0.0 || far_edge > window_w {
        None
    } else {
        Some(x)
    }
}
