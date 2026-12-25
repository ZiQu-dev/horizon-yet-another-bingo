//! The advanced objectives of the original (`card/objective/`): `one_of`, `all_of`, `inverse`, `stats` and `advancement`,
//! next to the plain item square that `scoring.rs` scores. A square is an [`Objective`] with its tier ([`Square`]); a
//! plain card converts with [`from_card`], so an all-item board scores exactly as `scoring.rs` does.
//!
//! Sources in orig/common/src/main/java/me/jfenn/bingo/common/card/:
//! - data defaults (data/ObjectiveData.kt): `OneOf` and `AllOf` are not permanent; `Inverse` is permanent; `Stats` is
//!   relative, with `min` 1 and `max` unlimited; `Advancement` is not permanent.
//! - one_of / all_of (objective/SomeOfObjectiveManager.kt, tick): every item of the list is a sub-objective. A player
//!   holds `one_of` with at least one of them (`valueMin` 1) and `all_of` with every one (`valueMin` = count). Tags are
//!   expanded to their items first, so `all_of` over a tag needs all of the tag's items. An empty list holds nothing.
//! - inverse (objective/InverseObjectiveManager.kt, tick): a team holds the tile while no member holds the referenced
//!   objective now, or (when permanent) has held it at any earlier point. Nothing is retained: the tile is lost again as
//!   soon as a member holds the referenced objective. With no players in the team it holds (the mod's `none` is true).
//! - stats (objective/StatsObjectiveManager.kt, tick): the counter minus the value when the player was first counted
//!   (`relative`), held when the result is within `min..=max`. Not retained: the tile is lost when the value leaves the
//!   range, unless permanent.
//! - advancement (objective/AdvancementObjectiveManager.kt, tick): a player holds it when the advancement is done.
//! - retention (objective/ObjectiveService.kt, `getPlayers`): captures are kept in standard mode and dropped in inventory
//!   mode, except for the kinds above that are not retained at all. Lockout is for the caller: the squares that
//!   [`update_team`] returns go through `scoring::claim_lockout`, as the item squares do.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

use serde_json::{json, Value};

use super::card_gen::{Pool, Rng};
use super::hidden_consume::TileView;
use super::host::ServerHost;
use super::pool;
use super::types::{Card, CARD_SQUARES, FREE_SPACE};
use crate::buf::Writer;
use crate::card_tile::{CardTile, TierLabel};
use crate::card_tile_action::CardTileAction;
use crate::card_tile_image::{CardTileImage, Decoration, ItemStyle};
use crate::item::ItemStack;
use crate::nbt::Nbt;
use crate::text::Text;
use crate::update_card_tiles::CardTilesPacket;
use super::objective_names::{contents_name, italic, stat_name as stat_name_text, translated};
use super::wire;

/// Item tags of the round: a tag key with its `#` (`#minecraft:banners`) to the item ids it holds. A tag missing here
/// has no items.
pub type Tags = HashMap<String, Vec<String>>;

/// One square's objective. Entries of `OneOf` and `AllOf` are item ids or `#tag` keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Objective {
    /// A plain item (the square `scoring.rs` scores).
    Item { item: String },
    /// A plain item held in `count` at once (`ItemObjectiveManager.kt`: the square is achieved with `count` of it).
    Count { item: String, count: u32 },
    /// Any one of the entries (`one_of`).
    OneOf { entries: Vec<String>, permanent: bool },
    /// Every entry (`all_of`).
    AllOf { entries: Vec<String>, permanent: bool },
    /// The team holds this square while no member holds `of` (`inverse`).
    Inverse { of: Box<Objective>, permanent: bool },
    /// The statistic `stat_type` (and `stat_name`, for example `minecraft:mined` and `minecraft:stone`), relative to its
    /// value when first counted if `relative`, within `min..=max` (`stats`).
    Stats {
        stat_type: String,
        stat_name: Option<String>,
        min: i64,
        max: i64,
        relative: bool,
        permanent: bool,
    },
    /// The advancement `id` is done (`advancement`), such as `minecraft:story/mine_stone`.
    Advancement { id: String, permanent: bool },
}

/// A square of the board: its objective and its tier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Square {
    pub objective: Objective,
    pub tier: TierLabel,
}

/// The squares of a plain card, as item objectives.
pub fn from_card(card: &Card) -> Vec<Square> {
    card.squares
        .iter()
        .map(|square| Square { objective: Objective::Item { item: square.item.clone() }, tier: square.tier })
        .collect()
}

