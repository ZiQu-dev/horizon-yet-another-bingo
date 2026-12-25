//! The lobby's in-world parts on a running server: the button panel's text displays and the team pads, and the right
//! clicks on them. What a click means and the command lines are `horizon-bingo`'s `server::lobby_scene`; this file runs them
//! against the mod API. The click hook only queues the click, and the next server tick runs it, so the menu and the team
//! change never start inside the game's own click handling.
use super::guarded;
use super::server;
use horizon_bingo::server::lobby_scene::{self, Click, PanelState, LOBBY_LEVEL};
use horizon_bingo::server::panel_clicks;
use horizon_bingo::server::stats_panel::{self, Showing, Step};
use mod_api::{
    BlockClick, EntityInteractEvent, Flow, Hand, Host, HostSide, InteractionResult, LevelDimension, LogicalSide, ServerHost,
};
use std::collections::BTreeSet;
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Mutex, PoisonError,
};
use std::time::{SystemTime, UNIX_EPOCH};

/// Clicks heard since the last tick: the player and what the block they clicked means.
static CLICKS: Mutex<Vec<(u128, Click)>> = Mutex::new(Vec::new());
/// The most clicks kept for one tick; more are dropped.
const CLICKS_MAX: usize = 64;
/// Whether the displays were made for this server run.
static SCENE_BUILT: AtomicBool = AtomicBool::new(false);
/// The players sent the tooltips of the panel's tiles since the scene was made (they are sent again on the next join).
static TOOLTIPS_SENT: Mutex<BTreeSet<u128>> = Mutex::new(BTreeSet::new());
/// What the live tiles show now (`None` until the scene is built).
static SHOWN: Mutex<Option<PanelState>> = Mutex::new(None);
/// Ticks since the scene was last tried, and how many tries have failed.
static TICKS: AtomicU32 = AtomicU32::new(0);
static FAILED_TRIES: AtomicU32 = AtomicU32::new(0);
/// Ticks between two tries (a try needs the lobby's chunks around the displays loaded).
const TRY_EVERY: u32 = 40;
/// Tries before the scene is given up for this run (logged once).
const MAX_TRIES: u32 = 8;
/// Which player the stats panel shows, and when it last changed (`StatsLobbyController`'s timing).
static STATS_PANEL: Mutex<Showing> = Mutex::new(Showing::new());

/// A new server: the displays of the last one are not this one's, and no click is left.
pub fn server_about_to_start() {
    CLICKS.lock().unwrap_or_else(PoisonError::into_inner).clear();
    *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) = None;
    SCENE_BUILT.store(false, Ordering::Relaxed);
    TOOLTIPS_SENT.lock().unwrap_or_else(PoisonError::into_inner).clear();
    TICKS.store(0, Ordering::Relaxed);
    FAILED_TRIES.store(0, Ordering::Relaxed);
    *STATS_PANEL.lock().unwrap_or_else(PoisonError::into_inner) = Showing::new();
}

/// The `entity_interact` hook: a main hand click on one of the panel's interaction entities (the tiles' fixed UUIDs) is
/// taken on both sides, so the held tutorial book is not used on it. The server queues what the click on the tile's block
/// would be, for the player who clicked. Other entities and other hands are left alone.
pub fn entity_interact(host: HostSide<'_>, event: &mut EntityInteractEvent<'_>) -> Option<InteractionResult> {
    if !matches!(event.hand, Hand::Main) || event.dimension != LOBBY_LEVEL {
        return None;
    }
    match host {
        HostSide::Server(host) => {
            let action = lobby_scene::click_for_uuid(interaction_uuid(&*host, event.entity)?)?;
            let player = host.acting_player()?.uuid();
            let mut clicks = CLICKS.lock().unwrap_or_else(PoisonError::into_inner);
            if clicks.len() < CLICKS_MAX {
                clicks.push((player, action));
            }
            Some(InteractionResult::SuccessServer)
        }
        HostSide::Client(host) => {
            lobby_scene::click_for_uuid(interaction_uuid(&*host, event.entity)?)?;
            Some(InteractionResult::Success)
        }
    }
}

/// The UUID of the entity with this id, as the game knows it (a player's profile, or the one the server gave it).
fn interaction_uuid(host: &dyn Host, id: i32) -> Option<u128> {
    let entity = host.entity(u32::try_from(id).ok()?)?;
    entity.known_uuid(host)
}

