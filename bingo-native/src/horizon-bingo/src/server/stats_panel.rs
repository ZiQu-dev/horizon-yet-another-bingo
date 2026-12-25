//! The lobby's stats panel (`StatsLobbyController` of the original): a player standing on a heavy weighted pressure plate in
//! the lobby, during the pregame, has their statistics shown above the lobby's armour stand. The head of the stand is the
//! player's skull, the name hangs above it, and two columns of text stand beside it (all time on the left, this month on
//! the right). The adapter (`bingo-native/src/lobby_scene.rs`) finds the plate, the stand and the player and runs the
//! command lines made here; this module decides who is shown and what the panel says.
use super::lobby_scene::{component, literal, object, quoted, translated, LOBBY_LEVEL};
use super::stats::{self, Totals};
use super::store::HistoryEntry;
use super::teams;
use super::texts::Line;

/// The tag of every display of the stats panel, so it is removed by tag and never doubles.
pub const TAG: &str = "bingo_lobby_stats";
/// The block a player must stand on for the panel: a heavy weighted pressure plate.
pub const PLATE: &str = "minecraft:heavy_weighted_pressure_plate";
/// The armour stand's item slot that holds the skull.
const HEAD_SLOT: &str = "armor.head";
/// The original's `DURATION_DELAY` and `DURATION_RESET`, in milliseconds.
pub const DELAY_MS: i64 = 5_000;
pub const RESET_MS: i64 = 10_000;

/// The numbers of one player the panel shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub all: Totals,
    pub monthly: Totals,
    /// The favourite team's key and its share of the player's rounds (`None` with no round).
    pub favorite: Option<(String, f32)>,
    /// The current win streak.
    pub win_streak: i64,
    /// The best win streak, `None` when it was never above 0 (the original keeps no row for it).
    pub best_streak: Option<i64>,
}

/// The panel's numbers of `uuid` over `history`, with the monthly column counted in `month` (`stats::year_month` of now).
pub fn summary(history: &[HistoryEntry], uuid: u128, month: (i64, u32)) -> Summary {
    Summary {
        all: stats::totals(history, uuid, None),
        monthly: stats::totals(history, uuid, Some(month)),
        favorite: stats::favorite_team(history, uuid),
        win_streak: stats::current_streak(history, uuid),
        best_streak: stats::best_streak(history, uuid),
    }
}

/// The percentage the favourite team shows: the original's `(share * 100f).toInt()`, in single precision.
pub fn favorite_percent(share: f32) -> i32 {
    (share * 100f32) as i32
}

/// The streak as the panel writes it: `N of M` (current of best) when a best exists, otherwise only `N`.
pub fn win_streak_text(summary: &Summary) -> String {
    match summary.best_streak {
        Some(best) => format!("{} of {best}", summary.win_streak),
        None => summary.win_streak.to_string(),
    }
}

/// Which player the panel shows, and when it last changed (the original's `showingPlayer` and `showingStartedAt`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Showing {
    player: Option<u128>,
    changed_at: Option<i64>,
}

/// What the panel does on this tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Keep,
    /// Shows this player's statistics.
    Show(u128),
    /// Takes the panel away: nobody has stood on the plate for `RESET_MS`.
    Clear,
}

impl Showing {
    pub const fn new() -> Self {
        Self { player: None, changed_at: None }
    }

    /// One tick at `now_ms`, with `standing` the player on the plate, if any. The shown player keeps the panel while standing
    /// on the plate; another player takes it only `DELAY_MS` after the last change; the panel clears `RESET_MS` after the
    /// last change, once nobody stands on the plate.
    pub fn step(&mut self, now_ms: i64, standing: Option<u128>) -> Step {
        match standing {
            Some(player) if self.player == Some(player) => {
                self.changed_at = Some(now_ms);
                Step::Keep
            }
            Some(player) => {
                if self.changed_at.is_some_and(|at| now_ms.saturating_sub(at) < DELAY_MS) {
                    return Step::Keep;
                }
                self.player = Some(player);
                self.changed_at = Some(now_ms);
                Step::Show(player)
            }
            None => {
                let stale = self.changed_at.is_some_and(|at| now_ms.saturating_sub(at) > RESET_MS);
                if self.player.is_some() && stale {
                    self.player = None;
                    Step::Clear
                } else {
                    Step::Keep
                }
            }
        }
    }
}

/// The point of the armour stand's local frame `local` in the world: the original's `transformPos`, the stand's position
/// with a turn about Y by minus its yaw (degrees).
pub fn stand_point(stand: [f64; 3], stand_yaw: f32, local: [f64; 3]) -> [f64; 3] {
    let (sin, cos) = (-f64::from(stand_yaw)).to_radians().sin_cos();
    [stand[0] + local[0] * cos + local[2] * sin, stand[1] + local[1], stand[2] - local[0] * sin + local[2] * cos]
}