/// What the rules read about a player: what the player holds, their statistics and advancements. Players are the
/// Minecraft UUIDs as `u128`.
pub trait Facts {
    /// How many of `item` the player holds.
    fn held(&self, uuid: u128, item: &str) -> u32;
    /// The statistic's counter, or `None` when the host cannot read it.
    fn stat(&self, uuid: u128, stat_type: &str, stat_name: Option<&str>) -> Option<i64>;
    /// Whether the player has the advancement done.
    fn advancement_done(&self, uuid: u128, id: &str) -> bool;
}

/// [`Facts`] over a server host: the inventories the session has seen (from `on_inventory`) and the host's statistics
/// and advancements.
pub struct HostFacts<'a> {
    pub held: &'a HashMap<u128, HashMap<String, u32>>,
    pub host: &'a dyn ServerHost,
}

impl Facts for HostFacts<'_> {
    fn held(&self, uuid: u128, item: &str) -> u32 {
        self.held.get(&uuid).and_then(|items| items.get(item)).copied().unwrap_or(0)
    }

    fn stat(&self, uuid: u128, stat_type: &str, stat_name: Option<&str>) -> Option<i64> {
        self.host.stat_value(uuid, stat_type, stat_name)
    }

    fn advancement_done(&self, uuid: u128, id: &str) -> bool {
        self.host.has_advancement(uuid, id)
    }
}

/// Reads an advancement's done flag from vanilla's progress JSON (`players/advancements/<uuid>.json`, as Horizon's
/// `player_advancements` gives it): `{"minecraft:story/root": {"criteria": {..}, "done": true}, ..}`. False when the
/// advancement is absent or not done.
pub fn advancement_done_json(progress: &serde_json::Value, id: &str) -> bool {
    progress.get(id).and_then(|advancement| advancement.get("done")).and_then(|done| done.as_bool()).unwrap_or(false)
}

/// What the rules are evaluated with: the facts and the round's tags.
pub struct Ctx<'a> {
    pub facts: &'a dyn Facts,
    pub tags: &'a Tags,
}

/// State the rules keep between evaluations: the players a `permanent` square has been held by, and the statistic each
/// player had when first counted (for `relative` stats). One per board, kept for the round.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Runtime {
    once: HashMap<usize, HashSet<u128>>,
    baseline: HashMap<(usize, u128), i64>,
    /// The statistic last read for a player, used while the host cannot read it (the player is offline; the original
    /// reads an offline player's statistics).
    last: HashMap<(usize, u128), i64>,
}

/// The entries of a `one_of` or `all_of`, with tags replaced by their items. Duplicates count once, in list order. A
/// tag missing from `tags` contributes nothing.
pub fn expand(entries: &[String], tags: &Tags) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    for entry in entries {
        let held: Vec<String> = if entry.starts_with('#') {
            tags.get(entry).cloned().unwrap_or_default()
        } else {
            vec![entry.clone()]
        };
        for item in held {
            if !items.contains(&item) {
                items.push(item);
            }
        }
    }
    items
}

/// Whether the objective is permanent: once a player holds it, the player keeps it.
fn is_permanent(objective: &Objective) -> bool {
    match objective {
        Objective::Item { .. } | Objective::Count { .. } => false,
        Objective::OneOf { permanent, .. }
        | Objective::AllOf { permanent, .. }
        | Objective::Inverse { permanent, .. }
        | Objective::Stats { permanent, .. }
        | Objective::Advancement { permanent, .. } => *permanent,
    }
}

/// Whether a team keeps the square once found, when the rules say it is not holding it now. Stats and inverse squares
/// are not retained; in inventory mode nothing is retained.
fn is_retained(objective: &Objective, inventory_mode: bool) -> bool {
    !inventory_mode && !matches!(objective, Objective::Inverse { .. } | Objective::Stats { .. })
}

