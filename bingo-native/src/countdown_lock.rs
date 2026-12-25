//! The start countdown's lock on the players' actions (the original's `CountdownController.shouldPreventActions`): while the
//! lobby's start loads or the countdown runs, a right click on a block, an item or a mob does nothing, and so does an
//! attack. The server decides; the client also skips its own prediction of those clicks while the countdown runs.
use super::Mod;
use super::server;

/// Whether the players' actions are locked now: on this server's game, or by the countdown in the client's last ready packet.
pub fn locked(client: &Mod) -> bool {
    server::prevents_actions() || client.lock_client().countdown_running()
}
