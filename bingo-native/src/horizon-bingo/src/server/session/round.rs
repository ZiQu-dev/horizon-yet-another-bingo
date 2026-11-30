//! What happens to the players themselves around a round (the original's `PlayerController`): the reset of their
//! inventory and progress, and what they are given.
use super::*;

impl Session {
    /// A player starts clean (`PlayerController.respawnPlayer`): no items, no effects, full health and hunger, no
    /// experience, no advancements and no statistics. The original does this on the way into a game and back into the
    /// lobby. The engine's world reset keeps all of this with the player, so it has to be done here.
    pub(super) fn reset_player(&mut self, host: &mut dyn ServerHost, uuid: u128, name: &str) {
        for command in [
            format!("clear {name}"),
            format!("effect clear {name}"),
            format!("effect give {name} minecraft:instant_health 1 10 true"),
            format!("effect give {name} minecraft:saturation 1 20 true"),
            format!("xp set {name} 0 levels"),
            format!("xp set {name} 0 points"),
            format!("advancement revoke {name} everything"),
        ] {
            host.command(&command);
        }
        host.reset_stats(uuid);
        host.forget_advancements(uuid);
        // `effect clear` took the night vision too: the controller gives it again.
        self.night_vision.remove(&uuid);
        // What they held is gone. The next inventory change reports what they have.
        if let Some(held) = self.held.get_mut(&uuid) {
            held.clear();
        }
    }

    /// What a team player gets as the round begins (`respawnPlayer` in PLAYING): every recipe (`isUnlockRecipes`, on by
    /// default) and the starting kit.
    pub(super) fn equip_player(&self, host: &mut dyn ServerHost, name: &str) {
        host.command(&format!("recipe give {name} *"));
        for command in self.rules.kit.give_commands(name) {
            host.command(&command);
        }
    }

    /// A player is back after a death (the engine's `player_respawned`). The death took every effect, so the night
    /// vision is given again. With keep inventory off a team player gets the starting kit again
    /// (`PlayerController.onPlayerRespawn`).
    pub fn on_respawn(&mut self, host: &mut dyn ServerHost, uuid: u128) {
        self.ensure_loaded(host);
        self.night_vision.remove(&uuid);
        if self.game.status() != GameStatus::Playing || self.rules.keep_inventory || self.teams.team_of(uuid).is_none() {
            return;
        }
        let Some(player) = host.players().into_iter().find(|p| p.uuid == uuid) else { return };
        for command in self.rules.kit.give_commands(&player.name) {
            host.command(&command);
        }
    }
}

/// Makes the place a player stands at their respawn point, so a death brings them back there and not to the world's
/// spawn (`SpawnService.teleportPlayer`'s forced spawn point).
pub(super) fn set_spawn_here(host: &mut dyn ServerHost, name: &str) {
    host.command(&format!("execute at {name} run spawnpoint {name} ~ ~ ~"));
}