/// Whether `uuid` holds `objective` now (a player's own state; inverse is not a player's, see [`team_achieves`]).
fn holds_now(objective: &Objective, index: usize, uuid: u128, ctx: &Ctx, runtime: &mut Runtime) -> bool {
    match objective {
        Objective::Item { item } => item == FREE_SPACE || ctx.facts.held(uuid, item) >= 1,
        Objective::Count { item, count } => ctx.facts.held(uuid, item) >= *count,
        Objective::OneOf { entries, .. } => {
            expand(entries, ctx.tags).iter().any(|item| ctx.facts.held(uuid, item) >= 1)
        }
        Objective::AllOf { entries, .. } => {
            let items = expand(entries, ctx.tags);
            !items.is_empty() && items.iter().all(|item| ctx.facts.held(uuid, item) >= 1)
        }
        Objective::Stats { stat_type, stat_name, min, max, relative, .. } => {
            let value = match ctx.facts.stat(uuid, stat_type, stat_name.as_deref()) {
                Some(value) => {
                    runtime.last.insert((index, uuid), value);
                    value
                }
                None => match runtime.last.get(&(index, uuid)) {
                    Some(&value) => value,
                    None => return false,
                },
            };
            let base = if *relative { *runtime.baseline.entry((index, uuid)).or_insert(value) } else { 0 };
            (*min..=*max).contains(&(value - base))
        }
        Objective::Advancement { id, .. } => ctx.facts.advancement_done(uuid, id),
        Objective::Inverse { .. } => false,
    }
}

/// Whether the team of `members` holds square `index` now. Updates the permanent players in `runtime`.
pub fn team_achieves(index: usize, objective: &Objective, members: &[u128], ctx: &Ctx, runtime: &mut Runtime) -> bool {
    match objective {
        Objective::Inverse { of, permanent } => {
            let holding: Vec<(u128, bool)> =
                members.iter().map(|&uuid| (uuid, holds_now(of, index, uuid, ctx, runtime))).collect();
            if *permanent {
                for (uuid, now) in &holding {
                    if *now {
                        runtime.once.entry(index).or_default().insert(*uuid);
                    }
                }
            }
            let once = runtime.once.get(&index);
            holding.iter().all(|(uuid, now)| !(*now || once.is_some_and(|set| set.contains(uuid))))
        }
        _ => {
            let permanent = is_permanent(objective);
            let mut achieved = false;
            for &uuid in members {
                let now = holds_now(objective, index, uuid, ctx, runtime);
                if now && permanent {
                    runtime.once.entry(index).or_default().insert(uuid);
                }
                let kept = permanent && runtime.once.get(&index).is_some_and(|set| set.contains(&uuid));
                achieved |= now || kept;
            }
            achieved
        }
    }
}

/// Updates one team's found squares for the whole board, in square order. A square becomes found when the team holds it.
/// A found square stays found while it is retained (see the module note); otherwise it is removed again when the team
/// no longer holds it. Returns the squares newly found, in square order, for the announcements and for lockout.
pub fn update_team(
    squares: &[Square],
    found: &mut Vec<usize>,
    members: &[u128],
    ctx: &Ctx,
    runtime: &mut Runtime,
    inventory_mode: bool,
) -> Vec<usize> {
    let mut newly = Vec::new();
    for (index, square) in squares.iter().enumerate() {
        let achieved = team_achieves(index, &square.objective, members, ctx, runtime);
        let was_found = found.contains(&index);
        if achieved && !was_found {
            found.push(index);
            newly.push(index);
        } else if !achieved && was_found && !is_retained(&square.objective, inventory_mode) {
            found.retain(|&found_index| found_index != index);
        }
    }
    newly
}

/// The items a player needs to hold for the square to count as seen by their team (`teamsSeen`): the item of an item
/// square, any entry of a list square, and what an inverse square forbids. A statistic or an advancement is seen only
/// once it is achieved (`ItemObjectiveManager`, `SomeOfObjectiveManager`, `InverseObjectiveManager`).
pub fn seen_items(objective: &Objective, tags: &Tags) -> Vec<String> {
    match objective {
        Objective::Item { item } | Objective::Count { item, .. } => vec![item.clone()],
        Objective::OneOf { entries, .. } | Objective::AllOf { entries, .. } => expand(entries, tags),
        Objective::Inverse { of, .. } => seen_items(of, tags),
        Objective::Stats { .. } | Objective::Advancement { .. } => Vec::new(),
    }
}

/// The items consume items takes, one each (a counted item takes its whole count), from a player holding `held` who captured the square: the item, the first
/// held entry of a one-of, every entry of an all-of; nothing for the other kinds (`getInnerCapturedObjectives`).
pub fn consumed_items(objective: &Objective, held: &HashMap<String, u32>, tags: &Tags) -> Vec<String> {
    let holds = |item: &String| held.get(item).is_some_and(|&count| count >= 1);
    match objective {
        Objective::Item { item } => Some(item.clone()).filter(holds).into_iter().collect(),
        // Every one of the `count` items is taken (`confiscateScoredItem`), when the player holds that many.
        Objective::Count { item, count } => {
            let enough = held.get(item).is_some_and(|&have| have >= *count);
            if enough { vec![item.clone(); *count as usize] } else { Vec::new() }
        }
        Objective::OneOf { entries, .. } => expand(entries, tags).into_iter().find(holds).into_iter().collect(),
        Objective::AllOf { entries, .. } => expand(entries, tags).into_iter().filter(holds).collect(),
        Objective::Inverse { .. } | Objective::Stats { .. } | Objective::Advancement { .. } => Vec::new(),
    }
}

