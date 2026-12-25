//! `/coords` of the original (`CoordsCommand.kt`): a team's shared list of coordinates. Pure: the caller gives the
//! position, the dimension and the time, and does the sending. A saved entry is kept per team for the round and cleared
//! with the round's reset (`BingoTeam.chatCoordinates`).

use super::texts::Line;
use crate::game_status::JavaDuration;
use crate::screen_main::format_duration_small;

/// One saved entry (`CoordinatesEntry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub player: String,
    pub pos: [i32; 3],
    /// The dimension as [`dimension_name`] gives it.
    pub dimension: String,
    /// The text after `coords`, when there was one.
    pub message: Option<String>,
    /// Wall-clock milliseconds when it was saved.
    pub created_ms: i64,
}

/// The dimension as the original shows it: the identifier without its namespace and without `the_`, so
/// `minecraft:the_nether` is `nether` and `minecraft:overworld` is `overworld`.
pub fn dimension_name(id: &str) -> String {
    let path = id.split_once(':').map_or(id, |(_, path)| path);
    path.strip_prefix("the_").unwrap_or(path).to_string()
}

/// The text of an entry, `[x, y, z] (dimension) message`. The dimension is left out for the overworld, and the text
/// keeps its trailing space when there is no message (`CoordinatesEntry.formatText`).
pub fn format_text(entry: &Entry) -> String {
    let [x, y, z] = entry.pos;
    let mut text = format!("[{x}, {y}, {z}] ");
    if entry.dimension != "overworld" {
        text.push_str(&format!("({}) ", entry.dimension));
    }
    text.push_str(entry.message.as_deref().unwrap_or(""));
    text
}

/// How long ago an entry was saved, as the original's `formatStringSmall` shows it: `2h`, `1m`, `3s`, `0.123s`.
pub fn ago(created_ms: i64, now_ms: i64) -> String {
    let elapsed = (now_ms - created_ms).max(0);
    format_duration_small(JavaDuration {
        seconds: elapsed / 1000,
        nanos: ((elapsed % 1000) * 1_000_000) as i32,
    })
}

/// The reply when the team has no entries yet.
pub fn none_saved() -> Line {
    Line::new("bingo.native.coords.none", "No coordinates have been saved yet.", &[])
}

/// The heading of the list.
pub fn title() -> Line {
    Line::new("bingo.native.coords.title", "Coordinates:", &[])
}

/// One line of the list: the player, how long ago, and the entry's text.
pub fn entry_line(player: &str, ago: &str, text: &str) -> Line {
    Line::new("bingo.native.coords.entry", "  \u{2022} %s (%s ago): %s", &[player, ago, text])
}

/// The reply to `coords` from the console or from a player who is not on a team during the game.
pub fn not_playing() -> Line {
    Line::new(
        "bingo.native.coords.not_playing",
        "Only a player on a team can share coordinates during a game.",
        &[],
    )
}

/// The reply to `coords` from the console.
pub fn only_player() -> Line {
    Line::new("bingo.native.coords.only_player", "Only a player can share coordinates.", &[])
}

/// The reply when the host cannot tell where the player is.
pub fn no_position() -> Line {
    Line::new("bingo.native.coords.no_position", "Your position is not known right now.", &[])
}
