//! The elytra feature (`ElytraService.kt`): while the round plays, every team player keeps an unbreakable elytra and
//! two rockets. The stacks carry custom-data tags: they are found by them, they count for no square (`bingo_ignore`),
//! and the adapter lets them vanish when thrown or dropped on death (the original's `bingo_vanish`).
use super::host::ServerHost;
use super::types::Player;

/// Custom-data tag of both stacks: what vanishes, and what is taken back when the feature is turned off.
pub const GEAR_TAG: &str = "bingo_elytra_gear";
/// Custom-data tag of a stack that counts for no square.
pub const IGNORE_TAG: &str = "bingo_ignore";
const ELYTRA_TAG: &str = "bingo_elytra";
const ROCKET_TAG: &str = "bingo_rocket";
/// The rockets a player keeps.
const ROCKETS: u32 = 2;
/// Server ticks between two looks at the players' gear: the commands of one look have run well before the next.
pub const CHECK_TICKS: u64 = 5;
/// The items that stay off the cards while the feature is on (`CardService.kt`).
pub const EXCLUDED: [&str; 2] = ["minecraft:elytra", "minecraft:firework_rocket"];

fn item(name: &str, extra: &str, tag: &str) -> String {
    format!("minecraft:{name}[{extra}minecraft:custom_data={{{IGNORE_TAG}:1b,{GEAR_TAG}:1b,{tag}:1b}}]")
}

/// Gives `player` what they miss of the gear. Nothing for a player whose inventory the host cannot read.
pub fn give(host: &mut dyn ServerHost, player: &Player) {
    if host.tagged_item_count(player.uuid, ELYTRA_TAG) == Some(0) {
        let elytra = item("elytra", "minecraft:unbreakable={},", ELYTRA_TAG);
        // Worn at once when the chest slot is free (`giveOrEquipStack`).
        if host.chest_is_empty(player.uuid) == Some(true) {
            host.command(&format!("item replace entity {} armor.chest with {elytra}", player.name));
        } else {
            host.command(&format!("give {} {elytra}", player.name));
        }
    }
    if let Some(rockets) = host.tagged_item_count(player.uuid, ROCKET_TAG) {
        if rockets < ROCKETS {
            host.command(&format!("give {} {} {}", player.name, item("firework_rocket", "", ROCKET_TAG), ROCKETS - rockets));
        }
    }
}