/// The name of an objective for a tile's id and a `not` tile's text.
pub fn describe(objective: &Objective) -> String {
    match objective {
        Objective::Item { item } | Objective::Count { item, .. } => item.clone(),
        Objective::OneOf { entries, .. } | Objective::AllOf { entries, .. } => entries.join(", "),
        Objective::Inverse { of, .. } => describe(of),
        Objective::Stats { stat_type, stat_name, .. } => stat_name.clone().unwrap_or_else(|| stat_type.clone()),
        Objective::Advancement { id, .. } => id.clone(),
    }
}

/// The name of a counted item: the item's name, then ` x<count>` when the count is more than one
/// (`ItemObjectiveManager.init`, `displayName.append(" x${itemCount}")`).
fn count_name(item: &str, count: u32) -> Text {
    let name = wire::item_name(item);
    if count <= 1 {
        return name;
    }
    Text(Nbt::compound(vec![
        ("text", Nbt::string("")),
        ("extra", Nbt::list(vec![name.0, Nbt::compound(vec![("text", Nbt::string(&format!(" x{count}")))])])),
    ]))
}

fn stack(item: &str, item_id: &dyn Fn(&str) -> Option<i32>) -> Option<ItemStack> {
    item_id(item).map(|id| ItemStack { count: 1, item: id, added: vec![], removed: vec![] })
}

/// One square as the client's tile. `is_found` is the team's state for the square; `index` is its place on the card.
/// An item square is built as `wire::card_tiles` builds it, so a card of plain items reads the same either way.
pub fn to_tile(team: &str, square: &Square, index: usize, is_found: bool, item_id: &dyn Fn(&str) -> Option<i32>, tags: &Tags) -> CardTile {
    let mut image = CardTileImage { is_achieved: is_found, ..CardTileImage::default() };
    let mut image_list = Vec::new();
    let mut action = CardTileAction::None;
    let mut description = None;
    let name = match &square.objective {
        Objective::Item { item } => {
            image.item = stack(item, item_id);
            if let Some(stack) = &image.item {
                action = CardTileAction::Item(stack.clone());
            }
            if item == FREE_SPACE {
                image.decoration = Decoration::FreeSpace;
            }
            wire::item_name(item)
        }
        Objective::Count { item, count } => {
            image.item = stack(item, item_id).map(|stack| ItemStack { count: *count as i32, ..stack });
            if let Some(stack) = &image.item {
                action = CardTileAction::Item(stack.clone());
            }
            count_name(item, *count)
        }
        Objective::OneOf { entries, .. } | Objective::AllOf { entries, .. } => {
            let items = expand(entries, tags);
            let is_one_of = matches!(square.objective, Objective::OneOf { .. });
            image.item = items.iter().find_map(|item| stack(item, item_id));
            image.item_style = if is_one_of { ItemStyle::OneOf } else { ItemStyle::AllOf };
            image.decoration = Decoration::MultiItem;
            image_list = items
                .iter()
                .map(|item| CardTileImage {
                    item: stack(item, item_id),
                    is_achieved: is_found,
                    ..CardTileImage::default()
                })
                .collect();
            let key = if is_one_of { "bingo.objective.one_of" } else { "bingo.objective.all_of" };
            let first = items.first().map(|item| wire::item_name(item));
            italic(translated(key, vec![contents_name(first)]))
        }
        Objective::Inverse { of, .. } => {
            if let Objective::Item { item } = of.as_ref() {
                image.item = stack(item, item_id);
            }
            image.decoration = Decoration::Forbidden;
            let inner = match of.as_ref() {
                Objective::Item { item } => wire::item_name(item),
                other => Text::plain(&describe(other)),
            };
            italic(translated("bingo.objective.inverse", vec![inner]))
        }
        Objective::Stats { stat_type, stat_name, min, .. } => {
            image.decoration = Decoration::Advancement;
            italic(stat_name_text(stat_type, stat_name.as_deref(), *min))
        }
        Objective::Advancement { id, .. } => {
            image.decoration = Decoration::Advancement;
            action = CardTileAction::Advancement(id.clone());
            description = Some(advancement_text(id, "description", None));
            advancement_text(id, "title", Some("green"))
        }
    };
    // The objective's own lore first, then the tier, list and coordinate line (BingoObjectiveManager.kt).
    let mut lore: Vec<Text> = description.into_iter().collect();
    lore.push(wire::tile_lore(square.tier, index));
    CardTile {
        id: Some(describe(&square.objective)),
        image,
        image_list,
        action,
        item_tier: Some(square.tier),
        name: Some(name),
        lore,
        is_hidden: false,
        is_locked: false,
        is_flashing: false,
        progress: if is_found { 1.0 } else { 0.0 },
        team_keys: if is_found { vec![team.to_owned()] } else { vec![] },
    }
}

