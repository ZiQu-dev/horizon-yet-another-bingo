//! Where a kept item (the lobby book) goes back into a player's inventory, against the original mod (2.15.1).
//!
//! Sources, read from /home/mateusz/bingo-horizon-port/orig/mc26.3/src/main/java/me/jfenn/bingo/mixin/LivingEntityMixin.java:
//! - `dropPlayerItem` (lines 42-62): a dropped kept stack goes to `addPickBlock` only when `retainOwnership` is set and
//!   the main hand is empty; otherwise to `Inventory.add`, the first free slot.
//! - `addPickBlock` (lines 19-40): with no slot to merge into, the stack goes to the selected hotbar slot when that slot
//!   is free, which is the held slot the drop emptied.
//!
//! Expected values are worked out by hand from those rules, with the held slot and the occupied slots given.
use horizon_bingo::server::kept_items::{first_free, toss_slot, INVENTORY_SLOTS};

fn occupied(taken: &[usize]) -> [bool; INVENTORY_SLOTS] {
    let mut slots = [false; INVENTORY_SLOTS];
    for &slot in taken {
        slots[slot] = true;
    }
    slots
}

#[test]
fn a_tossed_book_goes_back_into_the_held_slot() {
    // The book was held in slot 3 and dropped with the hand emptied: slot 3 is free, so the book lands there,
    // whatever else the inventory holds (not the first free slot, which would be 0 here).
    assert_eq!(toss_slot(3, &occupied(&[1, 2, 10, 20])), Some(3));
}

#[test]
fn a_tossed_book_with_the_held_slot_still_taken_takes_the_first_free_slot() {
    // The main hand still holds an item: `Inventory.add` gives the first free slot, slot 4 here.
    assert_eq!(toss_slot(3, &occupied(&[0, 1, 2, 3])), Some(4));
}

#[test]
fn a_tossed_book_is_lost_when_the_inventory_is_full() {
    let full = [true; INVENTORY_SLOTS];
    assert_eq!(toss_slot(0, &full), None);
}

#[test]
fn a_book_kept_through_a_death_takes_the_first_free_inventory_slot() {
    // `Inventory.add` in the fallback: the first free slot of the main inventory, hotbar included.
    assert_eq!(first_free(&occupied(&[0, 1, 2, 4])), Some(3));
    assert_eq!(first_free(&occupied(&(0..INVENTORY_SLOTS).collect::<Vec<_>>())), None);
}
