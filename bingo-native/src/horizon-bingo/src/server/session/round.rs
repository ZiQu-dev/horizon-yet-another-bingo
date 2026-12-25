//! What happens to the players themselves around a round (the original's `PlayerController`): the reset of their
//! inventory and progress, and what they are given.
use super::*;

/// The custom data of the elytra mode's items (`ElytraService`, with the tags of `Constants.kt`): they vanish when
/// dropped or on death, never score, and the mode gives them again. The last key tells the two apart.
const ELYTRA_DATA: &str = "custom_data={bingo_vanish:1b,bingo_keep:1b,bingo_ignore:1b,bingo_elytra:1b}";
const ROCKET_DATA: &str = "custom_data={bingo_vanish:1b,bingo_keep:1b,bingo_ignore:1b,bingo_rocket:1b}";
const ELYTRA_TAG: &str = "bingo_elytra";
const ROCKET_TAG: &str = "bingo_rocket";
/// The custom-data keys that find the two stacks again.
pub(super) const ELYTRA_GEAR: [&str; 2] = [ELYTRA_TAG, ROCKET_TAG];
/// The items that stay off the cards while the elytra mode is on (`CardService.kt`).
pub(super) const ELYTRA_EXCLUDED: [&str; 2] = ["minecraft:elytra", "minecraft:firework_rocket"];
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
        // The callers ask too: nothing of a player's is ever cleared outside Lobby Mode.
        if !self.options.lobby_mode {
            return;
        }
        for command in [
            format!("clear {name}"),
            format!("effect clear {name}"),
            format!("effect give {name} minecraft:instant_health 1 10 true"),
            format!("effect give {name} minecraft:saturation 1 20 true"),
            format!("xp set {name} 0 levels"),
            format!("xp set {name} 0 points"),
        ] {
            host.command(&command);
        }
        host.clear_advancements(uuid, name);
        self.reset_at.insert(uuid, self.ticks);
        host.clear_ender_chest(uuid);
        host.reset_stats(uuid);
        // `effect clear` took the night vision too: the controller gives it again.
        self.night_vision.remove(&uuid);
        // What they held is gone. The next inventory change reports what they have.
        if let Some(held) = self.held.get_mut(&uuid) {
            held.clear();
        }
    }

    /// What a team player gets as the round begins (`respawnPlayer` in PLAYING): every recipe, or none with
    /// `isUnlockRecipes` off, and the starting kit.
    pub(super) fn equip_player(&self, host: &mut dyn ServerHost, name: &str) {
        let verb = if self.rules.unlock_recipes { "give" } else { "take" };
        host.command(&format!("recipe {verb} {name} *"));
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
            // Every member goes to the team's block plus their own offset (`SpawnService.teleportPlayer`). The block is where
            // the first one stands, so they are moved last: moved earlier, their offset would add to everyone else's.
            for member in members[1..].iter().chain(&members[..1]) {
                let (offset_x, offset_z) = spawn_offset(seed, member.uuid);
                spawn_at_team_block(host, first, &member.name, offset_x, offset_z);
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
        if self.game.status() != GameStatus::Playing || !self.rules.elytra {
            return;
        }
        for player in host.players() {
            let just_reset = self.reset_at.get(&player.uuid).is_some_and(|&at| self.ticks <= at + 1);
            if self.teams.team_of(player.uuid).is_none() || just_reset {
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
                let worn = host.chest_slot_empty(player.uuid);
                // Outside Lobby Mode a slot that cannot be read may hold the player's own chestplate.
                if worn == Some(false) || (worn.is_none() && !self.options.lobby_mode) {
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

    /// Takes the elytra mode's own items from everyone (`ElytraService.takeElytra`).
    pub(super) fn take_elytra_gear(&self, host: &mut dyn ServerHost) {
        for player in host.players() {
            for tag in ELYTRA_GEAR {
                host.remove_tagged(player.uuid, tag);
            }
        }
    }

    /// A player joins a running game (`PlayerController.updateGameMode` on a join). A team member is back in survival and
    /// out of the lobby (their saved mode may be the countdown's, or the lobby's). One who missed the round's start
    /// begins clean, as a late joiner does. Anyone on no team watches,
    /// and is taken out of the lobby if that is where their saved player is.
    /// Outside Lobby Mode the player stays as they are.
    pub(super) fn rejoin_round(&mut self, host: &mut dyn ServerHost, player: &Player) {
        if !self.options.lobby_mode {
            return;
        }
        match self.teams.team_of(player.uuid) {
            Some(team) => {
                host.command(&format!("gamemode survival {}", player.name));
                leave_lobby(host, player.uuid);
                if self.missed_start.remove(&player.uuid) {
                    self.enter_round(host, player.uuid, &player.name, team);
                }
                self.save_playing(host);
            }
            None => {
                if !self.teams.is_spectator(player.uuid) {
                    // Joining a running game without a team: watch until `join <team>`.
                    self.teams.spectate(player.uuid);
                    self.save_playing(host);
                }
                host.command(&format!("gamemode spectator {}", player.name));
                leave_lobby(host, player.uuid);
            }
        }
    }

    /// `join <team>` while the game runs, onto a team that plays this round: the player starts afresh on it
    /// (`updateGameMode(forceReset)`). The callers check for the operator (`JoinCommand`, `COMMAND_JOIN_PLAYER`).
    // PORT-GAP: the original can also open a new team mid-game, with its own spawn and card.
    pub(super) fn join_midgame(&mut self, host: &mut dyn ServerHost, player: u128, team: &str) -> String {
        let key = format!("bingo_{}", team.to_lowercase().trim_start_matches("bingo_"));
        if !self.progress.contains_key(&key) {
            return format!("{} is not playing in this game.", team_name(&key));
        }
        if self.teams.team_of(player) == teams::preset(&key).map(|preset| preset.key) {
            return self.say(texts::already_on_team(team_name(&key)));
        }
        if let Err(error) = self.teams.join(player, &key) {
            return error;
        }
        let name = player_name(&*host, player);
        self.sync_team(host, player);
        self.missed_start.remove(&player);
        if self.options.lobby_mode {
            self.enter_round(host, player, &name, &key);
        }
        self.send_round(host, player);
        self.save_playing(host);
        self.say(texts::joined_team(&name, team_name(&key)))
    }

    /// Puts a player into the running round (`respawnPlayer` in PLAYING): clean, in survival, equipped, with a teammate
    /// (or at the world's spawn when none is online), which is where they respawn.
    fn enter_round(&mut self, host: &mut dyn ServerHost, uuid: u128, name: &str, team: &str) {
        let members = self.teams.members(team);
        let teammate = host
            .players()
            .into_iter()
            .find(|p| p.uuid != uuid && members.contains(&p.uuid) && !self.missed_start.contains(&p.uuid));
        self.reset_player(host, uuid, name);
        host.command(&format!("gamemode survival {name}"));
        match teammate {
            Some(teammate) => host.command(&format!("tp {name} {}", teammate.name)),
            None => leave_lobby(host, uuid),
        }
        set_spawn_here(host, name);
        self.equip_player(host, name);
    }

    /// `join spectators` while the game runs (`JoinCommand.joinSpectators`): the player leaves their team and watches.
    pub(super) fn leave_to_spectate(&mut self, host: &mut dyn ServerHost, player: u128) -> String {
        let name = player_name(&*host, player);
        let was_playing = self.teams.team_of(player).is_some();
        self.teams.spectate(player);
        self.missed_start.remove(&player);
        if was_playing {
            host.command(&format!("team leave {name}"));
            // `updateGameMode(forceReset)`: they keep nothing of the game they left.
            self.reset_player(host, player, &name);
        }
        if self.options.lobby_mode {
            host.command(&format!("gamemode spectator {name}"));
        }
        self.send_round(host, player);
        self.save_playing(host);
        "You are now a spectator.".to_string()
    }

    /// The game mode after a game (`updateGameMode` in POSTGAME): spectator for a client with the card HUD, creative for
    /// any other.
    pub(super) fn postgame_mode(&self, host: &mut dyn ServerHost, uuid: u128, name: &str) {
        if !self.options.lobby_mode {
            return;
        }
        let mode = if self.has_card_hud(uuid) { "spectator" } else { "creative" };
        host.command(&format!("gamemode {mode} {name}"));
    }

    /// Keep Playing: team players are back in survival and everyone else watches. Nothing they have is taken
    /// (the original does not reset on the way back from POSTGAME).
    pub(super) fn resume_modes(&self, host: &mut dyn ServerHost) {
        if !self.options.lobby_mode {
            return;
        }
        for player in host.players() {
            let mode = if self.teams.team_of(player.uuid).is_some() { "survival" } else { "spectator" };
            host.command(&format!("gamemode {mode} {}", player.name));
        }
    }

    /// `/spectator`: before a game the player leaves their team. After one it switches them between spectator and
    /// creative (`SpectatorCommand.toggleSpectator`).
    pub(super) fn spectator_command(&mut self, host: &mut dyn ServerHost, player: Option<u128>) -> String {
        let (GameStatus::Postgame, Some(uuid)) = (self.game.status(), player) else {
            return self.become_spectator(host, player);
        };
        let watching = host
            .world_port()
            .is_some_and(|port| port.player_mode(uuid) == Some(world_reset::Mode::Spectator));
        let mode = if watching { "creative" } else { "spectator" };
        let name = player_name(&*host, uuid);
        host.command(&format!("gamemode {mode} {name}"));
        String::new()
    }

    /// A player is back after a death (the engine's `player_respawned`). The death took every effect, so the night
    /// vision is given again. With keep inventory off a team player gets the starting kit again
    /// (`PlayerController.onPlayerRespawn`).
    pub fn on_respawn(&mut self, host: &mut dyn ServerHost, uuid: u128) {
        self.ensure_loaded(host);
        self.night_vision.remove(&uuid);
        if !self.options.lobby_mode {
            return;
        }
        if self.game.status() != GameStatus::Playing || self.rules.keep_inventory || self.teams.team_of(uuid).is_none() {
            return;
        }
        let Some(player) = host.players().into_iter().find(|p| p.uuid == uuid) else { return };
        for command in self.rules.kit.give_commands(&player.name) {
            host.command(&command);
        }
    }
}

/// Sends a player who is not in one of the game's worlds (they are in the lobby) to the new world's spawn.
fn leave_lobby(host: &mut dyn ServerHost, uuid: u128) {
    if let Some(port) = host.world_port() {
        if !port.vanilla_players().contains(&uuid) {
            port.teleport_to_overworld_spawn(uuid);
        }
    }
}

/// Makes the place a player stands at their respawn point, so a death brings them back there and not to the world's
/// spawn (`SpawnService.teleportPlayer`'s forced spawn point).
pub(super) fn set_spawn_here(host: &mut dyn ServerHost, name: &str) {
    host.command(&format!("execute at {name} run spawnpoint {name} ~ ~ ~"));
}

/// The offset of one team player inside the team's block, in `[0, 1)` on x and z (`BingoTeam.Player.randomOffset`). It
/// is drawn from the world's seed and the player, so it is the same each time they are placed.
fn spawn_offset(seed: u64, uuid: u128) -> (f64, f64) {
    let mut rng = Rng::new(seed ^ (uuid as u64) ^ ((uuid >> 64) as u64));
    (rng.next_f64(), rng.next_f64())
}

/// Teleports a team player to the team's block (where `first` stands, `spreadplayers` centres it on the block) plus their
/// offset, then makes that block their spawn point (`SpawnService.teleportPlayer`). `execute at` takes the block's
/// centre, so the offset is taken from the centre: the player lands at the block's corner plus the offset.
fn spawn_at_team_block(host: &mut dyn ServerHost, first: &str, name: &str, offset_x: f64, offset_z: f64) {
    host.command(&format!(
        "execute at {first} run tp {name} ~{:.6} ~ ~{:.6}",
        offset_x - 0.5,
        offset_z - 0.5
    ));
    set_spawn_here(host, name);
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