/// The vanilla translation of an advancement's `title` or `description`: `advancements.story.mine_stone.title` for
/// `minecraft:story/mine_stone` (the `minecraft` namespace is left out of the key, other namespaces stay in it). The id
/// is the fallback text, and `color` is the formatting the name takes.
pub fn advancement_text_key(id: &str, part: &str) -> String {
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    let dotted = path.replace('/', ".");
    if namespace == "minecraft" {
        format!("advancements.{dotted}.{part}")
    } else {
        format!("advancements.{namespace}.{dotted}.{part}")
    }
}

fn advancement_text(id: &str, part: &str, color: Option<&str>) -> Text {
    let key = advancement_text_key(id, part);
    let mut fields = vec![("translate", Nbt::string(&key)), ("fallback", Nbt::string(id))];
    if let Some(color) = color {
        fields.push(("color", Nbt::string(color)));
    }
    Text(Nbt::compound(fields))
}

/// The `update_card_tiles` packet for a board of any objectives: `(channel path, payload)`, as `wire::card_tiles` gives
/// for a plain card. `found` is the team's found squares. Errors when the board is not 25 squares.
pub fn card_from_objectives(
    team: &str,
    squares: &[Square],
    found: &[usize],
    item_id: &dyn Fn(&str) -> Option<i32>,
    tags: &Tags,
    should_notify: bool,
) -> Result<(&'static str, Vec<u8>), String> {
    card_from_objectives_seen(team, squares, found, &[], item_id, tags, should_notify)
}

/// [`card_from_objectives`] for a viewer who may not see every square: a square whose view is hidden is sent hidden
/// (hidden-items mode). A square with no view is shown.
pub fn card_from_objectives_seen(
    team: &str,
    squares: &[Square],
    found: &[usize],
    views: &[TileView],
    item_id: &dyn Fn(&str) -> Option<i32>,
    tags: &Tags,
    should_notify: bool,
) -> Result<(&'static str, Vec<u8>), String> {
    if squares.len() != CARD_SQUARES {
        return Err(format!("a card has {CARD_SQUARES} squares, not {}", squares.len()));
    }
    let tiles = squares
        .iter()
        .enumerate()
        .map(|(index, square)| {
            let tile = match views.get(index) {
                Some(view) if view.hidden => wire::hidden_tile(view.tier),
                _ => to_tile(team, square, index, found.contains(&index), item_id, tags),
            };
            (index as i32, tile)
        })
        .collect();
    let packet = CardTilesPacket { team_key: Some(team.to_owned()), tiles, should_notify };
    let mut writer = Writer::default();
    packet.write(&mut writer).map_err(|e| format!("update_card_tiles: {e:?}"))?;
    Ok(("update_card_tiles", writer.into_bytes()))
}

// ---- Cards with objective squares ----
//
// A card of plain items is a card of [`Objective::Item`] squares, and the session scores it as it always did. A card
// with advanced squares holds, in place of each such square's item, the key `objective:<id>`: an advancement id
// (`minecraft:adventure/arbalistic`) or a challenge of the original (`yet-another-minecraft-bingo:challenge/...`, read
// from `data/objectives.json`). The key is the square's only record, so the objective is read back from it when a
// game is restored and nothing can drift apart.

/// The prefix of the key an objective square holds in its card's item.
pub const KEY_PREFIX: &str = "objective:";
/// The original's challenge objectives the port can score, as `data/objectives.json` gives them (generated from the
/// original's `objectives/challenge/*.json`; NBT and component checks and the item counts are left out).
const CATALOG_JSON: &str = crate::data::objectives_json::JSON;

/// The challenge objectives by id, read once.
fn catalog() -> &'static HashMap<String, Objective> {
    static CATALOG: OnceLock<HashMap<String, Objective>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let root: Value = serde_json::from_str(CATALOG_JSON).expect("data/objectives.json is JSON");
        let object = root.as_object().expect("data/objectives.json is an object");
        object
            .iter()
            .filter_map(|(id, value)| parse_objective(value).map(|objective| (id.clone(), objective)))
            .collect()
    })
}