/// The `right_click_block` hook, server side: a click of the main hand on the menu's signs or a team pad in the lobby is
/// taken (queued, and cancelled so the block does nothing else). The off hand's call of the same click is left alone.
pub fn right_click_block(click: &BlockClick<'_>, result: &mut InteractionResult) -> Flow {
    if !matches!(click.hand, Hand::Main) {
        return Flow::Continue;
    }
    if !matches!(&click.dimension, LevelDimension::Custom(key) if key.to_string() == LOBBY_LEVEL) {
        return Flow::Continue;
    }
    let Some(action) = lobby_scene::click_at(click.pos, click.hit.point) else {
        return Flow::Continue;
    };
    // The window's own call only cancels, so the held item (the tutorial book) is not used on the click as well; the
    // server's call takes the action.
    if matches!(click.side, LogicalSide::Server) {
        let mut clicks = CLICKS.lock().unwrap_or_else(PoisonError::into_inner);
        if clicks.len() < CLICKS_MAX {
            clicks.push((click.player, action));
        }
    }
    *result = InteractionResult::Success;
    Flow::Cancel
}

/// One server tick: runs the queued clicks, and makes the displays once a player is in the lobby.
pub fn tick(host: &mut dyn ServerHost) {
    // The panel and its displays are the lobby's: nothing is summoned or clicked in any other world.
    if !server::lobby_mode() {
        return;
    }
    let clicks = std::mem::take(&mut *CLICKS.lock().unwrap_or_else(PoisonError::into_inner));
    for (player, action) in clicks {
        let state = panel_state(host);
        let sound = panel_clicks::click_sound(&action, &state);
        match action {
            Click::Open(page) => server::open_panel_page(host, player, page, sound),
            Click::Panel(rule) => {
                // The line comes from the rules as they are now; a click that changes nothing (a goal at its end) does nothing.
                if let Some(line) = lobby_scene::panel_command(rule, &state) {
                    server::panel_command(host, player, line, sound);
                }
            }
            Click::Join(team) => {
                let _ = server::perform_command(host, player, &format!("join {team}"));
            }
            slot_click => {
                if let Some(slot) = lobby_scene::root_slot(slot_click) {
                    let sneaking = matches!(slot_click, Click::Start) && sneaking(&*host, player);
                    server::panel_slot(host, player, slot, sound, sneaking);
                }
            }
        }
    }
    guarded("bingo lobby scene", || build_scene(host));
    guarded("bingo lobby tiles", || refresh_tiles(host));
    guarded("bingo lobby stats", || stats_tick(host));
    guarded("bingo lobby tooltips", || send_tooltips(host));
}

/// The stats panel: a player standing on the heavy weighted pressure plate of the lobby is shown above the armour stand, in
/// the pregame. What is shown and when is `Showing`'s; this makes the panel's displays and skull.
fn stats_tick(host: &mut dyn ServerHost) {
    if !server::is_pregame() {
        return;
    }
    let now = now_ms();
    let standing = standing_player(&*host);
    let step = STATS_PANEL.lock().unwrap_or_else(PoisonError::into_inner).step(now, standing);
    match step {
        Step::Keep => {}
        Step::Clear => run_lines(host, &stats_panel::hide_commands()),
        Step::Show(uuid) => show_stats(host, uuid, now),
    }
}

/// The first player in the lobby standing on the plate, if any.
fn standing_player(host: &dyn ServerHost) -> Option<u128> {
    let level = host.level(LOBBY_LEVEL)?;
    host.players()
        .server_players()
        .into_iter()
        .find(|player| {
            player.dimension(host).is_some_and(|dimension| dimension.to_string() == LOBBY_LEVEL)
                && player
                    .entity()
                    .block_position(host)
                    .and_then(|pos| level.block(host, pos))
                    .is_some_and(|block| block.id(host) == stats_panel::PLATE)
        })
        .map(|player| player.uuid())
}

/// Shows `uuid`'s statistics: the armour stand's skull and the panel's texts. Without the stand the panel is not shown.
fn show_stats(host: &mut dyn ServerHost, uuid: u128, now: i64) {
    let commands = {
        let view: &dyn ServerHost = &*host;
        let Some(name) = view.player(uuid).and_then(|player| player.name(view)) else { return };
        let Some((stand, yaw)) = armour_stand(view) else {
            super::log("bingo: the lobby's stats panel could not be shown; no armor stand found");
            return;
        };
        stats_panel::show_commands(stand, yaw, &name, &server::lobby_stats(uuid, now))
    };
    run_lines(host, &commands);
}

/// The lobby's armour stand: its position and yaw (the map's only one, as the original's `getArmorStand`).
fn armour_stand(host: &dyn ServerHost) -> Option<([f64; 3], f32)> {
    let level = host.level(LOBBY_LEVEL)?;
    let stand = level.all_entities(host)?.into_iter().find(|entity| {
        entity.kind(host).is_some_and(|kind| kind.id(host) == "minecraft:armor_stand")
    })?;
    Some((stand.position(host)?, stand.rotation(host)?[0]))
}

