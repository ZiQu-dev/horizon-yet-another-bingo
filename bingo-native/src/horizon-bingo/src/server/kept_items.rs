//! Where a kept item goes back into a player's inventory: the slot choice of `LivingEntityMixin.addPickBlock` and of the
//! `Inventory.add` fallback in `LivingEntityMixin.dropPlayerItem` (the original's `PlayerEntityMixinHandler.shouldKeepDrop`
//! keeps the lobby book). Only the choice lives here; the adapter reads the occupied slots and writes the stack.
//!
//! Slots are `Inventory`'s numbers: 0 to 35 the main inventory, 0 to 8 the hotbar.

/// The main inventory's slots (hotbar included).
pub const INVENTORY_SLOTS: usize = 36;
/// The hotbar's slots, the first nine of the inventory.
pub const HOTBAR_SLOTS: usize = 9;

/// The first free inventory slot, from 0 (`Inventory.getFreeSlot`).
pub fn first_free(occupied: &[bool; INVENTORY_SLOTS]) -> Option<usize> {
    occupied.iter().position(|&taken| !taken)
}

/// The inventory slot for a tossed kept stack, given the player's `held` hotbar slot (the selected one) and which
/// inventory slots are `occupied`. A player who drops the item empties the main hand first, so `addPickBlock` puts the
/// stack into the held slot, which is then the selected one again. If the held slot still holds something (the main hand
/// was not emptied), the original falls back to `Inventory.add`: the first free slot. None when no slot is free, and the
/// stack is lost, as the original loses it. The kept items are unstackable, so no slot with room for the same stack is
/// looked for first.
pub fn toss_slot(held: usize, occupied: &[bool; INVENTORY_SLOTS]) -> Option<usize> {
    let held = held.min(HOTBAR_SLOTS - 1);
    if occupied[held] { first_free(occupied) } else { Some(held) }
}