/// One objective of the catalog's form: `{"type": "item", "item"}`, `{"type": "one_of" | "all_of", "entries"}`,
/// `{"type": "inverse", "of"}` (permanent, as the original's default), or `{"type": "stats", "statType", "statName"?}`
/// (relative, `min` 1 and `max` unbounded unless the file gives them). `None` for anything else.
fn parse_objective(value: &Value) -> Option<Objective> {
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
    let entries = || -> Option<Vec<String>> {
        value.get("entries")?.as_array()?.iter().map(|entry| entry.as_str().map(str::to_string)).collect()
    };
    match value.get("type")?.as_str()? {
        "item" => Some(Objective::Item { item: text("item")? }),
        "one_of" => Some(Objective::OneOf { entries: entries()?, permanent: false }),
        "all_of" => Some(Objective::AllOf { entries: entries()?, permanent: false }),
        "inverse" => {
            let of = value.get("of")?;
            // `of` may be a bare item id, as `never_get_flint_and_steel` writes it.
            let of = match of.as_str() {
                Some(item) => Objective::Item { item: item.to_string() },
                None => parse_objective(of)?,
            };
            Some(Objective::Inverse { of: Box::new(of), permanent: true })
        }
        "stats" => Some(Objective::Stats {
            stat_type: text("statType")?,
            stat_name: text("statName"),
            // A fixed `min` or `max` is read as written; a random one (rolled per card in the original) keeps the default.
            min: value.get("min").and_then(Value::as_i64).unwrap_or(1),
            max: value.get("max").and_then(Value::as_i64).unwrap_or(i64::MAX),
            relative: true,
            permanent: false,
        }),
        _ => None,
    }
}

/// How many of an item a challenge asks for, as its `count` gives it: a random number between two bounds
/// (`NumberProvider.Random`, both included) or one of a list (`NumberProvider.Options`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum CountSpec {
    Range(i64, i64),
    Options(Vec<i64>),
}

impl CountSpec {
    /// The count when none was rolled: the smallest the spec allows.
    fn least(&self) -> i64 {
        match self {
            CountSpec::Range(low, _) => *low,
            CountSpec::Options(options) => options.iter().copied().min().unwrap_or(1),
        }
    }

    fn roll(&self, rng: &mut Rng) -> i64 {
        match self {
            CountSpec::Range(low, high) => low + rng.next_below((high - low + 1).max(1) as usize) as i64,
            CountSpec::Options(options) => options[rng.next_below(options.len())],
        }
    }
}

/// The count a catalog item challenge asks for, or `None` for an item with no `count` (a plain square).
fn count_spec(id: &str) -> Option<CountSpec> {
    let entry = &catalog_json()[id];
    if entry["type"].as_str() != Some("item") {
        return None;
    }
    let count = &entry["count"];
    if let Some(options) = count.as_array() {
        let options: Option<Vec<i64>> = options.iter().map(Value::as_i64).collect();
        return options.filter(|options| !options.is_empty()).map(CountSpec::Options);
    }
    match count["type"].as_str()? {
        "random" => Some(CountSpec::Range(count["min"].as_i64()?, count["max"].as_i64()?)),
        _ => None,
    }
}

/// The objective a square key stands for, or `None` for a key that is neither a catalog id nor a vanilla advancement.
pub fn objective_of_key(key: &str) -> Option<Objective> {
    let (id, rolled) = split_key(key)?;
    if let Some(objective) = catalog().get(id) {
        let mut objective = objective.clone();
        if let (Objective::Stats { min, .. }, Some(rolled)) = (&mut objective, rolled) {
            *min = rolled;
        }
        if let (Some(spec), Objective::Item { item }) = (count_spec(id), &objective) {
            let item = item.clone();
            let count = rolled.unwrap_or_else(|| spec.least()).max(1) as u32;
            objective = Objective::Count { item, count };
        }
        return Some(objective);
    }
    id.starts_with("minecraft:").then(|| Objective::Advancement { id: id.to_string(), permanent: false })
}

/// A square key's catalog id, and the number the card rolled for it (`<key>@<number>`, see [`roll_numbers`]).
fn split_key(key: &str) -> Option<(&str, Option<i64>)> {
    let id = key.strip_prefix(KEY_PREFIX)?;
    Some(match id.split_once('@') {
        Some((id, number)) => (id, number.parse().ok()),
        None => (id, None),
    })
}