/// Runs console command lines in order.
fn run_lines(host: &mut dyn ServerHost, lines: &[String]) {
    for line in lines {
        let _ = host.commands().run_command(line);
    }
}

/// The wall clock in milliseconds, for the panel's timing.
fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// The tooltips of the panel's tiles to each player in the lobby while the round is in its pregame, once per join and per
/// scene (`TooltipController`). A player who leaves the server is forgotten, so the next join gets them again.
fn send_tooltips(host: &mut dyn ServerHost) {
    if !server::is_pregame() {
        return;
    }
    let (online, in_lobby) = {
        let view: &dyn ServerHost = &*host;
        let players = view.players().server_players();
        let online: Vec<u128> = players.iter().map(|player| player.uuid()).collect();
        let in_lobby: Vec<u128> = players
            .iter()
            .filter(|player| player.dimension(view).is_some_and(|dimension| dimension.to_string() == LOBBY_LEVEL))
            .map(|player| player.uuid())
            .collect();
        (online, in_lobby)
    };
    let mut sent = TOOLTIPS_SENT.lock().unwrap_or_else(PoisonError::into_inner);
    sent.retain(|player| online.contains(player));
    let fresh: Vec<u128> = in_lobby.into_iter().filter(|player| sent.insert(*player)).collect();
    drop(sent);
    if fresh.is_empty() {
        return;
    }
    let payloads = lobby_scene::tooltip_payloads();
    for player in fresh {
        for (_, payload) in &payloads {
            server::send_tooltip(host, player, payload.clone());
        }
    }
}

/// Whether the player uses blocks as with sneak held.
fn sneaking(host: &dyn ServerHost, player: u128) -> bool {
    host.player(player).and_then(|player| player.is_secondary_use_active(host)).unwrap_or(false)
}

/// Makes the displays: the old ones (by tag) are removed first, so nothing doubles. Tried every `TRY_EVERY` ticks while a
/// player is in the lobby, until every display was summoned (a summon in an unloaded chunk fails).
fn build_scene(host: &mut dyn ServerHost) {
    if SCENE_BUILT.load(Ordering::Relaxed) || FAILED_TRIES.load(Ordering::Relaxed) >= MAX_TRIES {
        return;
    }
    if TICKS.fetch_add(1, Ordering::Relaxed) % TRY_EVERY != 0 || !host.runtime_levels().is_open(LOBBY_LEVEL) {
        return;
    }
    let someone_in_lobby = {
        let view: &dyn ServerHost = &*host;
        view.players()
            .server_players()
            .into_iter()
            .any(|player| player.dimension(view).is_some_and(|dimension| dimension.to_string() == LOBBY_LEVEL))
    };
    if !someone_in_lobby {
        return;
    }
    // Nothing to remove the first time: the kill fails then, which is fine.
    let _ = host.commands().run_command(&lobby_scene::clear_command());
    // The map's signs stand in front of the tiles: the original takes them away when it draws its menu.
    for line in lobby_scene::sign_removal_commands() {
        let _ = host.commands().run_command(&line);
    }
    let state = panel_state(host);
    let all_made = lobby_scene::summon_commands(&state)
        .iter()
        .chain(lobby_scene::interaction_commands().iter())
        .fold(true, |made, line| host.commands().run_command(line) && made);
    if all_made {
        SCENE_BUILT.store(true, Ordering::Relaxed);
        TOOLTIPS_SENT.lock().unwrap_or_else(PoisonError::into_inner).clear();
        *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) = Some(state);
        super::log("bingo: the lobby's displays were made");
    } else if FAILED_TRIES.fetch_add(1, Ordering::Relaxed) + 1 >= MAX_TRIES {
        super::log("bingo: the lobby's displays could not be made; giving up for this server run");
    }
}

/// The panel's live state: the rules, and the players online out of the server's most (eight when the host does not say).
fn panel_state(host: &dyn ServerHost) -> PanelState {
    let players = host.players().server_players().len();
    server::panel_state(players, host.server_max_players().unwrap_or(8))
}

/// Makes the live tiles again when what they show changed (a panel click, the chest menu, a command, a player joining or
/// leaving), so the numbers are current. Only the tiles whose look differs from what is shown are replaced.
fn refresh_tiles(host: &mut dyn ServerHost) {
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(old) = *shown else { return };
    let state = panel_state(&*host);
    if state == old {
        return;
    }
    let all_made = lobby_scene::refresh_commands(&old, &state)
        .iter()
        .fold(true, |made, line| host.commands().run_command(line) && made);
    if all_made {
        *shown = Some(state);
    }
}