/// The yaw (degrees) the panel's texts take: the original copies the Y angle of the stand's matrix as Euler angles (XYZ),
/// which is `asin(sin a)` for a turn `a` about Y. Within a quarter turn that is the stand's own yaw.
pub fn display_yaw(stand_yaw: f32) -> f32 {
    let turn = (-f64::from(stand_yaw)).to_radians();
    (-turn.sin().asin()).to_degrees() as f32
}

const DIVIDER: &str = "\u{1F32D}";
const MARGIN: &str = "    ";

fn plain(text: &str) -> String {
    literal(text, None, false, true)
}

/// A label of a row: the translated word, bold and gray.
fn label(key: &'static str, template: &'static str) -> String {
    component(&Line::new(key, template, &[]), Some("gray"), true, true)
}

/// A row of a column: the bold label, then the value's parts (a component each).
fn row(key: &'static str, template: &'static str, value: &[String]) -> String {
    let mut extra = vec![label(key, template)];
    extra.extend(value.iter().cloned());
    object(true, &[("text", quoted("", true)), ("extra", format!("[{}]", extra.join(",")))])
}

/// A row whose value is plain text: `: value`.
fn plain_row(key: &'static str, template: &'static str, value: &str) -> String {
    row(key, template, &[plain(&format!(": {value}"))])
}

/// The team's label as the favourite-team row shows it: the symbol and the team's name in its colour.
fn team_label(key: &str) -> Option<String> {
    let preset = teams::preset(key)?;
    let color = preset.color.to_ascii_lowercase();
    let bare = key.strip_prefix("bingo_").unwrap_or(key);
    let team_name = translated(&format!("bingo.team.{bare}"), preset.name, &[], None);
    let full_name = translated("bingo.team.name", "%s Team", &[team_name], None);
    let symbol = plain(&format!("{} ", preset.symbol));
    Some(object(
        true,
        &[("color", quoted(&color, true)), ("extra", format!("[{symbol},{full_name}]")), ("text", quoted("", true))],
    ))
}

/// The title of a column: `All Time` in bold yellow with a star after it, or the calendar and `Monthly` in bold aqua.
fn title(color: &str, prefix: &str, key: &'static str, template: &'static str, suffix: &str) -> String {
    let mut extra = Vec::new();
    if !prefix.is_empty() {
        extra.push(plain(prefix));
    }
    extra.push(component(&Line::new(key, template, &[]), None, false, true));
    if !suffix.is_empty() {
        extra.push(plain(suffix));
    }
    object(
        true,
        &[
            ("text", quoted("", true)),
            ("color", quoted(color, true)),
            ("bold", "true".to_owned()),
            ("extra", format!("[{}]", extra.join(","))),
        ],
    )
}

/// The all-time column, ten lines high.
fn all_time_lines(summary: &Summary) -> Vec<String> {
    let all = &summary.all;
    let favorite = match summary.favorite.as_ref().and_then(|(key, share)| team_label(key).map(|team| (team, *share))) {
        Some((team, share)) => object(
            true,
            &[("text", quoted("", true)), ("extra", format!("[{team},{}]", plain(&format!(" ({}%)", favorite_percent(share)))))],
        ),
        None => plain("-"),
    };
    vec![
        title("yellow", "", "bingo.stats.all_time", "All Time", " \u{2605}"),
        plain(&DIVIDER.repeat(28)),
        plain(""),
        plain_row("bingo.stats.games", "Games", &stats::grouped(i64::from(all.games))),
        plain_row("bingo.stats.win_loss", "Win/Loss", &format!("{}/{}", stats::grouped(i64::from(all.wins)), stats::grouped(i64::from(all.losses)))),
        plain_row("bingo.stats.items", "Items", &stats::grouped(all.items)),
        plain_row("bingo.stats.playtime", "Playtime", &stats::format_duration(all.playtime_ms)),
        plain(""),
        object(true, &[("text", quoted("", true)), ("extra", format!("[{},{}]", label("bingo.stats.favorite_team", "Favorite Team"), plain(":")))]),
        favorite,
    ]
}