/// The key without the number a card rolled for it, as the pool holds it.
pub fn base_key(key: &str) -> &str {
    key.split_once('@').map_or(key, |(base, _)| base)
}

/// The catalog's entries as JSON, read once.
fn catalog_json() -> &'static Value {
    static JSON: OnceLock<Value> = OnceLock::new();
    JSON.get_or_init(|| serde_json::from_str(CATALOG_JSON).expect("data/objectives.json is JSON"))
}

/// Rolls the goal of each square whose challenge gives a random one (`NumberProvider.Random`, resolved as the card is
/// made), for the squares `indices` of `card`. The number is part of the square's key, so it is saved with the card.
pub fn roll_numbers(seed: u64, card: &mut Card, indices: impl IntoIterator<Item = usize>) {
    let mut rng = Rng::new(seed ^ 0x6F62_6A6E_756D);
    for index in indices {
        let Some(square) = card.squares.get_mut(index) else { continue };
        let Some((id, None)) = split_key(&square.item) else { continue };
        if let Some(spec) = count_spec(id) {
            square.item = format!("{}@{}", square.item, spec.roll(&mut rng));
            continue;
        }
        let Some(range) = catalog_json()[id]["randomMin"].as_array() else { continue };
        let (Some(low), Some(high)) = (range[0].as_i64(), range[1].as_i64()) else { continue };
        let rolled = low + rng.next_below((high - low + 1) as usize) as i64;
        square.item = format!("{}@{rolled}", square.item);
    }
}

/// How a square is shown: what its challenge's `display` gives over the objective's own picture and name
/// (`ObjectiveDisplayService.resolve`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Display {
    pub item: Option<String>,
    /// The name's translation key, its English, and its arguments.
    pub name: Option<(String, String, Vec<String>)>,
    pub forbidden: bool,
}

/// The `display` of the challenge a square key names; empty for a key without one (an advancement, an item).
pub fn display_of_key(key: &str) -> Display {
    let Some((id, rolled)) = split_key(key) else { return Display::default() };
    let entry = &catalog_json()[id];
    let min = rolled.or_else(|| entry["min"].as_i64()).unwrap_or(1).to_string();
    let display = &entry["display"];
    let fill = |text: &str| text.replace("%min%", &min);
    let name = display["name"]["translate"].as_str().map(|translate| {
        let fallback = fill(display["name"]["fallback"].as_str().unwrap_or(translate));
        let args = display["name"]["with"].as_array().map(|with| with.iter().filter_map(Value::as_str).map(fill).collect());
        (translate.to_string(), fallback, args.unwrap_or_default())
    });
    Display {
        item: display["item"].as_str().map(str::to_string),
        name,
        forbidden: display["decoration"].as_str() == Some("FORBIDDEN"),
    }
}

/// Gives a square's tile the picture, name and mark of its challenge.
pub fn dress_tile(tile: &mut CardTile, key: &str, item_id: &dyn Fn(&str) -> Option<i32>) {
    let display = display_of_key(key);
    if let Some(stack) = display.item.as_deref().and_then(|item| stack(item, item_id)) {
        tile.image.item = Some(stack);
    }
    if display.forbidden {
        tile.image.decoration = Decoration::Forbidden;
    }
    if let Some((translate, fallback, args)) = display.name {
        let mut fields = vec![("translate", Nbt::string(&translate)), ("fallback", Nbt::string(&fallback))];
        if !args.is_empty() {
            fields.push(("with", Nbt::list(args.iter().map(|arg| Nbt::string(arg)).collect())));
        }
        tile.name = Some(italic(Text(Nbt::compound(fields))));
    }
}

/// The key a pool entry of the original's tier lists becomes, when it can be scored: every advancement, and every
/// challenge the catalog has. `None` for plain items and for challenges the port cannot score.
fn key_for_entry(entry: &str) -> Option<String> {
    let key = format!("{KEY_PREFIX}{entry}");
    objective_of_key(&key).map(|_| key)
}

/// The pool with the advanced squares added: each advancement and each scorable challenge of the original's tier lists
/// joins the tier it has in its list, with weight 1. The item entries are left as they are.
pub fn with_objectives(pool: &Pool) -> Pool {
    let mut pool = pool.clone();
    for (name, json) in pool::TIER_LISTS {
        if name != "advancements" && name != "challenge" {
            continue;
        }
        let Ok(list) = pool::parse_tier_list(json) else { continue };
        for (tier, entries) in list.tiers.iter().enumerate() {
            for entry in entries {
                let Some(key) = key_for_entry(entry) else { continue };
                if !pool.tiers[tier].contains(&key) {
                    pool.tiers[tier].push(key);
                    pool.weights[tier].push(1.0);
                }
            }
        }
    }
    pool
}

