//! What happens to the players themselves around a round (the original's `PlayerController`): the reset of their
//! inventory and progress, and what they are given.
use super::*;

/// The custom data of the elytra mode's items (`ElytraService`, with the tags of `Constants.kt`): they vanish when
/// dropped or on death, never score, and the mode gives them again. The last key tells the two apart.
const ELYTRA_DATA: &str = "custom_data={bingo_vanish:1b,bingo_keep:1b,bingo_ignore:1b,bingo_elytra:1b}";
const ROCKET_DATA: &str = "custom_data={bingo_vanish:1b,bingo_keep:1b,bingo_ignore:1b,bingo_rocket:1b}";
const ELYTRA_TAG: &str = "bingo_elytra";
const ROCKET_TAG: &str = "bingo_rocket";
/// The rockets a player with the elytra mode always holds.
const ROCKETS: u32 = 2;
/// Mixed into the world's seed for the ring's start angle.
const SPREAD_SALT: u64 = 0x5350_5245_4144;
/// How many places along x are tried for one team before it is left where it is.
const SPREAD_TRIES: i32 = 16;
/// The chunks skipped after a place with nowhere to stand (the original skips 4 over an ocean).
const SPREAD_STEP: i32 = 4;

/// The chunks the teams spawn near (`SpreadPlayers.spreadGroups`): evenly on a ring around the origin whose length is
/// about `distance` chunks for each team, from the angle `theta`.
pub fn spread_ring(count: usize, distance: u32, theta: f64) -> Vec<(i32, i32)> {
    let radius = (f64::from(distance) * count as f64) / std::f64::consts::TAU;
    (0..count)
        .map(|i| {
            let angle = theta + i as f64 * std::f64::consts::TAU / count as f64;
            ((angle.sin() * radius) as i32, (angle.cos() * radius) as i32)
        })
        .collect()
}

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

    /// Puts each team at its own place on the ring: one member is placed on safe ground and the others join them.
    /// `spreadplayers` reads a chunk that is not loaded as empty air, and the places are far from anyone in a new world,
    /// so each is force-loaded (which loads it at once) around the command. A place with nowhere to stand moves along x.
    pub(super) fn spread_teams(&mut self, host: &mut dyn ServerHost, players: &[Player]) {
        let teams: Vec<Vec<&Player>> = self
            .teams
            .teams()
            .into_iter()
            .map(|key| {
                let members = self.teams.members(key);
                members.into_iter().filter_map(|m| players.iter().find(|p| p.uuid == m)).collect::<Vec<_>>()
            })
            .filter(|members| !members.is_empty())
            .collect();
        let seed = self.world_seed.unwrap_or(self.seed) ^ SPREAD_SALT;
        let unit = (Rng::new(seed).next_u64() >> 11) as f64 / (1u64 << 53) as f64;
        let ring = spread_ring(teams.len(), self.rules.spawn_distance, unit * std::f64::consts::TAU);
        for (members, (chunk_x, chunk_z)) in teams.iter().zip(ring) {
            let first = &members[0].name;
            if !spread_one(host, first, chunk_x, chunk_z) {
                host.warn(&format!("bingo: no safe spawn found for the team of {first}"));
            }
            for mate in &members[1..] {
                host.command(&format!("tp {} {first}", mate.name));
            }
        }
        // The lobby flow's check that everyone reached the world's spawn would take the teams straight back there.
        self.world.end_settle();
    }

    /// The elytra mode, on every tick of play (`PlayerController.onGameTick`, `ElytraService.giveElytra`): each team
    /// player who is not watching has an unbreakable elytra, on the chest when that is free, and two plain rockets. A
    /// host that cannot read inventories gets nothing, rather than a new elytra on every tick.
    pub(super) fn tick_elytra(&mut self, host: &mut dyn ServerHost) {
        // The round's own `clear` runs after the tick that queued it: what is held now is still the old inventory.
        if self.game.status() != GameStatus::Playing || !self.rules.elytra || self.ticks <= self.round_began + 1 {
            return;
        }
        for player in host.players() {
            if self.teams.team_of(player.uuid).is_none() {
                continue;
            }
            let watching = host
                .world_port()
                .is_some_and(|port| port.player_mode(player.uuid) == Some(world_reset::Mode::Spectator));
            if watching {
                continue;
            }
            let name = &player.name;
            if host.tagged_items(player.uuid, ELYTRA_TAG) == Some(0) {
                let item = format!("minecraft:elytra[unbreakable={{}},{ELYTRA_DATA}]");
                if host.chest_slot_empty(player.uuid) == Some(false) {
                    host.command(&format!("give {name} {item}"));
                } else {
                    host.command(&format!("item replace entity {name} armor.chest with {item}"));
                }
            }
            if let Some(rockets) = host.tagged_items(player.uuid, ROCKET_TAG).filter(|&count| count < ROCKETS) {
                host.command(&format!("give {name} minecraft:firework_rocket[{ROCKET_DATA}] {}", ROCKETS - rockets));
            }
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

/// Places one player on safe ground in the chunk, or in one of the next ones along x. A host that cannot say whether a
/// command worked gets the commands for the first chunk, queued.
fn spread_one(host: &mut dyn ServerHost, name: &str, chunk_x: i32, chunk_z: i32) -> bool {
    let step = if chunk_x < 0 { -SPREAD_STEP } else { SPREAD_STEP };
    for attempt in 0..SPREAD_TRIES {
        let x = (chunk_x + attempt * step) * 16 + 8;
        let z = chunk_z * 16 + 8;
        let within = "execute in minecraft:overworld run";
        let load = format!("{within} forceload add {x} {z}");
        // A range of 7 around the middle keeps every point tried inside the loaded chunk.
        let spread = format!("{within} spreadplayers {x} {z} 0 7 false {name}");
        let unload = format!("{within} forceload remove {x} {z}");
        if host.command_result(&load).is_none() {
            for command in [load, spread, unload] {
                host.command(&command);
            }
            return true;
        }
        let placed = host.command_result(&spread).is_some_and(|count| count > 0);
        host.command_result(&unload);
        if placed {
            return true;
        }
    }
    false
}