/// The monthly column, nine lines high and padded to the all-time column's height by the caller.
fn monthly_lines(summary: &Summary) -> Vec<String> {
    let month = &summary.monthly;
    let streak = match summary.best_streak {
        Some(best) => {
            let (current, best) = (summary.win_streak.to_string(), best.to_string());
            component(&Line::new("bingo.stats.win_streak_value", "%s of %s", &[current.as_str(), best.as_str()]), None, false, true)
        }
        None => plain(&summary.win_streak.to_string()),
    };
    vec![
        title("aqua", "\u{1F4C6} ", "bingo.stats.monthly", "Monthly", ""),
        plain(&DIVIDER.repeat(28)),
        plain(""),
        plain_row("bingo.stats.games", "Games", &stats::grouped(i64::from(month.games))),
        plain_row("bingo.stats.win_loss", "Win/Loss", &format!("{}/{}", stats::grouped(i64::from(month.wins)), stats::grouped(i64::from(month.losses)))),
        plain_row("bingo.stats.items", "Items", &stats::grouped(month.items)),
        plain_row("bingo.stats.playtime", "Playtime", &stats::format_duration(month.playtime_ms)),
        plain(""),
        row("bingo.stats.win_streak", "Win Streak", &[plain(": "), streak]),
    ]
}

/// A column as one text: a newline, then each line between two margins, each on its own row. Both columns are padded to the
/// same height first.
fn column_text(lines: &[String], height: usize) -> String {
    let mut padded = lines.to_vec();
    while padded.len() < height {
        padded.push(plain(""));
    }
    let mut extra = Vec::new();
    for line in padded {
        extra.push(plain(MARGIN));
        extra.push(line);
        extra.push(plain(&format!("{MARGIN}\n")));
    }
    object(true, &[("text", quoted("\n", true)), ("extra", format!("[{}]", extra.join(",")))])
}

/// One text display of the panel: where, which way it faces, how it aligns, its background and what it shows.
fn summon(pos: [f64; 3], yaw: f32, alignment: &str, background: i32, scale: Option<f64>, text: &str) -> String {
    let transformation = match scale {
        Some(scale) => format!(
            ",transformation:{{left_rotation:[0f,0f,0f,1f],right_rotation:[0f,0f,0f,1f],translation:[0f,0f,0f],scale:[{scale}f,{scale}f,{scale}f]}}"
        ),
        None => String::new(),
    };
    format!(
        "execute in {LOBBY_LEVEL} run summon minecraft:text_display {:.3} {:.3} {:.3} {{Tags:[\"{TAG}\"],Rotation:[{yaw}f,0f],\
         billboard:\"fixed\",alignment:\"{alignment}\",background:{background},default_background:0b,shadow:false,\
         see_through:false,line_width:200,view_range:1f{transformation},text:{text}}}",
        pos[0],
        pos[1],
        pos[2],
    )
}

/// The command lines that show `name`'s statistics above the armour stand at `stand` (its position and yaw): the old panel is
/// removed, the skull is put on the stand, and the name and the two columns are summoned.
pub fn show_commands(stand: [f64; 3], stand_yaw: f32, name: &str, summary: &Summary) -> Vec<String> {
    let yaw = display_yaw(stand_yaw);
    // The original's backgrounds: 0x80000000 for the name, 0xB0000000 for the columns, as signed ints.
    let name_background = 0x8000_0000_u32 as i32;
    let column_background = 0xB000_0000_u32 as i32;
    let at = |local: [f64; 3]| stand_point(stand, stand_yaw, local);
    let height = all_time_lines(summary).len().max(monthly_lines(summary).len());
    vec![
        hide_text_command(),
        head_command(name),
        summon(at([0.0, 2.2, 0.0]), yaw, "right", name_background, None, &plain(name)),
        summon(at([-1.8, 0.5, 0.0]), yaw, "right", column_background, Some(0.5), &column_text(&all_time_lines(summary), height)),
        summon(at([1.8, 0.5, 0.0]), yaw, "left", column_background, Some(0.5), &column_text(&monthly_lines(summary), height)),
    ]
}

/// The command lines that take the panel away: its texts, and the skull off the stand.
pub fn hide_commands() -> Vec<String> {
    vec![hide_text_command(), remove_head_command()]
}

fn hide_text_command() -> String {
    format!("execute in {LOBBY_LEVEL} run kill @e[type=!minecraft:player,tag={TAG}]")
}

/// The skull of `name` on the lobby's armour stand (the only one the lobby has, as the original's `getArmorStand`).
fn head_command(name: &str) -> String {
    format!(
        "execute in {LOBBY_LEVEL} run item replace entity @e[type=minecraft:armor_stand,limit=1] {HEAD_SLOT} with minecraft:player_head[profile={{name:{}}}]",
        quoted(name, true)
    )
}

fn remove_head_command() -> String {
    format!("execute in {LOBBY_LEVEL} run item replace entity @e[type=minecraft:armor_stand,limit=1] {HEAD_SLOT} with minecraft:air")
}