/// The squares of a card with objective squares, or `None` for a card of plain items (the session scores those as
/// it always has). Each square is its key's objective, or a plain item for an item.
pub fn card_squares(card: &Card) -> Option<Vec<Square>> {
    if !card.squares.iter().any(|square| square.item.starts_with(KEY_PREFIX)) {
        return None;
    }
    Some(
        card.squares
            .iter()
            .map(|square| Square {
                objective: objective_of_key(&square.item).unwrap_or_else(|| Objective::Item { item: square.item.clone() }),
                tier: square.tier,
            })
            .collect(),
    )
}

impl Runtime {
    /// Forgets the squares `squares` (a square replaced by another objective starts afresh: its permanent holders and
    /// its statistic baseline go).
    pub fn forget(&mut self, squares: &[usize]) {
        self.once.retain(|square, _| !squares.contains(square));
        self.baseline.retain(|(square, _), _| !squares.contains(square));
        self.last.retain(|(square, _), _| !squares.contains(square));
    }

    /// Takes the baseline of every relative statistic square (also one behind an inverse) as play begins, so that what a
    /// player does before the first poll counts. The original resets the statistics at the start instead.
    pub fn prime(&mut self, squares: &[Square], members: &[u128], facts: &dyn Facts) {
        for (index, square) in squares.iter().enumerate() {
            let objective = match &square.objective {
                Objective::Inverse { of, .. } => of.as_ref(),
                other => other,
            };
            let Objective::Stats { stat_type, stat_name, relative: true, .. } = objective else { continue };
            for &uuid in members {
                if let Some(value) = facts.stat(uuid, stat_type, stat_name.as_deref()) {
                    self.baseline.entry((index, uuid)).or_insert(value);
                    self.last.insert((index, uuid), value);
                }
            }
        }
    }

    /// The runtime as JSON, for `game-state.json`: the players each permanent square has been held by, and each
    /// relative stat's baseline. Sorted, so the same state gives the same text.
    pub fn to_json(&self) -> Value {
        let once: BTreeMap<usize, Vec<String>> = self
            .once
            .iter()
            .map(|(&square, players)| {
                let mut hex: Vec<String> = players.iter().map(|&player| format!("{player:032x}")).collect();
                hex.sort();
                (square, hex)
            })
            .collect();
        let baseline: BTreeMap<(usize, String), i64> = self
            .baseline
            .iter()
            .map(|(&(square, player), &value)| ((square, format!("{player:032x}")), value))
            .collect();
        let baseline: Vec<Value> = baseline
            .into_iter()
            .map(|((square, player), value)| json!({ "square": square, "player": player, "value": value }))
            .collect();
        let entries = |map: BTreeMap<(usize, String), i64>| -> Vec<Value> {
            map.into_iter().map(|((square, player), value)| json!({ "square": square, "player": player, "value": value })).collect()
        };
        let last = entries(self.last.iter().map(|(&(square, player), &value)| ((square, format!("{player:032x}")), value)).collect());
        let mut value = json!({ "once": once, "baseline": baseline });
        if !last.is_empty() {
            value["last"] = json!(last);
        }
        value
    }

    /// Reads [`Runtime::to_json`]. Entries that do not parse are left out.
    pub fn from_json(value: &Value) -> Self {
        let mut runtime = Runtime::default();
        let hex = |text: &str| u128::from_str_radix(text, 16).ok();
        if let Some(object) = value.get("once").and_then(Value::as_object) {
            for (key, list) in object {
                let (Ok(square), Some(list)) = (key.parse::<usize>(), list.as_array()) else { continue };
                let set = runtime.once.entry(square).or_default();
                set.extend(list.iter().filter_map(Value::as_str).filter_map(hex));
            }
        }
        let entries = |name: &str| -> Vec<((usize, u128), i64)> {
            let list = value.get(name).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            list.iter()
                .filter_map(|entry| {
                    let square = entry.get("square")?.as_u64()? as usize;
                    let player = entry.get("player").and_then(Value::as_str).and_then(hex)?;
                    Some(((square, player), entry.get("value")?.as_i64()?))
                })
                .collect()
        };
        runtime.baseline = entries("baseline").into_iter().collect();
        runtime.last = entries("last").into_iter().collect();
        runtime
    }
}
