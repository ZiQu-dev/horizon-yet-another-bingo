//! Session: one bingo game on the server with its lobby and its teams. Before play, the teams and the ready timer
//! decide when the game starts (`start`, `ready`, `join`, `shuffleteams`); during play every team plays the same card,
//! and each team has its own progress, its own win and its own place in the ranking.
//!
//! Mirrors the original's `/bingo` commands, team rules, ready timer and scoring (`orig-teams-commands.md`). Pure logic:
//! everything goes out through [`ServerHost`], and the events of [`Game`] are turned into packets here.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::card_gen::{self, generate_card, load_pool, replace_squares, Pool, Rng};
use super::commands::{self, Command, VoteChoice};
use super::coords;
use super::difficulty;
use super::feed::{self, Kind, Viewer};
use super::game::{Event, Game, GameOptions, GameSnapshot};
use super::hidden_consume::{self, CardMode, HeldStack, Sight, TileView};
use super::infobook;
use super::host::ServerHost;
use super::kit::{self, KitCommand};
use super::map_items::{self, Flashes, MapItems, SquareState, Want, FILLED_MAP, MAP_IDS_FILE, PREVIEW_KEY};
use super::map_render::{CardView, IconSource, Overlays};
use super::texts::{self, Line, Span};
use super::world_reset::{self, Outcome, WorldPort, WorldReset};
use super::multicard::{
    complete_card, finish_card_on_goal, reroll_card, round_ends, settle_pending, stalemate_action, stalemate_reason,
    team_score, CardCompletion, CardState, Completion, CompletionOutcome, EndCause, Rules, StalemateAction, StalemateReason,
    compare_teams, leading_team, StalemateBehavior, TeamRound, WinCondition,
};
use super::map_render::Decoration as MapDecoration;
use super::objectives::{self, Runtime};
use super::options::{EndWhen, Goal, Mode, Options, Toggle};
use super::prefs::{self, Setting};
use super::reroll_spam::{self, Effect, RerollSpam};
use super::ready::{encode_update_v2, postgame_packet, vote_for_id, PostgameTimer, ReadyOptions, ReadyTimer, TICK_MILLIS};
use super::resume;
use super::stats::{self, Captures};
use super::store::{self, HistoryEntry, HistoryPlayer, HistoryTeam};
use super::scoring;
use super::teams::{self, Teams};
use super::types::{Card, Objective, Player, TeamProgress, CARD_SQUARES, FREE_SPACE};
use super::wire;
use crate::buf::{decode, encode};
use crate::card_tile::{CardTile, TierLabel};
use crate::card_tile_image::CardTileImage;
use crate::update_card_tiles::CardTilesPacket;
use crate::game::GameStatus;
use crate::item::ItemStack;
use crate::game_over::ScoreRanking;
use crate::ready::SetReadyPacket;
use crate::update_settings::PlayerSettings;
use crate::score_update::TeamScore;
use crate::text::Text;
use crate::nbt::Nbt;
use crate::display_cards::{CardDisplay, CardDisplayPacket, PlayerProfile};
use serde_json::{json, Map, Value};

/// `CardViewService.FLASHING_DURATION`: a scored tile flashes for 4 seconds.
const FLASH_TICKS: u64 = 80;
/// Files in the mod's data folder.
const OPTIONS_FILE: &str = "options.json";
const SETTINGS_FILE: &str = "player-settings.json";
const HISTORY_FILE: &str = "history.jsonl";
/// The game in progress or just ended, so a server restart does not lose the round (the original saves its whole
/// state). Written when play begins and then every few seconds, after each scored item, after a join during play, after
/// a time limit change, after a resume and when the game ends, and at server stop. Emptied when the game is reset. A
/// Playing or Postgame snapshot is restored.
const GAME_STATE_FILE: &str = "game-state.json";
/// Format version of `game-state.json`.
const GAME_STATE_VERSION: u64 = 1;
/// Server ticks between two saves of a game in progress (5 s), so a restart loses little of the timer.
const SAVE_INTERVAL_TICKS: u64 = 100;
/// The key of `options.json` for the time limit, which is one of the original's saved options.
const TIME_LIMIT_KEY: &str = "timeLimitSecs";
/// Milliseconds per server tick, to count the ticks a card has been in play.
const MS_PER_TICK: i64 = 50;
/// The command that readies a player up, as the lobby's hint names it.
const READY_COMMAND: &str = "/bingo ready";
/// Mixed into the seed of the auto shuffle at the start, so it does not repeat the card's own shuffles.
const AUTO_SHUFFLE_SALT: u64 = 0x5EED_7EA5_0000_0001;
/// Server ticks between two reads of the objective squares that no event reports (stats, advancements): one second.
const OBJECTIVE_POLL_TICKS: u64 = 20;
/// Server ticks a player's lobby book waits, after the join, for the client's settings that tell whether it runs the
/// card HUD: three seconds. A client without the mod never answers, and gets its book when the wait ends.
const BOOK_HUD_WAIT_TICKS: u64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOptions {
    /// Seed of the first card. Each reset moves on to the next seed. The shuffles of `shuffleteams` start from it too.
    pub seed: u64,
    pub game: GameOptions,
    pub ready: ReadyOptions,
    /// `(distance, spread)` of `spreadplayers` at the start, used when there are two teams or more. `None` leaves
    /// the players where they stand.
    pub spread: Option<(i32, i32)>,
    /// Rules of the round: goal, mode, end condition and the toggles (changed by the `bingo` option commands).
    pub rules: Options,
    /// Seconds a resumed game is extended by when its time limit has run out (`extendRoundTimeLimitByMinutes`, 15 min).
    pub extend_secs: i32,
    /// Whether the world is a lobby world (`lobby_mode`, the original's `state.isLobbyMode`). Off, a game is played where
    /// the players are: no world is reset, nobody is moved, and nothing of theirs is cleared. The default is on, for the
    /// tests of the lobby's game; the Horizon adapter always says it, and says off unless it is sure.
    pub lobby_mode: bool,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            seed: 0,
            game: GameOptions::default(),
            ready: ReadyOptions::default(),
            spread: None,
            rules: Options::default(),
            extend_secs: 15 * 60,
            lobby_mode: true,
        }
    }
}

pub struct Session {
    options: SessionOptions,
    game: Game,
    pool: Pool,
    /// Seed for the next card made.
    seed: u64,
    /// Generator of the shuffles.
    rng: Rng,
    /// The reroll spam's counter (the primed TNT and the spam of the lobby panel's reroll).
    reroll_spam: RerollSpam,
    teams: Teams,
    /// The message feed of the game (`state.gameMessages`), kept for the resends.
    feed: super::feed::Feed,
    ready: ReadyTimer,
    /// The lobby flow of a start: the players out of the vanilla worlds, the reset, and the players into the new game.
    world: WorldReset,
    /// Players who joined while the game was Pregame and have not been sent to the lobby yet (the lobby was not open,
    /// or the move was refused). The lobby gate sends them on the next ticks (`gather_in_lobby`).
    lobby_wanted: BTreeSet<u128>,
    /// The cards of the round, in the order they were made. The first is made when play begins; the others are made as
    /// teams need them (`multicard`). A one-card round has one entry, and every team plays it.
    cards: Vec<Card>,
    /// The playing tick each card was made at. A card completed within 3 ticks of it ends a multi-card game.
    card_started: Vec<u64>,
    /// The card index each team plays, by `BingoTeamKey.id`.
    team_card: BTreeMap<String, usize>,
    /// Each team's completions of cards, `(card index, counts as a win)`, in the order they happened.
    completions: BTreeMap<String, Vec<(usize, bool)>>,
    /// Teams that have finished the round, with the time in milliseconds they finished.
    finished: BTreeMap<String, u64>,
    /// Progress of each team that plays, by `BingoTeamKey.id`, on the card it plays.
    progress: BTreeMap<String, TeamProgress>,
    /// `ReplaceGoals`: the score each team has from the goals already replaced (`persistentScore`), by `BingoTeamKey.id`.
    /// Empty in the other rounds.
    persistent: BTreeMap<String, TeamScore>,
    /// Teams added to the server's team list by the start, removed again on reset.
    added_teams: Vec<String>,
    /// Each team's saved `/coords` entries, by team key. Cleared on reset, as the original's `chatCoordinates`.
    team_coords: BTreeMap<String, Vec<coords::Entry>>,
    /// Boss bars shown, as (player, bar id), so they can be hidden at the end.
    boss_bars: BTreeSet<(u128, String)>,
    /// Server ticks so far, for the periodic packets.
    ticks: u64,
    /// Rules of the round.
    rules: Options,
    /// Lockout: which team owns each square, one map per card (indexed like `cards`).
    owners: Vec<HashMap<usize, String>>,
    /// Squares each team has seen (`teamsSeen`), by team key: a square is seen once a player of the team holds its item.
    /// It only grows during a round. Hidden-items mode reads it; it is saved only while that mode is on.
    seen: BTreeMap<String, Vec<usize>>,
    /// Teams that reached the goal, in the order they did.
    reached: Vec<String>,
    /// Postgame votes by player.
    votes: BTreeMap<u128, VoteChoice>,
    /// The options voted for, in the order each was first voted for: the original's tie goes to the first of them.
    vote_order: Vec<VoteChoice>,
    /// The countdown of the postgame vote.
    post: PostgameTimer,
    /// The end condition and win condition as they were before a resume changed them; a reset puts them back.
    resume_saved: Option<(EndWhen, WinCondition)>,
    /// Teams that had reached the goal when the game was resumed: they play again, as the original's resume makes them.
    thawed: Vec<String>,
    /// Ticks with nobody online while a game runs, for the reset when everyone has left.
    empty_ticks: u64,
    /// The data files have been read.
    loaded: bool,
    /// The players' saved settings: the file keeps them, `prefs` changes them, and a first join saves the defaults. A
    /// player with none has the defaults.
    settings: HashMap<u128, PlayerSettings>,
    /// Finished games, oldest first, from `history.jsonl`.
    history: Vec<HistoryEntry>,
    /// The game was ended by `/bingo end`, not by a win or the time limit.
    forfeit: bool,
    /// Why the game ends when no team won, for the end's chat (`announce_end`). Set just before the end, taken by it.
    end_reason: Option<Line>,
    /// The teams that won a card by a stalemate this round, and whether it was `WinByStalemate` (not a full lockout
    /// board). Such a game cannot be resumed (`GameResumeService.isResumeAvailable`).
    auto_wins: Vec<(String, bool)>,
    /// Whether a stalemate ended the game: resuming it sets the stalemate behaviour to do nothing.
    stalemate_ended: bool,
    /// The stalemate behaviour a resume replaced, given back at the reset.
    resume_stalemate: Option<StalemateBehavior>,
    /// The round's goal before Keep Playing raised it (`RestoreGoal`); a reset puts it back.
    resume_goal: Option<Goal>,
    /// The time limit the next reset puts back (`RestoreTimeLimit`), after a limit set during play or one that Keep
    /// Playing changed. `Some(None)` restores "no limit".
    time_limit_restore: Option<Option<i32>>,
    /// The game's end as the sidebar shows it (`sidebar::End`): set when the game ends, cleared when it goes back to
    /// Pregame.
    sidebar_end: Option<super::sidebar::End>,
    /// Who won the game that ended (`Some(None)`: nobody), for the end screen sent again to a player who joins in
    /// Postgame. `None` while no game is over.
    end_winner: Option<Option<String>>,
    /// The seed the vanilla worlds were reset with at the last start (the end's chat and screen show it).
    world_seed: Option<u64>,
    /// A game restored from `game-state.json` waits for its players: the empty-server reset does not run until one
    /// of them has joined.
    await_rejoin: bool,
    /// The translatable reply of the last command, when its reply has a translation key (see [`Session::take_reply`]).
    reply: Option<Line>,
    /// Whether the events being dispatched come from the start itself (see `countdown_titles`).
    countdown_first: bool,
    /// The advancement and death messages, hidden outside a round (see `lobby_messages`).
    lobby_messages: super::lobby_messages::LobbyMessages,
    /// The players held still by the countdown's effects (`lobby_scene::freeze_commands`) and not yet released. One who
    /// is offline when the others are released is released on their return.
    frozen: BTreeSet<u128>,
    /// The members of a team who were offline when the round began: they are given the start's things on their return.
    missed_start: BTreeSet<u128>,
    /// Items each player found this round, for the history and `stats` (see `stats::Captures`).
    captures: Captures,
    /// The picture of each advancement a square can hold, as the host reads it (`ServerHost::advancement_icon`).
    advancement_icons: BTreeMap<String, Option<String>>,
    /// Each card's objective state (`objectives::Runtime`), indexed like `cards`. Read by a card with objective squares.
    objective_runtime: Vec<Runtime>,
    /// Each player's inventory as last reported (`on_inventory`), by player: what the objective squares are read from.
    held: HashMap<u128, HashMap<String, u32>>,
    /// Players whose inventory has been reported since the session started. An objective round is scored only once every
    /// online member has been reported, so a restored game never reads an unknown inventory as an empty one.
    reported: HashSet<u128>,
    /// The players' map items (`map_items`): the team cards, the lobby preview and the mementos.
    maps: MapItems,
    /// The squares that flash on the team maps, since they were scored.
    flashes: Flashes,
    /// The players given the lobby's tutorial book this session (`infobook`), so each gets one once.
    books_given: HashSet<u128>,
    /// Players whose client has sent its settings since they joined: such a client registered the mod's channels, so it
    /// runs the card HUD (the original's `CardViewService.supportsCardHud`). Not read from the saved settings, which
    /// keep the players of earlier sessions. Cleared when the player leaves.
    hud: HashSet<u128>,
    /// What each player's card HUD was last sent before play (the bytes of its packets), by player, so the lobby's
    /// cards go out only when they change.
    lobby_cards: HashMap<u128, Vec<u8>>,
    /// The tick each player joined at, for the lobby book's wait for the client's answer (see `give_lobby_books`).
    joined_at: HashMap<u128, u64>,
    /// Players the night vision controller has given the effect and not taken it back from. Not saved: after a restart a
    /// player keeps the effect they have until the controller next checks them.
    night_vision: BTreeSet<u128>,
    /// The tick each player was last reset at, for the elytra mode's wait for the queued `clear`.
    reset_at: HashMap<u128, u64>,
    /// The tick the players without a team were last told to join one, by a refused start.
    missing_teams_notified: Option<u64>,
    /// The tick each team's score last changed at, for the tie announcement (the original's `scoreUpdatedAt`).
    score_updated: BTreeMap<String, u64>,
    /// Outside Lobby Mode nobody's inventory is cleared, so what the players already hold is scored on the first tick of play.
    score_held: bool,
    /// `/bingo lobby`'s warnings.
    lobby_prompt: super::lobby_mode::LobbyPrompt,
}

mod round;

/// A team's score and the round's leader before its progress changes. The change is announced from these and the
/// score after it (`ScoredItemCheck.updateScores` and `postTickCards`).
#[derive(Debug, Clone)]
struct Standing {
    score: TeamScore,
    leader: Option<String>,
}

/// `BingoConfig.nightVisionInSpectator` and `nightVisionInPostgame`, at their defaults: the port has no config file yet.
const NIGHT_VISION_IN_SPECTATOR: bool = true;
const NIGHT_VISION_IN_POSTGAME: bool = true;
/// Server ticks before night vision that did not arrive (or was lost again) is given once more.
const NIGHT_VISION_RETRY_TICKS: u64 = 10;
/// `BingoOptions.showCompletedLines`, `showCompletedItems` and `showLeadingTeam`, at their defaults (all shown): the
/// session has no such options yet.
const SHOW_COMPLETED_LINES: bool = true;
const SHOW_COMPLETED_ITEMS: bool = true;
const SHOW_LEADING_TEAM: bool = true;

impl Session {
    /// Replaces the card pool; the adapter installs the pool read from the assets folder (its item tags).
    pub fn set_pool(&mut self, pool: Pool) {
        self.pool = pool;
    }

    /// Installs the pictures the maps are drawn with: the item pictures and the map overlays (see `map_render`).
    pub fn set_map_assets(&mut self, icons: Box<dyn IconSource + Send>, overlays: Overlays) {
        self.maps.set_assets(icons, overlays);
    }

    pub fn new(options: SessionOptions) -> Self {
        let game = Game::new(options.game.clone());
        let seed = options.seed;
        Self {
            game,
            pool: load_pool(),
            seed,
            rng: Rng::new(seed),
            reroll_spam: RerollSpam::default(),
            teams: Teams::new(),
            feed: super::feed::Feed::default(),
            ready: ReadyTimer::new(options.ready),
            world: WorldReset::new(),
            lobby_wanted: BTreeSet::new(),
            cards: Vec::new(),
            card_started: Vec::new(),
            team_card: BTreeMap::new(),
            completions: BTreeMap::new(),
            finished: BTreeMap::new(),
            progress: BTreeMap::new(),
            persistent: BTreeMap::new(),
            added_teams: Vec::new(),
            team_coords: BTreeMap::new(),
            boss_bars: BTreeSet::new(),
            ticks: 0,
            rules: options.rules.clone(),
            owners: Vec::new(),
            seen: BTreeMap::new(),
            reached: Vec::new(),
            votes: BTreeMap::new(),
            vote_order: Vec::new(),
            post: PostgameTimer::default(),
            resume_saved: None,
            thawed: Vec::new(),
            empty_ticks: 0,
            loaded: false,
            settings: HashMap::new(),
            history: Vec::new(),
            forfeit: false,
            end_reason: None,
            auto_wins: Vec::new(),
            stalemate_ended: false,
            resume_stalemate: None,
            resume_goal: None,
            time_limit_restore: None,
            sidebar_end: None,
            end_winner: None,
            world_seed: None,
            await_rejoin: false,
            reply: None,
            countdown_first: false,
            lobby_messages: Default::default(),
            frozen: BTreeSet::new(),
            captures: Captures::default(),
            advancement_icons: BTreeMap::new(),
            objective_runtime: Vec::new(),
            held: HashMap::new(),
            reported: HashSet::new(),
            maps: MapItems::new(),
            flashes: Flashes::default(),
            books_given: HashSet::new(),
            hud: HashSet::new(),
            lobby_cards: HashMap::new(),
            joined_at: HashMap::new(),
            night_vision: BTreeSet::new(),
            reset_at: HashMap::new(),
            missed_start: BTreeSet::new(),
            score_updated: BTreeMap::new(),
            missing_teams_notified: None,
            score_held: false,
            lobby_prompt: Default::default(),
            options,
        }
    }

    /// Whether this world is in Lobby Mode (see [`SessionOptions::lobby_mode`]).
    pub fn lobby_mode(&self) -> bool {
        self.options.lobby_mode
    }

    /// Reads the saved options, the players' settings, the history and a game in progress, once, on the first call of
    /// any hook. A missing or damaged file leaves the defaults; a damaged game file leaves the lobby.
    fn ensure_loaded(&mut self, host: &mut dyn ServerHost) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        if let Some(text) = host.read_file(OPTIONS_FILE) {
            self.rules = store::options_from_json(&text);
            if let Some(limit) = serde_json::from_str::<Value>(&text).ok().and_then(|value| value.get(TIME_LIMIT_KEY).cloned()) {
                let secs = limit.as_i64().and_then(|secs| i32::try_from(secs).ok()).filter(|secs| *secs >= 0);
                if secs.is_some() || limit.is_null() {
                    self.game.set_time_limit(secs);
                }
            }
        }
        if let Some(text) = host.read_file(SETTINGS_FILE) {
            self.settings = store::settings_from_json(&text);
        }
        if let Some(text) = host.read_file(HISTORY_FILE) {
            self.history = store::parse_history(&text);
        }
        if let Some(text) = host.read_file(MAP_IDS_FILE) {
            self.maps.load_ids(&text);
        }
        if let Some(text) = host.read_file(GAME_STATE_FILE) {
            // An empty file is no game (see `clear_saved_game`). Anything else that does not restore is warned once.
            if !text.trim().is_empty() {
                let lobby_limit = self.game.time_limit_secs();
                let restored = match saved_phase(&text) {
                    Some(GameStatus::Playing | GameStatus::Postgame) => self.restore_from_json(&text),
                    Some(_) => Err("it is not a game in progress".to_string()),
                    // No readable phase: the snapshot parser names what is wrong.
                    None => Err(parse_snapshot(&text).err().unwrap_or_else(|| "no readable phase".to_string())),
                };
                if restored.is_ok() && self.game.time_limit_secs() != lobby_limit {
                    // The round's own limit (set during play, or removed by Keep Playing): the reset gives the lobby's back.
                    self.time_limit_restore = Some(lobby_limit);
                }
                if let Err(e) = restored {
                    host.warn(&format!("bingo: {GAME_STATE_FILE} not restored, starting with no game: {e}"));
                }
            }
        }
    }

    /// The game in progress as JSON (`game-state.json`): the phase, the timer, the seed, the round rules, the card, each
    /// team's progress, the lockout owners, the teams that reached the goal, the postgame votes, the teams and
    /// spectators by player uuid, and the server teams the start added. Keys are sorted where a map is written, so the
    /// same state always gives the same text.
    pub fn snapshot_json(&self) -> String {
        let game = self.game.snapshot();
        let rules = serde_json::from_str::<Value>(&store::options_to_json(&self.rules)).expect("round options are JSON");
        let card = match self.cards.first() {
            Some(card) => card_value(card),
            None => Value::Null,
        };
        let progress: BTreeMap<&str, &Vec<usize>> =
            self.progress.iter().map(|(team, progress)| (team.as_str(), &progress.found)).collect();
        let seen: BTreeMap<&str, &Vec<usize>> = self.seen.iter().map(|(team, squares)| (team.as_str(), squares)).collect();
        // Squares are numbered over the cards as card * 25 + square, so a one-card round keeps the numbers it always had.
        let owners: BTreeMap<String, &String> = self
            .owners
            .iter()
            .enumerate()
            .flat_map(|(index, map)| map.iter().map(move |(square, team)| ((index * CARD_SQUARES + square).to_string(), team)))
            .collect();
        let votes: BTreeMap<String, &str> =
            self.votes.iter().map(|(&player, &choice)| (store::uuid_hex(player), vote_name(choice))).collect();
        let (members, spectators) = self.teams.parts();
        let members: Vec<Value> =
            members.iter().map(|&(player, team)| json!({ "uuid": store::uuid_hex(player), "team": team })).collect();
        let spectators: Vec<String> = spectators.into_iter().map(store::uuid_hex).collect();
        let mut value = json!({
            "version": GAME_STATE_VERSION,
            "phase": status_name(game.status),
            "countdownTicks": game.countdown_ticks,
            "elapsedTicks": game.playing_ticks,
            "timeLimitSecs": game.time_limit_secs,
            "seed": self.seed,
            "rules": rules,
            "addedTeams": self.added_teams,
            "card": card,
            "progress": progress,
            "owners": owners,
            "reached": self.reached,
            "votes": votes,
            "members": members,
            "spectators": spectators,
        });
        // Written only for a round that is multi-card or has more than one card, so a one-card round keeps its text.
        if self.is_multi() || self.cards.len() > 1 {
            let cards: Vec<Value> = self.cards.iter().map(card_value).collect();
            value["cards"] = json!(cards);
            value["cardStarted"] = json!(self.card_started);
            value["teamCard"] = json!(self.team_card);
            value["completions"] = json!(self.completions);
            value["finished"] = json!(self.finished);
        }
        // Written only by a ReplaceGoals round, so the text of the other rounds does not change.
        if self.rules.win_condition == WinCondition::ReplaceGoals {
            let persistent: BTreeMap<&str, Value> = self
                .persistent
                .iter()
                .map(|(team, score)| (team.as_str(), json!({ "items": score.items, "lines": score.lines })))
                .collect();
            value["persistent"] = json!(persistent);
        }
        if self.rules.hidden_consume.hidden_items {
            value["seen"] = json!(seen);
        }
        value["captures"] = self.captures.to_json();
        // The keys below are written only when they have something to say, so the text of the other rounds does not
        // change.
        if !self.missed_start.is_empty() {
            let missed: Vec<String> = self.missed_start.iter().map(|&player| store::uuid_hex(player)).collect();
            value["missedStart"] = json!(missed);
        }
        if let Some(seed) = self.world_seed {
            value["worldSeed"] = json!(seed);
        }
        // A one-card round keeps its finished teams in `reached`; their times go beside it.
        if value.get("cards").is_none() && self.finished.values().any(|&at| at != 0) {
            value["finishTimes"] = json!(self.finished);
        }
        if let Some((end_when, win_condition)) = self.resume_saved {
            let before = Options { end_when, win_condition, ..self.rules.clone() };
            value["rulesBeforeResume"] =
                serde_json::from_str(&store::options_to_json(&before)).expect("round options are JSON");
        }
        if let (GameStatus::Postgame, Some(winner), Some(end)) = (game.status, &self.end_winner, &self.sidebar_end) {
            value["end"] = json!({
                "winner": winner,
                "reason": { "key": end.reason.key, "args": end.reason.args },
                "forfeit": self.forfeit,
            });
        }
        if !self.thawed.is_empty() {
            value["thawed"] = json!(self.thawed);
        }
        // Written only by a round with objective squares, so the text of the plain rounds does not change.
        if self.cards.iter().any(|card| objectives::card_squares(card).is_some()) {
            value["objectiveRuntime"] = Value::Array(self.objective_runtime.iter().map(Runtime::to_json).collect());
        }
        // Written only when a reset has a limit to put back.
        if let Some(restore) = self.time_limit_restore {
            value["timeLimitRestore"] = json!(restore);
        }
        // Written only when a resume raised the goal, as the goal before it (the options' `goal` value).
        if let Some(goal) = self.resume_goal {
            let before = Options { goal, ..self.rules.clone() };
            value["goalBeforeResume"] = serde_json::from_str::<Value>(&store::options_to_json(&before))
                .expect("round options are JSON")["goal"]
                .clone();
        }
        serde_json::to_string_pretty(&value).expect("a JSON value always serializes")
    }

    /// Puts the session back to a snapshot from [`Session::snapshot_json`], in any phase. The text is checked in full
    /// first: when it is not a valid snapshot the error is returned and nothing changes. The restored timer keeps the
    /// saved elapsed time; no events are sent, since the players get the game when they join (`on_join`).
    pub fn restore_from_json(&mut self, text: &str) -> Result<(), String> {
        let saved = parse_snapshot(text)?;
        self.game.restore(saved.game);
        self.seed = saved.seed;
        self.rules = saved.rules;
        self.added_teams = saved.added_teams;
        self.cards = saved.cards;
        self.card_started = saved.card_started;
        self.team_card = saved.team_card;
        self.completions = saved.completions;
        self.finished = saved.finished;
        self.progress = saved.progress;
        self.persistent = saved.persistent;
        self.owners = saved.owners;
        self.seen = saved.seen;
        self.reached = saved.reached;
        self.votes = saved.votes;
        self.teams = saved.teams;
        // Read apart from the snapshot itself: a game saved before the ledger existed has none.
        self.captures = serde_json::from_str::<Value>(text).ok().and_then(|value| value.get("captures").map(Captures::from_json)).unwrap_or_default();
        let saved_value = serde_json::from_str::<Value>(text).ok();
        self.time_limit_restore = saved_value
            .as_ref()
            .and_then(|value| value.get("timeLimitRestore"))
            .map(|value| value.as_i64().and_then(|secs| i32::try_from(secs).ok()));
        self.objective_runtime = (0..self.cards.len())
            .map(|index| {
                saved_value
                    .as_ref()
                    .and_then(|value| value.get("objectiveRuntime"))
                    .and_then(|list| list.get(index))
                    .map(Runtime::from_json)
                    .unwrap_or_default()
            })
            .collect();
        self.thawed = saved_value
            .as_ref()
            .and_then(|value| value.get("thawed")?.as_array())
            .map(|list| list.iter().filter_map(|key| key.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        self.boss_bars.clear();
        self.forfeit = false;
        self.empty_ticks = 0;
        self.missed_start = saved_value
            .as_ref()
            .and_then(|value| value.get("missedStart")?.as_array())
            .map(|list| list.iter().filter_map(|uuid| store::uuid_from(uuid.as_str()?)).collect())
            .unwrap_or_default();
        self.world_seed = saved_value.as_ref().and_then(|value| value.get("worldSeed")?.as_u64());
        self.resume_saved = saved_value
            .as_ref()
            .and_then(|value| value.get("rulesBeforeResume"))
            .map(|value| store::options_from_json(&value.to_string()))
            .map(|before| (before.end_when, before.win_condition));
        self.resume_goal = saved_value
            .as_ref()
            .and_then(|value| value.get("goalBeforeResume"))
            .map(|goal| store::options_from_json(&json!({ "goal": goal }).to_string()).goal);
        if let Some(times) = saved_value.as_ref().and_then(|value| value.get("finishTimes")?.as_object()) {
            for (team, at) in times {
                if let (Some(slot), Some(at)) = (self.finished.get_mut(team), at.as_u64()) {
                    *slot = at;
                }
            }
        }
        self.end_winner = None;
        self.sidebar_end = None;
        if let Some(end) = saved_value.as_ref().and_then(|value| value.get("end")) {
            self.restore_end(end);
        }
        let in_round = matches!(self.game.status(), GameStatus::Playing | GameStatus::Postgame);
        if in_round && self.options.lobby_mode {
            // The players are in the game's worlds, so its end or reset takes them back to the lobby.
            self.world.restore_running();
        }
        self.await_rejoin = in_round;
        Ok(())
    }

    /// The end of a restored Postgame, as `announce_end` left it: the winner for the end screen of a player who joins,
    /// and the end as the sidebar shows it.
    fn restore_end(&mut self, end: &Value) {
        let winner = end.get("winner").and_then(Value::as_str).map(str::to_string);
        let key = end.pointer("/reason/key").and_then(Value::as_str).unwrap_or_default();
        let name = end.pointer("/reason/args/0").and_then(Value::as_str).unwrap_or_default();
        let reason = [
            texts::bingo_reason(),
            texts::out_of_time(),
            texts::stalemate_reason(),
            texts::lockout_reason(),
            texts::soft_locked_reason(),
            texts::game_over_reason(),
            texts::stopped_reason(name),
        ]
        .into_iter()
        .find(|line| line.key == key)
        .unwrap_or_else(texts::game_over_reason);
        // Nobody is online yet: a one-player team's name comes from the history the end wrote.
        let roster: Vec<Player> = self.history.last().map_or_else(Vec::new, |entry| {
            entry.players.iter().map(|player| Player { uuid: player.uuid, name: player.name.clone() }).collect()
        });
        let teams = self.sidebar_teams(&roster);
        let first_win = self.rules.end_when == EndWhen::FirstWin;
        let message = super::sidebar::end_message(&teams, winner.as_deref(), first_win);
        self.sidebar_end = Some(super::sidebar::End { reason, message });
        self.forfeit = end.get("forfeit").and_then(Value::as_bool).unwrap_or(false);
        self.end_winner = Some(winner);
    }

    /// Writes the game to `game-state.json`, if it is Playing or Postgame. Other phases write nothing.
    fn save_playing(&self, host: &mut dyn ServerHost) {
        if matches!(self.game.status(), GameStatus::Playing | GameStatus::Postgame) {
            host.write_file(GAME_STATE_FILE, &self.snapshot_json());
        }
    }

    /// Writes `options.json`: the round rules and the time limit. What a resume overrode for the round is written as it
    /// was, so the override ends with the round.
    fn save_options(&self, host: &mut dyn ServerHost) {
        let mut rules = self.rules.clone();
        if let Some((end_when, win_condition)) = self.resume_saved {
            rules.end_when = end_when;
            rules.win_condition = win_condition;
        }
        if let Some(behaviour) = self.resume_stalemate {
            rules.stalemate = behaviour;
        }
        let mut text = store::options_to_json(&rules);
        // The limit the lobby will have: the one a reset puts back, else the one in force. "Off" is written too where
        // the config has a limit of its own, so a restart does not bring that one back.
        let limit = self.time_limit_restore.unwrap_or_else(|| self.game.time_limit_secs());
        if limit.is_some() || self.options.game.time_limit_secs.is_some() {
            let mut value: Value = serde_json::from_str(&text).expect("round options are JSON");
            value[TIME_LIMIT_KEY] = json!(limit);
            text = serde_json::to_string_pretty(&value).expect("a JSON value always serializes");
        }
        host.write_file(OPTIONS_FILE, &text);
    }

    /// The server is stopping: the game in progress is saved with its timer as it is now.
    pub fn on_server_stopping(&mut self, host: &mut dyn ServerHost) {
        if self.loaded {
            self.save_playing(host);
        }
    }

    /// Empties `game-state.json`: the round is gone, so there is nothing to restore. An empty file is no game.
    fn clear_saved_game(host: &mut dyn ServerHost) {
        host.write_file(GAME_STATE_FILE, "");
    }

    /// Whether the player turned the lobby prompt off (`bingo prefs hide_lobby_prompt true`).
    pub fn hides_lobby_prompt(&self, player: u128) -> bool {
        self.settings.get(&player).is_some_and(|settings| settings.hide_lobby_prompt)
    }

    /// Whether a joining player gets the join hint: never in a lobby world (`LobbyModeController`), else as `join_hint::wanted`.
    pub fn wants_lobby_prompt(&self, player: u128, operator: bool) -> bool {
        !self.options.lobby_mode && super::join_hint::wanted(operator, self.hides_lobby_prompt(player))
    }

    /// A player joins. They get the game status. Before play they get the ready screen; during play they get the whole
    /// current game as it is now: the teams, their tiles, the open card and each team's score.
    pub fn on_join(&mut self, host: &mut dyn ServerHost, player: &Player) {
        self.ensure_loaded(host);
        self.await_rejoin = false;
        self.joined_at.insert(player.uuid, self.ticks);
        if self.game.status() != GameStatus::Starting {
            // A player who left while the countdown held them still comes back free.
            self.thaw_player(host, player);
        }
        if self.game.status() == GameStatus::Pregame && self.options.lobby_mode {
            // Before play the players wait in the lobby: a joiner goes there now, or as soon as the lobby is open.
            self.lobby_wanted.insert(player.uuid);
            self.gather_in_lobby(host);
            // PREGAME: everyone is in adventure mode (`PlayerController.updateGameMode`), so the lobby cannot be built in.
            host.command(&format!("gamemode adventure {}", player.name));
            // Leaving took their team here; the server's team list still has them on it.
            if !self.added_teams.is_empty() && self.teams.team_of(player.uuid).is_none() {
                host.command(&format!("team leave {}", player.name));
            }
        }
        send(host, player.uuid, self.game_status());
        // `GameMessageController`: the feed is sent to a player when their channel is registered, which a join is.
        self.feed.request_resend(player.uuid);
        match self.game.status() {
            GameStatus::Pregame => self.send_ready_updates(host),
            GameStatus::Playing => {
                self.rejoin_round(host, player);
                self.send_round(host, player.uuid);
            }
            GameStatus::Postgame => {
                self.postgame_mode(host, player.uuid, &player.name);
                self.send_round(host, player.uuid);
                self.send_game_over(host, player.uuid, true);
                self.send_vote_updates(host);
            }
            // Outside Lobby Mode nobody is held or made to watch.
            GameStatus::Starting if !self.options.lobby_mode => {}
            GameStatus::Starting => {
                if self.teams.team_of(player.uuid).is_some() {
                    let waited = (self.game.snapshot().countdown_ticks / 20) as i32;
                    self.freeze_player(host, player, self.game.start_span_secs() - waited + 1);
                } else {
                    host.command(&format!("gamemode spectator {}", player.name));
                }
            }
        }
    }

    /// A player leaves. Their ready flag goes. Their team stays in every phase, as the original's (`TeamController`
    /// only looks at online players), so a player who comes back is on it again. After the game, the vote may now be
    /// complete without them.
    pub fn on_leave(&mut self, host: &mut dyn ServerHost, player: u128) {
        self.hud.remove(&player);
        self.lobby_cards.remove(&player);
        self.joined_at.remove(&player);
        self.lobby_wanted.remove(&player);
        self.ready.remove(player);
        self.save_playing(host);
        match self.game.status() {
            GameStatus::Pregame => self.send_ready_updates(host),
            // A server that stops tells of its players while they are still listed: nothing is decided then.
            GameStatus::Postgame if !host.players().iter().any(|online| online.uuid == player) => {
                // The countdown may be over with them gone.
                if !self.votes.is_empty() && self.run_due_vote(host).is_none() {
                    self.send_vote_updates(host);
                }
            }
            _ => {}
        }
    }

    /// The lobby gate, Pregame only: sends the players `world_reset::gate_targets` picks to the lobby, the ones who joined
    /// and were not moved yet, and outside a start anyone in a vanilla level. A move the engine refuses is tried again on
    /// the next tick (the player stays remembered).
    fn gather_in_lobby(&mut self, host: &mut dyn ServerHost) {
        if !self.options.lobby_mode {
            return;
        }
        let starting = self.starting();
        let Some(port) = host.world_port() else {
            return;
        };
        if !port.lobby_is_open() {
            return;
        }
        let in_vanilla = port.vanilla_players();
        for uuid in world_reset::gate_targets(&self.lobby_wanted, &in_vanilla, starting) {
            if port.teleport_to_lobby(uuid) {
                self.lobby_wanted.remove(&uuid);
            }
        }
    }

    /// The players go back to the lobby: a game is reset, ended by a command, or the vote sends it back. Idempotent: the
    /// lobby flow does nothing when no start or game is running.
    fn send_to_lobby(&mut self, host: &mut dyn ServerHost) {
        if !self.options.lobby_mode {
            return;
        }
        if let Some(port) = host.world_port() {
            self.world.return_to_lobby(port);
        }
    }

    /// A player's inventory, as a map from item id to count. Only during play, and only for a player on a team: squares
    /// found now are scored for their team and announced. A team that completes a line wins and ends the game.
    pub fn on_inventory(&mut self, host: &mut dyn ServerHost, player: u128, held: &HashMap<String, u32>) {
        // Kept whatever the phase: the objective squares read it once play begins.
        self.held.insert(player, held.clone());
        self.reported.insert(player);
        self.maps.note_inventory(player, held.get(FILLED_MAP).is_some_and(|&count| count > 0));
        if self.game.status() != GameStatus::Playing {
            return;
        }
        let Some(team) = self.teams.team_of(player) else { return };
        // Only a player on a team scores; the save after the finds covers the squares and the goals reached.
        let team = team.to_string();
        self.score_team(host, Some(player), &team);
    }

    /// Scores a team's card from what its members hold (`ItemObjectiveManager.tick` reads every player of the team, an
    /// offline one from their saved inventory: here from the last report). `reporter` is the member whose change asked
    /// for it, `None` on the poll. A team that has finished keeps its score (`ScoredItemCheck.updateScores` skips it).
    fn score_team(&mut self, host: &mut dyn ServerHost, reporter: Option<u128>, team: &str) {
        if self.is_frozen(team) {
            return;
        }
        let index = self.card_index_of(team);
        if self.card_objectives(index).is_some() {
            self.apply_objectives(host, reporter, team);
            return;
        }
        let team = team.to_string();
        let members = self.teams.members(&team);
        let mut held = self.team_held(&members);
        let standing = self.standing(&team);
        let (gained, lost) = {
            let Some(card) = self.cards.get(index) else { return };
            let progress = self.progress.entry(team.clone()).or_default();
            if self.rules.mode.inventory() {
                // A square found by a member whose inventory is unknown (a restored game) stays until they report.
                for &square in &progress.found {
                    let unknown = self.captures.finder(&team, square).is_some_and(|by| !self.reported.contains(&by));
                    if let Some(entry) = card.squares.get(square).filter(|_| unknown) {
                        held.entry(entry.item.clone()).or_insert(1);
                    }
                }
            }
            scoring::score_inventory_mode(card, progress, &held, self.rules.mode)
        };
        let newly_seen = self.record_seen(&team, &held);
        let gained = if self.rules.mode.lockout() {
            let Some(owners) = self.owners.get_mut(index) else { return };
            release_lockout(owners, &team, &lost);
            let claimed = scoring::claim_lockout(owners, &team, &gained);
            if let Some(progress) = self.progress.get_mut(&team) {
                progress.found.retain(|square| !gained.contains(square) || claimed.contains(square));
            }
            claimed
        } else {
            gained
        };
        let Some(card) = self.cards.get(index) else { return };
        let items: Vec<(usize, String)> = gained.iter().map(|&square| (square, card.squares[square].item.clone())).collect();
        let lost_items: Vec<String> =
            lost.iter().filter_map(|&square| card.squares.get(square)).map(|square| square.item.clone()).collect();
        self.captures.lost(&team, &lost);
        self.flashes.note_scored(&team, &gained, self.ticks);
        if items.is_empty() && lost.is_empty() {
            if newly_seen && self.rules.hidden_consume.hidden_items {
                self.send_tiles_after_find(host, &team);
                self.save_playing(host);
            }
            return;
        }

        // The finder of a square is the reporter when they hold its item, else the first member who does.
        let holds = |held: &HashMap<u128, HashMap<String, u32>>, member: u128, item: &str| {
            held.get(&member).and_then(|items| items.get(item)).copied().unwrap_or(0) >= 1
        };
        let mut finds: Vec<(u128, String)> = Vec::new();
        for (square, item) in items {
            let by = reporter
                .filter(|&by| holds(&self.held, by, &item))
                .or_else(|| members.iter().copied().find(|&member| holds(&self.held, member, &item)))
                .or(reporter)
                .or_else(|| members.first().copied());
            let Some(by) = by else { continue };
            self.captures.gained(&team, by, &[square]);
            finds.push((by, item));
        }
        for (by, item) in &finds {
            let held = self.held.get(by).cloned().unwrap_or_default();
            let name = player_name(host, *by);
            self.queue_consume(host, &name, &held, std::slice::from_ref(item));
        }
        self.send_tiles_after_find(host, &team);
        if !finds.is_empty() {
            self.send_score_to_all(host, &team);
        }
        for (by, item) in finds {
            let finder = texts::team_symbol_name(&team, &player_name(host, by), self.teams.members(&team).len());
            let shown = self.scoring_line(texts::item_captured(&finder, short_name(&item), host.item_name_key(&item)), &team, 0);
            let hidden = self.scoring_line(texts::hidden_item_captured(&finder), &team, 0);
            let picture = (feed::item_image(&item, &|name: &str| host.item_numeric_id(name)), Vec::new());
            self.feed_item(host, &team, false, picture, &shown, &hidden);
        }
        let lost_any = !lost.is_empty();
        self.send_lost(host, &team, lost.len());
        for item in lost_items {
            let shown = self.scoring_line(texts::item_lost(team_name(&team), short_name(&item), host.item_name_key(&item)), &team, 0);
            let hidden = self.scoring_line(texts::hidden_item_lost(team_name(&team)), &team, 0);
            let picture = (feed::item_image(&item, &|name: &str| host.item_numeric_id(name)), Vec::new());
            self.feed_item(host, &team, true, picture, &shown, &hidden);
        }
        self.announce_lines(host, &team, &standing);
        self.check_goals(host);
        self.announce_leader(host, &standing);
        self.save_playing(host);
        if lost_any && self.rules.mode == Mode::LockoutInventory {
            self.rescore_others(host, &team);
        }
    }

    /// Lockout with inventory mode: a square its owner let go belongs to whoever else holds it, so the other teams'
    /// players are scored again from what they hold (the original gives it to the oldest hold among them).
    fn rescore_others(&mut self, host: &mut dyn ServerHost, team: &str) {
        let others: Vec<(u128, HashMap<String, u32>)> = host
            .players()
            .iter()
            .filter(|player| self.teams.team_of(player.uuid).is_some_and(|own| own != team))
            .filter_map(|player| self.held.get(&player.uuid).map(|held| (player.uuid, held.clone())))
            .collect();
        for (player, held) in others {
            if self.game.status() != GameStatus::Playing {
                break;
            }
            self.on_inventory(host, player, &held);
        }
    }

    /// Whether the team has finished, so its squares no longer change.
    fn is_frozen(&self, team: &str) -> bool {
        self.reached.iter().any(|key| key == team) && !self.thawed.iter().any(|key| key == team)
    }

    /// What the members hold between them: for each item the most any one of them holds.
    fn team_held(&self, members: &[u128]) -> HashMap<String, u32> {
        let mut held: HashMap<String, u32> = HashMap::new();
        for items in members.iter().filter_map(|member| self.held.get(member)) {
            for (item, &count) in items {
                let most = held.entry(item.clone()).or_insert(0);
                *most = (*most).max(count);
            }
        }
        held
    }

    /// `card_completed` to the online members of each team of `completed` (`ScoreUpdateService.sendCardCompleted`),
    /// sent only while the game goes on.
    fn send_card_completed(&mut self, host: &mut dyn ServerHost, completed: &[(String, bool)], by_stalemate: &[String]) {
        if self.game.status() != GameStatus::Playing {
            return;
        }
        for (team, _) in completed.iter().filter(|(_, is_winner)| *is_winner) {
            // `GameMessageService` keeps a won card for the feed, with the stalemate's wording when a stalemate won it.
            let line = if by_stalemate.contains(team) {
                texts::completed_card_by_stalemate(team_name(team))
            } else {
                texts::completed_card_message(team_name(team))
            };
            self.feed_push(host, feed::Draft::team_line(Kind::Card, team, line));
        }
        for player in host.players() {
            let own = self.teams.team_of(player.uuid);
            for (_, is_winner) in completed.iter().filter(|(team, _)| own == Some(team.as_str())) {
                send(host, player.uuid, wire::card_completed(*is_winner));
            }
        }
    }

    /// A scoring line with the game clock in front, and `team`'s colour on its name, argument `name`, as
    /// `GameMessageService` writes it (`formatWithTime`, and the team's text colour).
    fn scoring_line(&self, line: texts::Line, team: &str, name: usize) -> texts::Line {
        let line = line.timed(self.game.elapsed_ms());
        match texts::team_color(team) {
            Some(color) => line.with_arg_color(name, &color),
            None => line,
        }
    }

    /// `GameMessageService.addGameMessage` for a scored item: kept for the feed and sent to the players who see it.
    fn feed_item(&mut self, host: &mut dyn ServerHost, team: &str, lost: bool, picture: (CardTileImage, Vec<CardTileImage>), shown: &Line, hidden: &Line) {
        self.feed_push(host, feed::Draft::item(team, lost, shown.clone(), hidden.clone(), picture));
    }

    /// Keeps a message made now and sends it to each player it is for, as `addGameMessage` does.
    fn feed_push(&mut self, host: &mut dyn ServerHost, draft: feed::Draft) {
        let at = self.elapsed_ms_u64();
        let entry = self.feed.push(at, draft);
        let viewers: Vec<(u128, Viewer)> =
            host.players().iter().map(|player| (player.uuid, self.feed_viewer(player.uuid, &entry))).collect();
        for (player, viewer) in viewers.iter().filter(|(_, viewer)| viewer.enabled) {
            let (path, payload) = feed::payload(&entry, *viewer, false);
            host.send(*player, path, payload);
        }
        // A client without the mod's HUD has no feed: it gets the line in the chat (`sendMessagePacket`). An item everyone
        // sees is one broadcast when nobody has the HUD.
        let plain = Viewer { enabled: true, hidden: false };
        let is_item = matches!(entry.kind, Kind::Item { .. });
        if is_item && viewers.iter().all(|(player, viewer)| *viewer == plain && !self.has_card_hud(*player)) {
            host.broadcast_line(&entry.chat_line(plain));
            return;
        }
        for (player, viewer) in viewers.iter().filter(|(player, viewer)| viewer.enabled && !self.has_card_hud(*player)) {
            host.tell_line(*player, &entry.chat_line(*viewer));
        }
    }

    /// Whether a player gets a message of the feed, and whether an item is hidden from them (`GameMessageService.isEnabled`,
    /// `createItemScoredMessage`): the item and line rules of the chat, and a player on another team does not see a
    /// hidden item's name.
    fn feed_viewer(&self, player: u128, entry: &feed::Entry) -> Viewer {
        let on_team_or_spectator = self.teams.team_of(player).map_or(true, |own| own == entry.team);
        let wants = |pick: fn(&PlayerSettings) -> bool| self.settings.get(&player).map_or(true, pick);
        match entry.kind {
            Kind::Item { .. } => Viewer {
                enabled: (SHOW_COMPLETED_ITEMS || on_team_or_spectator) && wants(|s| s.item_messages),
                hidden: self.rules.hidden_consume.hidden_items && !on_team_or_spectator && self.game.status() != GameStatus::Postgame,
            },
            Kind::Line => Viewer { enabled: (SHOW_COMPLETED_LINES || on_team_or_spectator) && wants(|s| s.score_messages), hidden: false },
            Kind::Card => Viewer { enabled: wants(|s| s.score_messages), hidden: false },
            Kind::Leading => Viewer { enabled: SHOW_LEADING_TEAM && wants(|s| s.leading_messages), hidden: false },
        }
    }

    /// Sends the feed to the players who asked for it on the last tick (`scheduleResendMessages`).
    fn flush_feed(&mut self, host: &mut dyn ServerHost) {
        for player in self.feed.take_pending() {
            for entry in self.feed.entries() {
                let viewer = self.feed_viewer(player, entry);
                if viewer.enabled {
                    let (path, payload) = feed::payload(entry, viewer, true);
                    host.send(player, path, payload);
                }
            }
        }
    }

    /// `GameMessageController`: before play the feed is cleared for everyone, and after the game it is sent again.
    fn feed_status_changed(&mut self, host: &mut dyn ServerHost, status: GameStatus) {
        match status {
            GameStatus::Pregame => {
                self.feed.clear();
                send_all(host, feed::clear());
            }
            GameStatus::Postgame => {
                for player in host.players() {
                    self.feed.request_resend(player.uuid);
                }
            }
            _ => {}
        }
    }

    /// The team's score and the round's leader, read before its progress changes.
    fn standing(&self, team: &str) -> Standing {
        Standing { score: self.score(team), leader: self.leader() }
    }

    /// The leading team of the round (`ScoreService.getLeading`), or `None` when the top is tied.
    fn leader(&self) -> Option<String> {
        let rounds = self.rounds_view();
        leading_team(&rounds, self.rules.goal, false).map(|index| rounds[index].key.clone())
    }

    /// After a team's progress changed, before the goals are checked: the team's score is stamped as changed now if it
    /// differs, and a team that scored lines (on a lines goal) is announced to the players who want it, with its total
    /// lines (`ScoredItemCheck.updateScores`, `sendLineCaptured`).
    fn announce_lines(&mut self, host: &mut dyn ServerHost, team: &str, before: &Standing) {
        let after = self.score(team);
        if after != before.score {
            self.score_updated.insert(team.to_string(), self.ticks);
        }
        if !matches!(self.rules.goal, Goal::Lines(_)) || after.lines <= before.score.lines {
            return;
        }
        let lines = texts::count_text(after.lines as u32, "line", "lines");
        let line = self.scoring_line(texts::scored_line(team_name(team), &lines).colored("yellow"), team, 0);
        self.feed_push(host, feed::Draft::team_line(Kind::Line, team, line));
    }

    /// The team a tie is announced for: the leader when ties are allowed (`getLeading(allowTies = true)`), then among the
    /// teams that tie with it the one whose score changed last (`maxByOrNull`, so the first of equals).
    fn tied_team(&self, rounds: &[TeamRound]) -> Option<String> {
        let goal = self.rules.goal;
        let top = leading_team(rounds, goal, true)?;
        let updated = |index: usize| self.score_updated.get(&rounds[index].key).copied().unwrap_or(0);
        let mut best: Option<usize> = None;
        for (index, round) in rounds.iter().enumerate() {
            if compare_teams(goal, round, &rounds[top]) != std::cmp::Ordering::Equal {
                continue;
            }
            match best {
                Some(current) if updated(index) <= updated(current) => {}
                _ => best = Some(index),
            }
        }
        best.map(|index| rounds[index].key.clone())
    }

    /// After the goals are checked: when the leading team changed while the game still runs, the new leader (or the tie)
    /// is announced to the players who keep `leadingMessages` on. Nothing with a single team, and nothing when the change
    /// ended the game, as `postTickCards` returns before the leader is checked (`sendTeamLeading`, `sendTeamTied`).
    fn announce_leader(&mut self, host: &mut dyn ServerHost, before: &Standing) {
        if self.game.status() != GameStatus::Playing || !SHOW_LEADING_TEAM || self.round_teams().len() < 2 {
            return;
        }
        let leader = self.leader();
        if leader == before.leader {
            return;
        }
        let rounds = self.rounds_view();
        let (team, tied) = match leader {
            Some(team) => (team, false),
            None => match self.tied_team(&rounds) {
                Some(team) => (team, true),
                None => return,
            },
        };
        let score = texts::leading_score(self.score(&team), matches!(self.rules.goal, Goal::Lines(_)));
        let line = texts::leading_team(team_name(&team), &score, tied, SHOW_COMPLETED_ITEMS);
        self.feed_push(host, feed::Draft::team_line(Kind::Leading, &team, line));
    }

    /// Notes the teams that have reached the goal, and ends the game when the end condition holds. In a one-card round
    /// (`Cards(1)`, `ReplaceGoals`) the first team to reach the goal is the winner. A multi-card round goes to
    /// `check_cards`. Either way the stalemate is checked after the goals (`close_cards`). A `ReplaceGoals` round
    /// replaces the goals scored first, so the goal is read from the total score.
    fn check_goals(&mut self, host: &mut dyn ServerHost) {
        if self.is_multi() {
            return self.check_cards(host);
        }
        if self.rules.win_condition == WinCondition::ReplaceGoals {
            self.replace_scored_goals(host);
        }
        let keys: Vec<String> = self.round_teams().into_iter().map(str::to_string).collect();
        let at = self.elapsed_ms_u64();
        let mut newly = Vec::new();
        for key in &keys {
            let done = self.goal_met(key);
            if done && !self.reached.contains(key) {
                self.reached.push(key.clone());
                self.finished.insert(key.clone(), at);
                self.completions.entry(key.clone()).or_default().push((0, true));
                newly.push(key.clone());
            } else if !done && !self.auto_wins.iter().any(|(team, _)| team == key) {
                self.reached.retain(|reached| reached != key);
                self.finished.remove(key);
                if let Some(list) = self.completions.get_mut(key) {
                    list.retain(|&(card, won)| !(card == 0 && won));
                }
            }
        }
        let ends = scoring::game_should_end(self.rules.end_when, self.reached.len(), keys.len());
        if !ends {
            self.announce_finished(host, &newly);
            let completed: Vec<(String, bool)> = newly.iter().map(|team| (team.clone(), true)).collect();
            self.send_card_completed(host, &completed, &[]);
            self.reveal_finished(host, &newly);
        }
        if ends {
            self.end_game(host, self.reached.first().cloned());
            return;
        }
        let rounds = self.rounds_view();
        self.close_cards(host, rounds, Vec::new(), false);
    }

    /// The players of the teams that reached the goal while the game goes on get the wait line; the operators among them
    /// also get the end rule and the end command (`ScoredItemCheck.postTickCards`).
    fn announce_finished(&self, host: &mut dyn ServerHost, teams: &[String]) {
        if teams.is_empty() {
            return;
        }
        let wait = texts::not_ending_complete();
        let operator = texts::not_ending_operator(&texts::end_when_name(self.rules.end_when), "/bingo end");
        for player in host.players() {
            let finished = self.teams.team_of(player.uuid).is_some_and(|own| teams.iter().any(|team| team == own));
            if !finished {
                continue;
            }
            // A team that has finished views every card (`TeamWinnerEvent` resends them).
            self.send_card_views(host, player.uuid);
            host.tell_spans(player.uuid, std::slice::from_ref(&wait));
            if host.is_operator(player.uuid) {
                host.tell_spans(player.uuid, std::slice::from_ref(&operator));
            }
        }
    }

    /// A team that has finished views every card (`CardViewService.isViewingSpectatorCards`), its own with nothing hidden.
    fn reveal_finished(&self, host: &mut dyn ServerHost, teams: &[String]) {
        // Whoever already watches the finished card gets it again, unhidden.
        for team in teams {
            self.send_tiles_after_find(host, team);
        }
        for player in host.players() {
            if self.teams.team_of(player.uuid).is_some_and(|own| teams.iter().any(|team| team == own)) {
                self.send_card_views(host, player.uuid);
            }
        }
    }

    /// The goal part of a multi-card round. On each card, the first team that plays it and has reached the goal
    /// completes it; then the rest that reached it do, as far as the end rule lets them (`finish_card_on_goal`). A
    /// card completed within 3 ticks of being made ends the game with an error, which forfeits it.
    fn check_cards(&mut self, host: &mut dyn ServerHost) {
        let rules = self.round_rules();
        let at = self.elapsed_ms_u64();
        let mut rounds = self.rounds_view();
        let mut notices = Vec::new();
        let mut immediate = false;
        'cards: for index in 0..self.cards.len() {
            let card_ticks = self.card_ticks(index);
            while let Some(finish) = finish_card_on_goal(&mut rounds, &rules, index, card_ticks, Some(index + 1), at) {
                let outcomes = std::iter::once(finish.outcome).chain(finish.skipped.iter().map(|(_, outcome)| *outcome));
                if outcomes.clone().any(|outcome| outcome == CompletionOutcome::ImmediateEnd) {
                    immediate = true;
                    break 'cards;
                }
                notices.push(completion_notice(&rounds[finish.winner], &rules));
            }
        }
        self.close_cards(host, rounds, notices, immediate);
    }

    /// What follows the goals of a score event, for both kinds of round. Each card's stalemate is checked and its
    /// behaviour carried out (`stalemate_action`). The teams with no card get one (`settle_pending`). The rounds are
    /// written back, and the teams whose card changed are sent theirs. Then the chat lines go out, and the round ends
    /// on a stalemate, on an immediate end, or when its end rule holds.
    fn close_cards(&mut self, host: &mut dyn ServerHost, mut rounds: Vec<TeamRound>, mut notices: Vec<String>, mut immediate: bool) {
        let rules = self.round_rules();
        let now = self.card_clock();
        let at = self.elapsed_ms_u64();
        let behaviour = self.rules.stalemate;
        let mut stalemate_end = None;
        // The teams a stalemate rerolled, and the teams that won a card by one: told once the cards are dealt.
        let mut rerolled: Vec<String> = Vec::new();
        let mut won_by_stalemate: Vec<String> = Vec::new();
        if !immediate {
            for index in 0..self.cards.len() {
                let owners = self.owners.get(index).cloned().unwrap_or_default();
                let reason = stalemate_reason(&self.cards[index], index, &rounds, &owners, &rules, true);
                match stalemate_action(reason.as_ref(), behaviour) {
                    StalemateAction::Nothing => {}
                    StalemateAction::WinCard { team, reason } => {
                        if let Some(i) = rounds.iter().position(|round| round.key == team) {
                            let by_stalemate = matches!(reason, StalemateReason::WinByStalemate(_));
                            self.auto_wins.push((team.clone(), by_stalemate));
                            let score = team_score(rules.goal, &rounds[i].progress, rounds[i].count_cards());
                            let completion = Completion {
                                card_index: index,
                                is_winner: true,
                                stalemate: Some(reason),
                                completed_at: at,
                                score,
                            };
                            let outcome = complete_card(&mut rounds[i], &rules, self.card_ticks(index), Some(index + 1), completion);
                            immediate |= outcome == CompletionOutcome::ImmediateEnd;
                            if by_stalemate {
                                won_by_stalemate.push(team);
                            } else {
                                notices.push(completion_notice(&rounds[i], &rules));
                            }
                        }
                    }
                    StalemateAction::EndGame(cause) => {
                        stalemate_end = Some(cause);
                        break;
                    }
                    StalemateAction::RerollCard => {
                        let outcomes = reroll_card(&mut rounds, &rules, index, self.card_ticks(index), Some(index + 1), at);
                        immediate |= outcomes.iter().any(|(_, outcome)| *outcome == CompletionOutcome::ImmediateEnd);
                        rerolled.extend(outcomes.iter().map(|&(team, _)| rounds[team].key.clone()));
                    }
                }
            }
        }

        let pool = self.open_pool(&*host);
        settle_pending(&mut rounds, self.cards.len(), || self.make_card(now, &pool));
        // The cards completed by this event (a team whose count of completions grew).
        let completed: Vec<(String, bool)> = rounds
            .iter()
            .filter(|round| round.completed.len() > self.completions.get(&round.key).map_or(0, Vec::len))
            .filter_map(|round| round.completed.last().map(|done| (round.key.clone(), done.is_winner)))
            .collect();
        let reached_before = self.reached.len();
        let changed = self.apply_rounds(rounds);
        let newly_finished = self.reached.get(reached_before..).unwrap_or_default().to_vec();
        self.reveal_finished(host, &newly_finished);
        for team in &changed {
            self.send_new_card(host, team, false);
        }
        for line in &notices {
            host.broadcast(line);
        }
        if !rerolled.is_empty() {
            // `ScoredItemCheck`: the players of the rerolled teams are told, always naming the end game behaviour.
            let notice = line_span(&texts::not_ending_stalemate_new_card()).in_color("aqua");
            for player in host.players() {
                if self.teams.team_of(player.uuid).is_some_and(|own| rerolled.iter().any(|team| team == own)) {
                    host.tell_spans(player.uuid, std::slice::from_ref(&notice));
                }
            }
        }
        if let Some(cause) = stalemate_end {
            self.stalemate_ended = true;
            host.broadcast_line(&stalemate_text(cause));
            self.end_reason = Some(stalemate_end_reason(cause));
            self.end_game(host, None);
            return;
        }
        if immediate {
            self.forfeit = true;
            self.end_reason = Some(texts::game_over_reason());
            self.end_game(host, None);
            return;
        }
        let ends = if self.is_multi() {
            round_ends(self.rules.end_when, &self.rounds_view())
        } else {
            scoring::game_should_end(self.rules.end_when, self.reached.len(), self.round_teams().len())
        };
        if ends {
            self.end_game(host, self.reached.first().cloned());
            return;
        }
        self.send_card_completed(host, &completed, &won_by_stalemate);
    }

    /// Ends the game with `winner` (`None` for nobody), through the game's own end. The players stay where they are, on
    /// the end screen, until the game is reset or a command sends them back.
    fn end_game(&mut self, host: &mut dyn ServerHost, winner: Option<String>) {
        if let Ok(events) = self.game.end(winner) {
            self.dispatch(host, events);
        }
    }

    /// Every team's round as `multicard` takes it: the card it plays (or its finish), its completions and its progress.
    fn rounds_view(&self) -> Vec<TeamRound> {
        self.round_teams()
            .into_iter()
            .map(|key| {
                let state = match self.finished.get(key) {
                    Some(&completed_at) => CardState::Finished { completed_at },
                    None => CardState::Playing(self.card_index_of(key)),
                };
                let mut round = TeamRound::new(key, state);
                round.completed = self
                    .completions
                    .get(key)
                    .map(|list| {
                        list.iter()
                            .map(|&(card_index, is_winner)| CardCompletion {
                                card_index,
                                is_winner,
                                stalemate: None,
                                completed_at: 0,
                                score: TeamScore::default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                round.progress = self.progress.get(key).cloned().unwrap_or_default();
                round
            })
            .collect()
    }

    /// Writes the rounds back into the session. A team whose card changed starts it fresh: its seen squares go. Returns
    /// the teams whose card changed, so that they are sent it.
    fn apply_rounds(&mut self, rounds: Vec<TeamRound>) -> Vec<String> {
        let mut changed = Vec::new();
        for round in rounds {
            let key = round.key;
            match round.state {
                CardState::Playing(index) => {
                    if self.card_index_of(&key) != index {
                        self.seen.remove(&key);
                        changed.push(key.clone());
                    }
                    self.team_card.insert(key.clone(), index);
                }
                CardState::Finished { completed_at } => {
                    self.finished.insert(key.clone(), completed_at);
                    if !self.reached.contains(&key) {
                        self.reached.push(key.clone());
                    }
                }
                CardState::Pending(_) => {}
            }
            let completions = round.completed.iter().map(|done| (done.card_index, done.is_winner)).collect();
            self.completions.insert(key.clone(), completions);
            self.progress.insert(key, round.progress);
        }
        changed
    }

    /// The pool a card made during play draws from: without the advancements a player of the round already has, which
    /// could not be earned again (`listExcludedIds`, AdvancementObjectiveManager.kt).
    fn open_pool(&self, host: &dyn ServerHost) -> Pool {
        let mut pool = self.card_pool();
        let players: Vec<u128> = self.teams.teams().into_iter().flat_map(|team| self.teams.members(team)).collect();
        for (items, weights) in pool.tiers.iter_mut().zip(pool.weights.iter_mut()) {
            let open: Vec<bool> = items
                .iter()
                .map(|key| match objectives::objective_of_key(key) {
                    Some(objectives::Objective::Advancement { id, .. }) => {
                        !players.iter().any(|&player| host.has_advancement(player, &id))
                    }
                    _ => true,
                })
                .collect();
            let mut keep = open.iter();
            items.retain(|_| keep.next() == Some(&true));
            let mut keep = open.iter();
            weights.retain(|_| keep.next() == Some(&true));
        }
        pool
    }

    /// Makes the next card of the round, seeded with the round's seed plus 31 times its index. Returns its index.
    fn make_card(&mut self, now: u64, pool: &Pool) -> usize {
        let index = self.cards.len();
        let seed = self.seed.wrapping_add(31 * index as u64);
        self.cards.push(new_card(seed, pool, self.rules.tier_counts));
        self.owners.push(HashMap::new());
        self.objective_runtime.push(Runtime::default());
        self.card_started.push(now);
        index
    }

    /// A team's new card: each of its members gets the card reset and the tiles of the card the team now plays.
    fn send_new_card(&self, host: &mut dyn ServerHost, team: &str, notify: bool) {
        let online = host.players();
        for player in &online {
            if !self.viewed_teams(&online, player.uuid).iter().any(|&key| key == team) {
                continue;
            }
            send(host, player.uuid, wire::card_reset());
            if let Some(tiles) = self.tiles_for(&*host, team, notify) {
                send(host, player.uuid, tiles);
            }
        }
    }

    /// The elapsed playing time in milliseconds, as an unsigned count.
    fn elapsed_ms_u64(&self) -> u64 {
        self.game.elapsed_ms().max(0) as u64
    }

    /// The playing ticks so far: the clock the cards are timed by.
    fn card_clock(&self) -> u64 {
        self.elapsed_ms_u64() / MS_PER_TICK as u64
    }

    /// The index of the card a team plays (0 for a team with none yet).
    fn card_index_of(&self, team: &str) -> usize {
        self.team_card.get(team).copied().unwrap_or(0)
    }

    /// The card a team plays.
    fn card_of(&self, team: &str) -> Option<&Card> {
        self.cards.get(self.card_index_of(team))
    }

    /// A round whose win condition is more than one card, or endless. `ReplaceGoals` is a one-card round whose scored
    /// goals are replaced (`replace_scored_goals`).
    fn is_multi(&self) -> bool {
        !matches!(self.rules.win_condition, WinCondition::Cards(1) | WinCondition::ReplaceGoals)
    }

    fn round_rules(&self) -> Rules {
        Rules::new(&self.rules, self.rules.win_condition)
    }

    /// The ticks a card has been in play, for the rule that a card completed within 3 ticks ends the game. A one-card
    /// round has no such rule, so its cards get the largest count.
    fn card_ticks(&self, index: usize) -> u64 {
        if !self.is_multi() {
            return u64::MAX;
        }
        self.card_clock().saturating_sub(self.card_started.get(index).copied().unwrap_or(0))
    }

    /// A packet from a player on the channel `yet-another-minecraft-bingo:<path>`. Only the ready packets are handled,
    /// and only before play. A payload that does not decode is ignored. A client's settings packet is answered with the
    /// saved settings instead of taken (see `update_settings` below).
    pub fn on_packet(&mut self, host: &mut dyn ServerHost, player: u128, path: &str, data: &[u8]) {
        if path == "update_settings" {
            if decode(data, PlayerSettings::read).is_ok() {
                // The client sends this once its channels are registered, so it runs the card HUD. Its packet does not
                // replace the saved settings: a client sends the defaults on join, and the saved ones win. The server
                // answers with them (`update_settings`), which is how the client learns them. Only `prefs` changes them.
                // A player with none saved gets the defaults saved, as the original's `PlayerSettingsService` gives them.
                let new_hud = self.hud.insert(player);
                // The client answers a moment after it joins: after the game, one with the card HUD only watches.
                if new_hud && self.options.lobby_mode && self.game.status() == GameStatus::Postgame {
                    if let Some(found) = host.players().into_iter().find(|found| found.uuid == player) {
                        host.command(&format!("gamemode spectator {}", found.name));
                    }
                }
                // A client that registers again has no cards yet.
                self.lobby_cards.remove(&player);
                if !self.settings.contains_key(&player) {
                    self.settings.insert(player, PlayerSettings::default());
                    host.write_file(SETTINGS_FILE, &store::settings_to_json(&self.settings));
                }
                // The held book names the card HUD's keybind and the auto hide setting, so it is refreshed with this.
                self.refresh_book(host, player);
                send(host, player, wire::update_settings(&self.settings[&player]));
            }
            return;
        }
        let ready = match path {
            "set_ready" => decode(data, SetReadyPacket::read_v1),
            "set_ready_v2" => decode(data, SetReadyPacket::read_v2),
            _ => return,
        };
        let Ok(packet) = ready else { return };
        let ready = packet.is_ready;
        if self.game.status() == GameStatus::Postgame {
            // The option the button stands for; none (or one this server did not offer) is the pending one.
            let choice = ready.then(|| {
                packet.option_id.and_then(vote_for_id).unwrap_or_else(|| self.post.current(&self.votes, &self.vote_order))
            });
            if let Err(line) = self.set_postgame_vote(host, player, choice) {
                host.tell_line(player, &line);
            }
            return;
        }
        if self.game.status() != GameStatus::Pregame {
            return;
        }
        // `ReadyController.onPacket(readySetV2)`: the same rules as the command; only a refusal is told to the player.
        if let Err(line) = self.set_player_ready(host, player, ready) {
            host.tell_line(player, &line);
        }
    }

    /// The round options (`/bingo options`), for the lobby menu.
    pub fn rules(&self) -> &Options {
        &self.rules
    }

    /// The time limit in whole minutes, if one is set (`timelimit`), for the lobby panel's tile.
    pub fn time_limit_minutes(&self) -> Option<u32> {
        self.game.time_limit_secs().map(|secs| u32::try_from(secs / 60).unwrap_or(0))
    }

    /// Whether the player's client runs the card HUD: it sent its settings in this session, after it registered the mod's
    /// channels, and has not left since. The original's `supportsCardHud`. A client without the mod has no HUD, and so
    /// does a player whose settings were only saved by an earlier session.
    pub fn has_card_hud(&self, player: u128) -> bool {
        self.hud.contains(&player)
    }

    /// What the lobby panel's live tiles show: the rules, `players` online out of `max_players`, and the best time of
    /// these rules (the original's `getBestTime`, which asks for one-player rounds only when one player is on).
    pub fn panel_state(&self, players: usize, max_players: u32) -> super::lobby_scene::PanelState {
        let rules = &self.rules;
        super::lobby_scene::PanelState {
            auto_shuffle: rules.team_auto_shuffle,
            teams: rules.team_count,
            goal: rules.goal,
            replace_goals: rules.win_condition == WinCondition::ReplaceGoals,
            time_limit: self.time_limit_minutes(),
            difficulty: super::difficulty::PRESETS.iter().position(|(_, counts)| *counts == rules.tier_counts),
            mode: rules.mode,
            hidden_items: rules.hidden_consume.hidden_items,
            consume_items: rules.hidden_consume.consume_items,
            players,
            max_players,
            best_time_ms: stats::best_time(&self.history, &stats::rules_key(rules), players <= 1),
        }
    }

    /// The lobby stats panel's numbers of `uuid` from the history, the months counted from `now_ms`.
    pub fn lobby_stats(&self, uuid: u128, now_ms: i64) -> super::stats_panel::Summary {
        super::stats_panel::summary(&self.history, uuid, stats::year_month(now_ms))
    }

    /// Whether no game has started yet (`Pregame`): the only time the round options can change.
    pub fn is_pregame(&self) -> bool {
        self.game.status() == GameStatus::Pregame && !self.starting()
    }

    /// Whether the game has ended and waits for the players' votes: the only time a plain chat vote counts.
    pub fn is_postgame(&self) -> bool {
        self.game.status() == GameStatus::Postgame
    }

    /// Whether the players' actions are locked (`CountdownController.shouldPreventActions`): the lobby's start is loading
    /// (the worlds reset) or the countdown runs. Use, attack and interact are then cancelled for everyone. Never outside Lobby
    /// Mode.
    pub fn prevents_actions(&self) -> bool {
        self.options.lobby_mode && (self.game.status() == GameStatus::Starting || self.starting())
    }

    /// One server tick. Before play, the ready timer runs and starts the game when it ends. Otherwise the game moves
    /// on, and its events go to everyone.
    pub fn tick(&mut self, host: &mut dyn ServerHost) {
        self.flush_feed(host);
        self.tick_world(host);
        self.tick_game(host);
        self.tick_night_vision(host);
        self.tick_elytra(host);
    }

    /// The engine's `levels_reset` hook: the vanilla worlds are new, so the players go into the new overworld and the
    /// game begins. Ignored unless a start is waiting for the reset.
    pub fn levels_reset(&mut self, host: &mut dyn ServerHost) {
        if !self.options.lobby_mode {
            return;
        }
        if let Some(port) = host.world_port() {
            self.world.levels_reset_done(port);
        }
    }

    /// Whether the lobby flow is bringing the players out, resetting the worlds or taking the players to the new spawn for
    /// a start.
    fn starting(&self) -> bool {
        matches!(
            self.world.state(),
            world_reset::State::WaitingForPlayersOut { .. }
                | world_reset::State::Resetting
                | world_reset::State::AwaitingSpawn { .. }
        )
    }

    /// The lobby flow's part of a tick: a reset that does not come in time ends the start.
    fn tick_world(&mut self, host: &mut dyn ServerHost) {
        if !self.options.lobby_mode {
            return;
        }
        let outcome = match host.world_port() {
            Some(port) => self.world.tick(port),
            None => None,
        };
        if let Some(outcome) = outcome {
            self.world_outcome(host, outcome);
        }
    }

    /// What the lobby flow ended with: the game begins, or the start gave up and the players are in the lobby.
    fn world_outcome(&mut self, host: &mut dyn ServerHost, outcome: Outcome) {
        match outcome {
            Outcome::Started => {
                if let Err(error) = self.begin_game(host) {
                    host.warn(&error);
                }
            }
            Outcome::Failed(failure) => {
                host.warn(&format!("bingo: the game did not start: {failure:?}"));
                host.broadcast_line(&texts::start_failed(!self.world.lobby_missed()));
            }
        }
    }

    /// The game's part of a tick: the lobby, the game's own tick and its events.
    fn tick_game(&mut self, host: &mut dyn ServerHost) {
        self.ensure_loaded(host);
        self.learn_advancement_icons(host);
        // Hidden in the lobby and the countdown, back once the game is played (`GameRuleController`).
        let in_round = self.game.status() == GameStatus::Playing;
        if self.options.lobby_mode {
            self.lobby_messages.sync(host, in_round);
        } else if self.game.status() == GameStatus::Postgame {
            // `GameService.end`: outside Lobby Mode the ended game goes straight back to PREGAME (an ended game restored from
            // the save too). The players keep the end screen, and everything they have.
            let events = self.game.reset();
            self.dispatch(host, events);
        }
        self.ticks += 1;
        if std::mem::take(&mut self.score_held) && in_round {
            for team in self.teams.teams() {
                self.score_team(host, None, team);
            }
        }
        if self.game.status() != GameStatus::Pregame {
            // `resetWhenEveryoneDisconnects` (the original's `ResetOnLeaveController`): an ended game that nobody is in goes
            // back to the lobby after a few seconds. A game in progress is not reset: it stays as `game-state.json` has it
            // until its players come back, so a server stop with nobody online keeps the round.
            if self.game.status() == GameStatus::Postgame && host.players().is_empty() && !self.await_rejoin {
                self.empty_ticks += 1;
                if self.empty_ticks >= 100 {
                    self.empty_ticks = 0;
                    let events = self.game.reset();
                    self.dispatch(host, events);
                    return;
                }
            } else {
                self.empty_ticks = 0;
            }
        }
        if self.game.status() == GameStatus::Pregame {
            self.gather_in_lobby(host);
            if !self.starting() {
                self.tick_lobby(host);
            }
            self.tick_lobby_cards(host);
            self.tick_maps(host);
            return;
        }
        let events = self.game.tick();
        self.dispatch(host, events);
        if self.game.status() == GameStatus::Postgame {
            self.tick_postgame(host);
        }
        if self.game.status() == GameStatus::Playing && self.ticks % OBJECTIVE_POLL_TICKS == 0 {
            self.poll_objectives(host);
        }
        // The original sends the status on every update of a game in play; the times show whole seconds, so once a second.
        if self.game.status() == GameStatus::Playing && self.game.elapsed_ms() > 0 && self.game.elapsed_ms() % 1000 == 0 {
            send_all(host, self.game_status());
        }
        if self.game.status() == GameStatus::Playing && self.ticks % 10 == 0 {
            self.send_boss_bars(host);
        }
        if self.game.status() == GameStatus::Playing && self.ticks % SAVE_INTERVAL_TICKS == 0 {
            self.save_playing(host);
        }
        if self.game.status() != GameStatus::Pregame && self.flashes.ended_at(self.ticks, FLASH_TICKS) {
            // The flash is over: the tiles go out again without it (`updateCard` sees them change).
            self.send_tiles_after_find(host, "");
        }
        if self.game.status() == GameStatus::Starting {
            self.tick_lobby_cards(host);
        }
        self.tick_maps(host);
    }

    /// The card HUD before play (`BingoMapController` and `CardViewService.sendUpdatePackets`): a team player sees their
    /// team's card, a player on no team the preview card, both as the round will start them; with the preview card
    /// option off, nobody sees a card. Checked every 10 ticks and sent only when it changes (after a reset this also
    /// clears the last game's cards).
    fn tick_lobby_cards(&mut self, host: &mut dyn ServerHost) {
        if self.ticks % 10 != 0 {
            return;
        }
        let online = host.players();
        let viewers: Vec<u128> = online.iter().map(|player| player.uuid).filter(|&uuid| self.has_card_hud(uuid)).collect();
        if viewers.is_empty() {
            return;
        }
        let card = self.rules.preview_card.then(|| new_card(self.seed, &self.card_pool(), self.rules.tier_counts));
        for uuid in viewers {
            // `isViewingPreviewCard`: a player on no team sees the preview only in the lobby.
            let shown = card.as_ref().filter(|_| self.options.lobby_mode || self.teams.team_of(uuid).is_some());
            let packets = self.lobby_card_packets(&*host, &online, uuid, shown);
            let bytes: Vec<u8> = packets.iter().flat_map(|(_, payload)| payload.iter().copied()).collect();
            if self.lobby_cards.get(&uuid) == Some(&bytes) {
                continue;
            }
            self.lobby_cards.insert(uuid, bytes);
            for packet in packets {
                send(host, uuid, packet);
            }
        }
    }

    /// The `display_cards` and tiles of the one card a player sees before play (`card` is `None` with no preview card).
    fn lobby_card_packets(
        &self,
        host: &dyn ServerHost,
        online: &[Player],
        player: u128,
        card: Option<&Card>,
    ) -> Vec<(&'static str, Vec<u8>)> {
        let Some(card) = card else { return vec![display_packet(Vec::new())] };
        let team = self.teams.team_of(player);
        let preset = team.and_then(teams::preset);
        let key = team.map(str::to_string);
        let display = CardDisplay {
            team_color: preset.map(|preset| preset.color.to_string()),
            team_name: Some(preset.map_or_else(preview_title, |preset| card_title(preset.name))),
            players: online
                .iter()
                .filter(|candidate| team.is_some() && self.teams.team_of(candidate.uuid) == team)
                .map(|candidate| PlayerProfile { uuid: candidate.uuid, name: candidate.name.clone() })
                .collect(),
        };
        let mut packets = vec![display_packet(vec![(key.clone(), display)])];
        // Nobody has seen anything yet: with hidden items every square is hidden.
        let views = hidden_consume::tile_views(card, self.rules.hidden_consume, false, None, false);
        let item_id = |item: &str| host.item_numeric_id(item);
        let viewer = team.unwrap_or_default();
        let tiles = match objectives::card_squares(card) {
            Some(squares) => objectives::card_from_objectives(viewer, &squares, &[], &item_id, &objectives::Tags::new(), false).ok(),
            None => Some(wire::card_tiles_seen(viewer, card, &[], &views, &item_id, false)),
        };
        if let Some((path, payload)) = tiles {
            if let Ok(mut packet) = decode(&payload, CardTilesPacket::read) {
                packet.team_key = key;
                for (square, tile) in &mut packet.tiles {
                    if let Some(view) = views.get(*square as usize).filter(|view| view.hidden) {
                        *tile = hidden_tile(view.tier);
                    }
                }
                packets.push((path, encode(|w| packet.write(w).expect("update_card_tiles: a tile fails to write"))));
            }
        }
        packets
    }

    /// The night vision effect (`NightVisionController`), checked on every tick for each online player. A player who should
    /// have it and has not gets an infinite one; a player who has it and should not loses it. Who should: the player's
    /// setting is on, and then a team player while the round starts or plays with the option on, a spectator or a player
    /// on no team while it starts or plays, and everyone after the game.
    fn tick_night_vision(&mut self, host: &mut dyn ServerHost) {
        let status = self.game.status();
        for player in host.players() {
            let setting = self.settings.get(&player.uuid).map_or(true, |settings| settings.night_vision);
            let should = setting
                && match status {
                    GameStatus::Starting | GameStatus::Playing => {
                        if self.teams.team_of(player.uuid).is_some() {
                            self.rules.night_vision
                        } else {
                            NIGHT_VISION_IN_SPECTATOR && self.options.lobby_mode
                        }
                    }
                    GameStatus::Postgame => NIGHT_VISION_IN_POSTGAME && self.options.lobby_mode,
                    GameStatus::Pregame => false,
                };
            let given = self.night_vision.contains(&player.uuid);
            // The effect itself is read where the host can: a death or milk takes it, and the original gives it again
            // (`NightVisionController` checks `getEffects` every tick). Without the read, what we gave counts.
            let effect = host.effect_duration(player.uuid, "minecraft:night_vision");
            if should {
                let missing = effect.map_or(!given, |effect| effect.is_none());
                // A second try waits: the command runs after this tick, and fails while the player is dead.
                if missing && (!given || self.ticks % NIGHT_VISION_RETRY_TICKS == 0) {
                    host.command(&format!("effect give {} night_vision infinite 0 true", player.name));
                    self.night_vision.insert(player.uuid);
                }
            } else {
                // Only an infinite one is taken (a potion's is the player's own). Outside Lobby Mode an infinite one may be
                // the player's own too, so there only what the mod gave is taken.
                let ours = given || self.options.lobby_mode;
                if ours && effect.map_or(given, |effect| effect == Some(-1)) {
                    host.command(&format!("effect clear {} night_vision", player.name));
                }
                self.night_vision.remove(&player.uuid);
            }
        }
    }

    /// The players' map items for this tick (`map_items`): each player without the client's HUD holds the item their
    /// phase and team call for, and every map is repainted when its picture changed. The map ids are saved when new ones
    /// were made.
    fn tick_maps(&mut self, host: &mut dyn ServerHost) {
        let status = self.game.status();
        let wants: Vec<(u128, String, Option<Want>)> = host
            .players()
            .into_iter()
            .map(|player| {
                let team = self.teams.team_of(player.uuid);
                let won = team.is_some_and(|key| self.reached.iter().any(|reached| reached == key));
                let want = map_items::want_for_with(
                    status,
                    team,
                    self.teams.is_spectator(player.uuid),
                    // A player whose client runs our HUD needs no map.
                    self.has_card_hud(player.uuid),
                    won,
                    self.rules.preview_card,
                )
                .filter(|want| self.options.lobby_mode || *want != Want::Preview);
                (player.uuid, player.name, want)
            })
            .collect();
        let mut maps = std::mem::take(&mut self.maps);
        maps.tick(host, self.ticks, &wants, &|key| self.map_view(key));
        self.maps = maps;
        if let Some(text) = self.maps.take_ids_to_save() {
            host.write_file(MAP_IDS_FILE, &text);
        }
    }

    /// The card a map shows now, by its key (a team's key or [`PREVIEW_KEY`]). The team's own card while it is played
    /// (and after the game), with its squares as its team has them; the preview card otherwise, in the team's colour.
    /// Hidden squares show the hidden picture, as the viewer sees them (`hidden_consume::tile_views`).
    fn map_view(&self, key: &str) -> Option<CardView> {
        let playing = matches!(self.game.status(), GameStatus::Playing | GameStatus::Postgame) && !self.cards.is_empty();
        if key == PREVIEW_KEY {
            return Some(self.preview_view(None));
        }
        let color = teams::preset(key)?.color;
        if !playing {
            return Some(self.preview_view(Some(color)));
        }
        self.card_of(key)?;
        let views = self.views_for(Some(key));
        let none: &[usize] = &[];
        // No other team's stripes after the game (`teamKeys` is empty in POSTGAME).
        let postgame = self.game.status() == GameStatus::Postgame;
        let own: &[usize] = self.progress.get(key).map_or(none, |progress| progress.found.as_slice());
        let others = self.found_on(self.card_index_of(key));
        let squares: Vec<SquareState> = (0..CARD_SQUARES)
            .map(|index| SquareState {
                found: own.contains(&index),
                achieved_by: others
                    .iter()
                    .filter(|(other, found)| *other != key && found.contains(&index))
                    .filter_map(|(other, _)| teams::preset(other).map(|preset| preset.color.to_string()))
                    .collect(),
                flash_since: self.flashes.flash_since(key, index),
            })
            .collect();
        let mut view = map_items::card_view(Some(color), &views, &squares, self.rules.mode.lockout());
        self.dress_map(self.card_of(key)?, &mut view);
        if postgame {
            // The locks stay; the stripes are `teamKeys`.
            view.tiles.iter_mut().for_each(|tile| tile.achieved_by.clear());
        }
        Some(view)
    }

    /// The preview card as the lobby shows it: the card the round will play (same seed), with every square as a player
    /// on no team sees it.
    fn preview_view(&self, team: Option<&str>) -> CardView {
        let card = new_card(self.seed, &self.card_pool(), self.rules.tier_counts);
        let views = hidden_consume::tile_views(&card, self.rules.hidden_consume, false, None, false);
        let mut view = map_items::card_view(team, &views, &vec![SquareState::default(); CARD_SQUARES], false);
        self.dress_map(&card, &mut view);
        view
    }

    /// Runs a command typed by `player` (or the console, `None`) and returns the text to answer with. `line` is what
    /// follows the word `bingo`. Who may run a command is for the caller to check (see [`commands::requires_op`]).
    pub fn command(&mut self, host: &mut dyn ServerHost, player: Option<u128>, line: &str) -> String {
        self.ensure_loaded(host);
        match commands::parse(line) {
            Ok(command) => self.run(host, player, command),
            Err(error) => error,
        }
    }

    /// The command's reply as a translatable line, when its reply has one (the English is what [`Session::command`]
    /// returned). Taken once; the next command clears it.
    pub fn take_reply(&mut self) -> Option<Line> {
        self.reply.take()
    }

    /// The English reply of a command, which is also kept as a translatable line for [`Session::take_reply`].
    fn say(&mut self, line: Line) -> String {
        let text = line.render();
        self.reply = Some(line);
        text
    }

    /// Runs a command already parsed (by [`commands::parse`] or [`commands::chat_shortcut`]), as [`Session::command`]
    /// does after parsing. It does not load the saved files: a server tick does that before any call here.
    pub fn run(&mut self, host: &mut dyn ServerHost, player: Option<u128>, command: Command) -> String {
        self.reply = None;
        if !self.options.lobby_mode && super::lobby_mode::needs_lobby(&command) {
            return self.say(texts::needs_lobby_mode());
        }
        match command {
            Command::Help => format!("Usage: bingo {}", commands::usage()),
            Command::Status => self.status_text(),
            Command::Start { ignore_warnings } => match self.start_game(host, ignore_warnings, false) {
                Ok(()) => self.say(texts::start_success()),
                Err(error) => error,
            },
            Command::StartSpectators => match self.start_game(host, false, true) {
                Ok(()) => self.say(texts::start_success()),
                Err(error) => error,
            },
            Command::End => match self.game.end(None) {
                Ok(events) => {
                    self.forfeit = true;
                    let name = match player {
                        Some(uuid) => host.players().into_iter().find(|p| p.uuid == uuid).map(|p| p.name),
                        None => Some("RCON".to_owned()),
                    };
                    self.end_reason = Some(texts::stopped_reason(&name.unwrap_or_else(|| "[unknown]".to_owned())));
                    // The players stay where they are, as after any other end: only a reset takes them to the lobby.
                    self.dispatch(host, events);
                    self.say(texts::end_success())
                }
                Err(_) => "The game is not Playing.".to_string(),
            },
            Command::Reset => {
                // The reset goes back to Pregame through `reset_round`, which sends the players to the lobby.
                let events = self.game.reset();
                self.dispatch(host, events);
                self.say(texts::reset_success())
            }
            Command::Defaults => {
                // `resetToDefaults` copies every option, the time limit too.
                if self.is_pregame() {
                    self.game.set_time_limit(self.options.game.time_limit_secs);
                    self.save_options(host);
                    send_all(host, self.game_status());
                }
                self.set_rule(host, |rules| *rules = Options::default(), "rules")
            }
            Command::ShuffleTeams(count) => self.shuffle_teams(host, count),
            Command::Join(team) => self.join_team(host, player, &team),
            Command::JoinPlayer(team, name) => self.join_other(host, player, &team, &name),
            Command::Spectator => self.spectator_command(host, player),
            Command::Ready => self.toggle_ready(host, player),
            Command::ReadyCancel => self.cancel_ready(host),
            Command::TimeLimit(minutes) => self.set_time_limit(host, minutes),
            Command::Difficulty(counts) => self.set_rule(host, |rules| rules.tier_counts = counts, "difficulty"),
            Command::Reroll => self.reroll(host, player),
            Command::TeamCount(teams) => self.set_rule(host, |rules| rules.team_count = teams, "team count"),
            Command::Card => self.open_card(host, player),
            Command::Goal(goal) => self.set_rule(
                host,
                |rules| {
                    // `setGoal`: at most a full card, unless scored goals are replaced.
                    rules.goal = match goal {
                        _ if rules.win_condition == WinCondition::ReplaceGoals => goal,
                        Goal::Lines(n) => Goal::Lines(n.min(11)),
                        Goal::Items(n) => Goal::Items(n.min(CARD_SQUARES as u32)),
                        Goal::FullCard => Goal::FullCard,
                    };
                },
                "goal",
            ),
            Command::Mode(mode) => self.set_rule(
                host,
                |rules| {
                    rules.mode = mode;
                    // Inventory mode and consume items exclude each other: inventory mode turns consume items off.
                    if mode == Mode::Inventory {
                        rules.hidden_consume.consume_items = false;
                    }
                },
                "mode",
            ),
            Command::ModeOn(mode) => self.set_rule(
                host,
                |rules| {
                    rules.mode = rules.mode.toggled(mode, true);
                    if mode == Mode::Inventory {
                        rules.hidden_consume.consume_items = false;
                    }
                },
                "mode",
            ),
            Command::ModeOff(mode) => self.set_rule(
                host,
                |rules| rules.mode = rules.mode.toggled(mode, false),
                "mode",
            ),
            Command::CardMode(mode, on) => self.set_rule(
                host,
                |rules| {
                    rules.hidden_consume.set(mode, on);
                    // Turning consume items on leaves inventory mode, which it excludes.
                    if on && mode == CardMode::ConsumeItems {
                        rules.mode = rules.mode.toggled(Mode::Inventory, false);
                    }
                },
                "card mode",
            ),
            Command::CardModeToggle(mode) => {
                let flags = self.rules.hidden_consume;
                let on = match mode {
                    CardMode::HiddenItems => !flags.hidden_items,
                    CardMode::ConsumeItems => !flags.consume_items,
                };
                self.run(host, player, Command::CardMode(mode, on))
            }
            Command::EndWhen(end_when) => self.set_live_rule(host, |rules| rules.end_when = end_when, "end condition"),
            Command::Toggle(toggle @ (Toggle::Pvp | Toggle::KeepInventory | Toggle::Elytra | Toggle::NightVision), on) => {
                self.set_live_rule(host, |rules| rules.set_toggle(toggle, on), "setting")
            }
            Command::Toggle(toggle, on) => self.set_rule(host, |rules| rules.set_toggle(toggle, on), "setting"),
            Command::SpawnDistance(chunks) => self.set_live_rule(host, |rules| rules.spawn_distance = chunks, "spawn distance"),
            Command::PlayTo(win) => self.set_live_rule(host, |rules| rules.win_condition = win, "win condition"),
            Command::Stalemate(behaviour) => self.set_live_rule(host, |rules| rules.stalemate = behaviour, "stalemate behaviour"),
            Command::Options => self.options_text(),
            Command::Vote(choice) => match player {
                Some(player) => self.vote(host, player, choice),
                None => "Only a player can vote.".to_string(),
            },
            Command::Resume => self.resume(host),
            Command::Stats => self.stats(host, player),
            Command::StatsOf(name) => self.stats_of_player(host, &name),
            Command::Menu => "The menu opens in a player's game chat: type bingo menu in game.".to_string(),
            Command::Kit(command) => self.kit_command(host, command),
            Command::Book => self.book_command(host, player),
            Command::Prefs { setting, value } => self.prefs(host, player, setting, value),
            Command::Coords(message) => self.share_coords(host, player, message),
            Command::CoordsList => self.list_coords(host, player),
            Command::Lobby => self.lobby_command(host, player),
            Command::LobbyConfirm => self.lobby_confirm(host, player),
        }
    }

    /// `/bingo lobby` (`LobbyCommand.kt`): the warnings on a dedicated server that is not in Lobby Mode; in a lobby world,
    /// back to the lobby as `reset`, during and after a game.
    fn lobby_command(&mut self, host: &mut dyn ServerHost, player: Option<u128>) -> String {
        if !self.options.lobby_mode {
            if host.is_dedicated_server() {
                return self.lobby_prompt.warn(host, player);
            }
            return self.say(texts::needs_lobby_mode());
        }
        if matches!(self.game.status(), GameStatus::Playing | GameStatus::Postgame) {
            return self.run(host, player, Command::Reset);
        }
        String::new()
    }

    /// `/bingo lobby confirm`: with the warnings read in the last five minutes, Lobby Mode is turned on for this world and
    /// the server stops. This session stays as it is: the mode is the next start's.
    fn lobby_confirm(&mut self, host: &mut dyn ServerHost, player: Option<u128>) -> String {
        if self.options.lobby_mode || !host.is_dedicated_server() {
            return String::new();
        }
        if !self.lobby_prompt.accept(player, host.now_ms()) {
            return self.say(super::lobby_mode::must_run());
        }
        let line = if host.turn_on_lobby_mode() { texts::lobby_restarting() } else { texts::lobby_not_turned_on() };
        self.say(line)
    }

    /// The team a player may share coordinates for: on a team while the game is Playing or Postgame (the original's
    /// `requires` of `/coords`). `None` otherwise.
    fn coords_team(&self, uuid: u128) -> Option<&'static str> {
        matches!(self.game.status(), GameStatus::Playing | GameStatus::Postgame)
            .then(|| self.teams.team_of(uuid))
            .flatten()
    }

    /// `coords [message]` (the original's `CoordsCommand.storeCoordinates`): saves the player's block position and
    /// dimension in their team's list, and sends that text to the team as a team chat line.
    fn share_coords(&mut self, host: &mut dyn ServerHost, player: Option<u128>, message: Option<String>) -> String {
        let Some(uuid) = player else {
            return self.say(coords::only_player());
        };
        let Some(team) = self.coords_team(uuid) else {
            return self.say(coords::not_playing());
        };
        let Some((pos, dimension)) = host.player_block(uuid) else {
            return self.say(coords::no_position());
        };
        let entry = coords::Entry {
            player: player_name(host, uuid),
            pos,
            dimension: coords::dimension_name(&dimension),
            message,
            created_ms: host.now_ms(),
        };
        let text = coords::format_text(&entry);
        self.team_coords.entry(team.to_string()).or_default().push(entry);
        let players = host.players();
        let routed = self.team_chat_route(&players, uuid, &text);
        for recipient in routed.recipients {
            host.tell(recipient, &routed.line);
        }
        String::new()
    }

    /// `coords list` (the original's `CoordsCommand.listCoordinates`): the team's saved entries, one line each, to the
    /// player who asked.
    fn list_coords(&mut self, host: &mut dyn ServerHost, player: Option<u128>) -> String {
        let Some(uuid) = player else {
            return self.say(coords::only_player());
        };
        let Some(team) = self.coords_team(uuid) else {
            return self.say(coords::not_playing());
        };
        let now = host.now_ms();
        match self.team_coords.get(team).filter(|entries| !entries.is_empty()) {
            Some(entries) => {
                host.tell_line(uuid, &coords::title());
                for entry in entries {
                    let line = coords::entry_line(&entry.player, &coords::ago(entry.created_ms, now), &coords::format_text(entry));
                    host.tell_line(uuid, &line);
                }
            }
            None => host.tell_line(uuid, &coords::none_saved()),
        }
        String::new()
    }

    /// `bingo prefs <setting> [on|off]`: changes one of the player's settings, the value given or its opposite. As the
    /// original's `BingoPrefsCommand`, the change marks the tutorial as seen, is saved, and goes back to the client
    /// (`update_settings`), which keeps the client's copy the same as the saved one. A bossbar turned off is hidden at once.
    /// The held tutorial book is refreshed for the new values (`refresh_book`), as the original updates every held book.
    /// The scoreboard setting is the client's: the server sends it back, and the client leaves its sidebar out
    /// (`BingoClient::hides_layer`), since the sidebar is one for everyone (`sidebar`).
    fn prefs(&mut self, host: &mut dyn ServerHost, player: Option<u128>, setting: Setting, value: Option<bool>) -> String {
        let Some(uuid) = player else {
            return "Only a player can change the player settings.".to_string();
        };
        let mut settings = self.settings.get(&uuid).cloned().unwrap_or_default();
        let on = value.unwrap_or(!setting.get(&settings));
        setting.set(&mut settings, on);
        settings.seen_tutorial = true;
        self.settings.insert(uuid, settings.clone());
        host.write_file(SETTINGS_FILE, &store::settings_to_json(&self.settings));
        if setting == Setting::Bossbar && !on {
            self.hide_boss_bars_of(host, uuid);
        }
        send(host, uuid, wire::update_settings(&settings));
        self.refresh_book(host, uuid);
        prefs::changed_text(setting, on)
    }

    /// Replaces the contents of the tutorial book a player holds with one written for their settings now, in place, so
    /// the player keeps one book (as the original's `updateBookItem`). False when the player holds none, is not online,
    /// or the host cannot write it; the held book is then left as it was.
    fn refresh_book(&self, host: &mut dyn ServerHost, uuid: u128) -> bool {
        let Some(player) = host.players().into_iter().find(|p| p.uuid == uuid) else {
            return false;
        };
        if !host.held_tagged(uuid, infobook::HELD_TAG).is_some_and(|count| count > 0) {
            return false;
        }
        let snbt = infobook::item_snbt(&player.name, &self.book_pages(host, &player), self.rules.lobby_tutorial_book && self.options.lobby_mode);
        host.replace_held_tagged(uuid, infobook::HELD_TAG, &snbt)
    }

    /// Hides the boss bars shown to one player, and forgets them.
    fn hide_boss_bars_of(&mut self, host: &mut dyn ServerHost, player: u128) {
        let (hidden, kept): (BTreeSet<(u128, String)>, BTreeSet<(u128, String)>) =
            std::mem::take(&mut self.boss_bars).into_iter().partition(|(member, _)| *member == player);
        self.boss_bars = kept;
        for (member, id) in hidden {
            host.boss_bar(member, &id, "", 0.0, false);
        }
    }

    /// `bingo book`: the tutorial book for the player. Only when the lobby does not give it (`lobby_tutorial_book` off).
    fn book_command(&mut self, host: &mut dyn ServerHost, player: Option<u128>) -> String {
        if self.rules.lobby_tutorial_book && self.options.lobby_mode {
            return "bingo book is off: the lobby gives the tutorial book (lobby_tutorial_book is on).".to_string();
        }
        let Some(uuid) = player else {
            return "Only a player can get the book.".to_string();
        };
        let Some(player) = host.players().into_iter().find(|p| p.uuid == uuid) else {
            return "You are not on the server.".to_string();
        };
        // A player who holds the book has it updated, not a second one (the original's `giveBookItem`).
        if self.refresh_book(host, uuid) || self.give_book(host, &player, false) {
            "You got the bingo book.".to_string()
        } else {
            "The bingo book could not be given.".to_string()
        }
    }

    /// The pages of a player's tutorial book, written for their settings and operator rights.
    fn book_pages(&self, host: &dyn ServerHost, player: &Player) -> Vec<infobook::Part> {
        let settings = self.settings.get(&player.uuid).cloned().unwrap_or_default();
        let operator = host.is_operator(player.uuid);
        let hud = self.has_card_hud(player.uuid);
        infobook::pages_in(&infobook::PageView { settings: &settings, operator, hud }, self.options.lobby_mode)
    }

    /// Gives one player the tutorial book, its pages written for their settings and operator rights. False when the host
    /// could not give it.
    fn give_book(&self, host: &mut dyn ServerHost, player: &Player, keep: bool) -> bool {
        let pages = self.book_pages(host, player);
        let components = infobook::components(&player.name, &pages, keep);
        host.give_item(player.uuid, infobook::ITEM, &components)
    }

    /// The lobby's tutorial book (`lobby_tutorial_book`): each online player is given one once this session, the first
    /// time they are in the lobby. Nothing is given while the option is off.
    fn give_lobby_books(&mut self, host: &mut dyn ServerHost, players: &[Player]) {
        if !self.rules.lobby_tutorial_book {
            return;
        }
        for player in players {
            // A player who holds the book keeps it. Its text is refreshed once per session, the first time it is seen
            // (after a restart `books_given` is empty). A player who lost the book is given a new one (InfoBookController).
            match host.held_tagged(player.uuid, infobook::HELD_TAG) {
                Some(count) if count > 0 => {
                    if !self.books_given.contains(&player.uuid) && self.refresh_book(host, player.uuid) {
                        self.books_given.insert(player.uuid);
                    }
                    continue;
                }
                Some(_) => {}
                // The inventory cannot be read: the book is given once per session, as before.
                None if self.books_given.contains(&player.uuid) => continue,
                None => {}
            }
            // The book names the keybind of the card HUD, and a client answers with its settings a moment after it joins.
            // The book waits for that answer, up to `BOOK_HUD_WAIT_TICKS` after the join (a book is never replaced).
            let waiting = !self.has_card_hud(player.uuid)
                && self.joined_at.get(&player.uuid).is_some_and(|joined| self.ticks < joined + BOOK_HUD_WAIT_TICKS);
            if waiting {
                continue;
            }
            // A player who already holds the book (from before a restart, when `books_given` was empty) keeps it, updated,
            // and is not given a second one.
            if self.refresh_book(host, player.uuid) {
                self.books_given.insert(player.uuid);
                continue;
            }
            if self.give_book(host, player, true) {
                self.books_given.insert(player.uuid);
            }
        }
    }

    /// The pool the cards are drawn from: the tiers without the kit's items, which the original keeps off the cards
    /// (`excludeSpawnKitItemsFromCards`). With no kit it is the built-in pool.
    fn card_pool(&self) -> Pool {
        let mut excluded = self.rules.kit.names();
        if self.rules.elytra {
            excluded.extend(round::ELYTRA_EXCLUDED.map(str::to_string));
        }
        let pool = kit::pool_without(&self.pool, &excluded);
        // `objectives` adds the advanced squares of the original's tier lists; off, the pool is the plain one.
        if self.rules.objectives {
            objectives::with_objectives(&pool)
        } else {
            pool
        }
    }

    /// `bingo kit`: shows the kit, or changes it before the game starts and saves the options.
    fn kit_command(&mut self, host: &mut dyn ServerHost, command: KitCommand) -> String {
        if !command.changes() {
            return self.rules.kit.describe();
        }
        if self.game.status() != GameStatus::Pregame {
            return texts::KIT_ONLY_BEFORE_START.to_string();
        }
        let answer = match command {
            KitCommand::Add { item, count } => {
                if host.item_numeric_id(&item).is_none() {
                    return texts::unknown_item(&item);
                }
                self.rules.kit.add(&item, count).map(|()| texts::kit_added(&item, count))
            }
            KitCommand::Remove(item) => {
                if self.rules.kit.remove(&item) {
                    Ok(texts::kit_removed(&item))
                } else {
                    Err(texts::not_in_kit(&item))
                }
            }
            KitCommand::Clear => {
                self.rules.kit.clear();
                Ok(texts::KIT_CLEARED.to_string())
            }
            KitCommand::Show => Ok(self.rules.kit.describe()),
        };
        match answer {
            Ok(text) => {
                self.save_options(host);
                text
            }
            Err(error) => error,
        }
    }

    /// The lobby: the ready timer, which starts the game if the start rules hold when it ends. Everyone online gets the
    /// ready screen every 10 ticks.
    fn tick_lobby(&mut self, host: &mut dyn ServerHost) {
        // No book, no ready timer: outside Lobby Mode only `/bingo start` starts a game.
        if !self.options.lobby_mode {
            return;
        }
        let players = host.players();
        self.give_lobby_books(host, &players);
        let online: Vec<u128> = players.iter().map(|player| player.uuid).collect();
        // A lockout warning stops the countdown from running (the original's start waits for the operator too).
        let eligible = self.lobby_start_eligible(&players);
        if self.ready.tick(&online, eligible) {
            // The checks above ran just now. Only the goal-met warning, which reads the card, can still refuse the start.
            if let Err(warning) = self.start_game(host, false, false) {
                host.warn(&warning);
            }
            return;
        }
        if self.ticks % 10 == 0 {
            self.send_ready_updates(host);
        }
    }

    /// Checks the start rules and, if they hold, sets up the teams and the server's team list, then starts the countdown.
    /// The teams change only when the start goes ahead.
    /// Where the host has the lobby flow, the start waits for it (`start_from_lobby`): the game begins with `begin_game`
    /// once the players are in the new overworld.
    fn start_game(&mut self, host: &mut dyn ServerHost, ignore_warnings: bool, allow_spectators: bool) -> Result<(), String> {
        if self.starting() {
            return Err(self.say(texts::already_starting()));
        }
        if self.game.status() != GameStatus::Pregame {
            return Err(format!("The game is not in Pregame ({:?}).", self.game.status()));
        }
        let players = host.players();
        let teams = match self.plan_start(&players, ignore_warnings || allow_spectators) {
            Ok(teams) => teams,
            Err(error) => {
                if self.options.lobby_mode && !(ignore_warnings || allow_spectators) {
                    self.notify_missing_teams(host, &players);
                }
                return Err(error);
            }
        };
        if !ignore_warnings {
            if let Some(warning) = self.lockout_warning(&teams) {
                return Err(warning);
            }
        }
        if let Some(warning) = self.goal_met_warning() {
            return Err(warning);
        }
        self.teams = teams;
        self.ready.clear();
        // The worlds may take a while to reset: the lobby's countdown goes now.
        self.dismiss_ready_screen(host);
        if !self.options.lobby_mode {
            return self.begin_game(host);
        }
        match host.world_port() {
            None => self.begin_game(host),
            Some(port) => {
                let seed = self.rng.next_u64();
                self.start_from_lobby(port, seed)
            }
        }
    }

    /// A refused start tells each player who has no team to join one, by a title, at most every 2 s
    /// (`notifyPlayersMissingTeams`). Nothing when the auto shuffle gives the teams, or when nobody is without one.
    fn notify_missing_teams(&mut self, host: &mut dyn ServerHost, players: &[Player]) {
        if self.rules.team_auto_shuffle || self.missing_teams_notified.is_some_and(|tick| self.ticks < tick + 40) {
            return;
        }
        let missing: Vec<u128> = players
            .iter()
            .map(|player| player.uuid)
            .filter(|&player| self.teams.team_of(player).is_none() && !self.teams.is_spectator(player))
            .collect();
        if missing.is_empty() {
            return;
        }
        self.missing_teams_notified = Some(self.ticks);
        for player in missing {
            host.show_title(player, &texts::join_a_team(), &texts::join_a_team_message("/join"), None);
        }
    }

    /// Asks the lobby flow for the start: the players go to the lobby, and the vanilla worlds reset with `seed` once
    /// nobody is in them. The game begins later, on `levels_reset`.
    fn start_from_lobby(&mut self, port: &mut dyn WorldPort, seed: u64) -> Result<(), String> {
        // A game that ended without its end (`bingo end`, a reset) may still have its players in the new overworld.
        self.world.return_to_lobby(port);
        self.world_seed = Some(seed);
        match self.world.start(port, &mut || seed) {
            Ok(()) => Ok(()),
            Err(world_reset::StartRefused::LobbyClosed) => Err(self.say(texts::lobby_not_open())),
            Err(world_reset::StartRefused::AlreadyStarted) => Err(self.say(texts::already_starting())),
        }
    }

    /// The game's own start: the gamerules, the teams on the server and the game itself. Runs at once, or once the
    /// lobby flow has the players in the new overworld.
    ///
    /// Delay versus world reset: the original also enters COUNTDOWN (and its 100 tick delay) after the loading state, so
    /// the delay already runs in the new world here, as there. The reset itself is the engine's, not a delay we count.
    fn begin_game(&mut self, host: &mut dyn ServerHost) -> Result<(), String> {
        if self.options.lobby_mode {
            host.set_game_rule("pvp", self.rules.pvp);
            host.set_game_rule("keep_inventory", self.rules.keep_inventory);
        }
        let players = host.players();
        self.add_teams_to_server(host, &players);
        let events = self.game.start().map_err(str::to_owned)?;
        // With no countdown the start's 0 comes in these events; its title would only repeat the start title.
        self.countdown_first = true;
        self.dispatch(host, events);
        self.countdown_first = false;
        self.announce_start(host);
        Ok(())
    }

    /// The warning for lockout with a lines goal, when more than one team plays and the stalemate behaviour is not
    /// `do nothing` (`GameService.start`, the `CommandStartLockoutWithLinesGoal` warning). It is skipped by
    /// `ignore_warnings`.
    fn lockout_warning(&self, teams: &Teams) -> Option<String> {
        let Goal::Lines(_) = self.rules.goal else { return None };
        let risky = self.rules.mode.lockout()
            && self.rules.stalemate != StalemateBehavior::Nothing
            && teams.teams().len() > 1;
        risky.then(|| texts::lockout_with_lines_goal(&goal_text(self.rules.goal)))
    }

    /// The warning when the card already meets the goal before play, as the original counts the inverse squares, which
    /// the card holds at the start (`GameService.start`, `CommandStartWillImmediatelyEnd`). Nothing overrides it. The
    /// card is the one the round deals (`begin_round`).
    fn goal_met_warning(&self) -> Option<String> {
        let card = new_card(self.seed, &self.card_pool(), self.rules.tier_counts);
        let squares = objectives::card_squares(&card)?;
        let held: Vec<usize> = squares
            .iter()
            .enumerate()
            .filter(|(_, square)| matches!(square.objective, objectives::Objective::Inverse { .. }))
            .map(|(index, _)| index)
            .collect();
        let lines = scoring::count_lines(&held) as u32;
        let items = held.len() as u32;
        let met = match self.rules.goal {
            Goal::Lines(n) => n > 0 && n <= lines,
            Goal::Items(n) => n > 0 && n <= items,
            Goal::FullCard => items as usize == CARD_SQUARES,
        };
        let completed = match self.rules.goal {
            Goal::Lines(_) => texts::count_text(lines, "line", "lines"),
            _ => texts::count_text(items, "item", "items"),
        };
        met.then(|| texts::goal_already_met(&goal_text(self.rules.goal), &completed))
    }

    /// The start's announcements (`GameService.start`): a title to every player, and the banner with the options to each
    /// player on a team. The original colours the title in the team's colour; the title here is white.
    fn announce_start(&self, host: &mut dyn ServerHost) {
        for player in host.players() {
            let color = self.teams.team_of(player.uuid).and_then(super::lobby_scene::team_color);
            host.show_title(player.uuid, &texts::start_title(), &texts::start_subtitle(), color.as_deref());
        }
        let options = self.options_text();
        for player in host.players() {
            if self.teams.team_of(player.uuid).is_none() {
                continue;
            }
            host.tell(player.uuid, &texts::separator());
            host.tell_line(player.uuid, &texts::start_banner());
            host.tell(player.uuid, &options);
            host.tell(player.uuid, &texts::separator());
        }
    }

    /// The start rules, worked out on a copy of the teams (the copy is returned, so nothing changes on an error).
    /// Spectators do not play. Nobody to play is an error. When no team exists and exactly one player is on none, that
    /// player joins `bingo_red`. Players on no team are an error unless `ignore_warnings`, which makes them spectators.
    fn plan_start(&self, players: &[Player], ignore_warnings: bool) -> Result<Teams, String> {
        let active: Vec<u128> = players
            .iter()
            .map(|player| player.uuid)
            .filter(|&player| !self.teams.is_spectator(player))
            .collect();
        if active.is_empty() {
            return Err("Nobody to play.".to_string());
        }
        let mut teams = self.teams.clone();
        if self.rules.team_auto_shuffle {
            // Seeded from the round, not the shared generator, so the ready timer's check and the start deal the same teams.
            let mut rng = Rng::new(self.seed ^ AUTO_SHUFFLE_SALT);
            teams.shuffle(&active, self.rules.team_count, &mut rng)?;
        }
        let mut unassigned = teams.unassigned(&active);
        // The only player online, on no team, plays alone (`GameService.start`, `shuffleTeams(1)`, which drops the teams
        // of the players who are away).
        if players.len() == 1 && unassigned.len() == 1 {
            teams.clear();
        }
        if teams.teams().is_empty() && unassigned.len() == 1 {
            teams.join(unassigned[0], "bingo_red")?;
            unassigned.clear();
        }
        if !unassigned.is_empty() {
            if !ignore_warnings {
                return Err(format!(
                    "{} player(s) are not on a team. Use join <team> or shuffleteams <n>, or start with ignore_warnings to make them spectators.",
                    unassigned.len()
                ));
            }
            for player in unassigned {
                teams.spectate(player);
            }
        }
        if teams.teams().is_empty() {
            return Err("Nobody to play.".to_string());
        }
        Ok(teams)
    }

    /// Commands for the server's team list: each team with members is added and coloured, its online members join it,
    /// and with `spread` the teams are spread out (`spread_teams`).
    fn add_teams_to_server(&mut self, host: &mut dyn ServerHost, players: &[Player]) {
        for key in self.teams.teams() {
            // Added again even when the lobby added it: a failed `team add` only logs, and the list is then right.
            self.added_teams.retain(|added| added != key);
            self.add_server_team(host, key);
            for member in self.teams.members(key) {
                if let Some(player) = players.iter().find(|player| player.uuid == member) {
                    host.command(&format!("team join {key} {}", player.name));
                }
            }
        }
        // `SpawnService`: outside Lobby Mode nobody is moved and no spawn point changes.
        if !self.options.lobby_mode {
            return;
        }
        if self.options.spread.is_some() && self.rules.spawn_distance > 0 {
            self.spread_teams(host, players);
        }
        for key in self.teams.teams() {
            for member in self.teams.members(key) {
                if let Some(player) = players.iter().find(|player| player.uuid == member) {
                    round::set_spawn_here(host, &player.name);
                }
            }
        }
    }

    /// Makes the card and shows the game to everyone online.
    fn begin_round(&mut self, host: &mut dyn ServerHost) {
        let pool = self.card_pool();
        self.cards = vec![new_card(self.seed, &pool, self.rules.tier_counts)];
        self.card_started = vec![0];
        self.team_card = self.teams.teams().into_iter().map(|key| (key.to_string(), 0)).collect();
        self.completions.clear();
        self.finished.clear();
        // An offline player's inventory is not carried into the new round.
        let online: Vec<u128> = host.players().iter().map(|player| player.uuid).collect();
        self.held.retain(|player, _| online.contains(player));
        self.reported.retain(|player| online.contains(player));
        self.progress = self.teams.teams().into_iter().map(|key| (key.to_string(), TeamProgress::default())).collect();
        self.captures.clear();
        self.persistent.clear();
        self.flashes.clear();
        self.owners = vec![HashMap::new()];
        self.objective_runtime = vec![Runtime::default()];
        self.seen.clear();
        self.reached.clear();
        self.auto_wins.clear();
        self.stalemate_ended = false;
        self.thawed.clear();
        self.votes.clear();
        self.vote_order.clear();
        self.post.reset();
        self.forfeit = false;
        self.end_reason = None;
        let players = host.players();
        self.missed_start = self
            .teams
            .teams()
            .into_iter()
            .flat_map(|key| self.teams.members(key))
            .filter(|uuid| !players.iter().any(|player| player.uuid == *uuid))
            .collect();
        if self.options.lobby_mode {
            // The new day of the new round (`GameRuleController`: the overworld's time is 0 as play begins).
            host.command("time set 0");
        } else {
            self.score_held = true;
        }
        let cleaned = if self.options.lobby_mode { players.as_slice() } else { &[] };
        for player in cleaned {
            self.reset_player(host, player.uuid, &player.name);
            if self.teams.team_of(player.uuid).is_some() {
                host.command(&format!("gamemode survival {}", player.name));
                self.equip_player(host, &player.name);
            } else {
                host.command(&format!("gamemode spectator {}", player.name));
            }
        }
        self.learn_advancement_icons(host);
        self.prime_objectives(host);
        for player in &players {
            self.send_round(host, player.uuid);
        }
        // The game starts: the first save of it, once the round's state is whole.
        self.save_playing(host);
    }

    /// The statistic baselines of the first card, read as play begins (`Runtime::prime`).
    fn prime_objectives(&mut self, host: &mut dyn ServerHost) {
        let Some(squares) = self.card_objectives(0) else { return };
        let members: Vec<u128> = self.teams.teams().into_iter().flat_map(|team| self.teams.members(team)).collect();
        let facts = objectives::HostFacts { held: &self.held, host: &*host };
        if let Some(runtime) = self.objective_runtime.first_mut() {
            runtime.prime(&squares, &members, &facts);
        }
        self.save_playing(host);
    }

    /// What a player gets to see the game: the cards they may view with their tiles, and the score of every team.
    fn send_round(&self, host: &mut dyn ServerHost, player: u128) {
        let own = self.teams.team_of(player);
        self.send_card_views(host, player);
        for key in self.round_teams() {
            send(host, player, wire::score_update(own == Some(key), key, self.score(key)));
        }
    }

    /// The teams with online members whose cards a player views (`CardViewService.isViewingCard`): their own team's while
    /// it plays; every card for a spectator, for a team that has finished, and for everyone after the game.
    fn viewed_teams(&self, online: &[Player], player: u128) -> Vec<&'static str> {
        let own = self.teams.team_of(player);
        let own_only = own.filter(|team| {
            self.game.status() != GameStatus::Postgame && !self.reached.iter().any(|key| key == team)
        });
        self.teams
            .teams()
            .into_iter()
            .filter(|&key| online.iter().any(|candidate| self.teams.team_of(candidate.uuid) == Some(key)))
            .filter(|&key| own_only.map_or(true, |own| own == key))
            .collect()
    }

    /// `CardViewService.sendUpdatePackets`: the titles of the cards a player views, then the tiles of each.
    fn send_card_views(&self, host: &mut dyn ServerHost, player: u128) {
        let online = host.players();
        let viewed = self.viewed_teams(&online, player);
        let several = viewed.len() > 1;
        let display = viewed
            .iter()
            .filter_map(|&key| {
                let preset = teams::preset(key)?;
                let members: Vec<PlayerProfile> = online
                    .iter()
                    .filter(|candidate| self.teams.team_of(candidate.uuid) == Some(key))
                    .map(|candidate| PlayerProfile { uuid: candidate.uuid, name: candidate.name.clone() })
                    .collect();
                // With several cards shown, a one-player team's card is titled with the player's name.
                let name = match members.as_slice() {
                    [only] if several => Text::plain(&only.name),
                    _ => card_title(preset.name),
                };
                let color = Some(preset.color.to_string());
                Some((Some(key.to_string()), CardDisplay { team_color: color, team_name: Some(name), players: members }))
            })
            .collect();
        send(host, player, display_packet(display));
        for key in viewed {
            if let Some(tiles) = self.tiles_for(&*host, key, false) {
                send(host, player, tiles);
            }
        }
    }

    /// The end screen's vote options to everyone online (Postgame): the primary button's text and the More list.
    fn send_vote_updates(&self, host: &mut dyn ServerHost) {
        if !self.options.lobby_mode {
            return;
        }
        let players = host.players();
        let keep_playing = resume::description(self.resume_choice(), self.options.extend_secs);
        let online: Vec<u128> = players.iter().map(|player| player.uuid).collect();
        for player in &players {
            let mut packet = postgame_packet(
                player.uuid,
                host.is_operator(player.uuid),
                &self.post,
                &self.votes,
                &self.vote_order,
                &online,
                keep_playing.clone(),
                READY_COMMAND,
            );
            if !self.auto_wins.is_empty() {
                let keep = super::ready::vote_id(VoteChoice::KeepPlaying);
                packet.vote_options.retain(|option| option.id != keep);
            }
            send(host, player.uuid, encode_update_v2(&packet));
        }
    }

    /// `ReadyController.onStateChange`: a packet with no timer running takes the ready line off every screen.
    fn dismiss_ready_screen(&self, host: &mut dyn ServerHost) {
        // A client holds its player's actions while its ready packet says the countdown runs (`countdown_running`).
        // Outside Lobby Mode nothing is locked, and no ready screen is up, so that packet is not sent.
        if !self.options.lobby_mode && self.game.status() == GameStatus::Starting {
            return;
        }
        let (state, status) = match self.game.status() {
            GameStatus::Pregame => ("pregame", GameStatus::Pregame),
            GameStatus::Starting => ("countdown", GameStatus::Starting),
            GameStatus::Playing => ("playing", GameStatus::Playing),
            GameStatus::Postgame => ("postgame", GameStatus::Postgame),
        };
        send_all(host, encode_update_v2(&super::ready::dismiss_packet(state, status)));
    }

    /// The ready screen to everyone online, from the ready timer.
    fn send_ready_updates(&self, host: &mut dyn ServerHost) {
        if !self.options.lobby_mode {
            return;
        }
        let players = host.players();
        let online: Vec<u128> = players.iter().map(|player| player.uuid).collect();
        for player in &players {
            let packet = self.ready.lobby_packet(player.uuid, &online, "pregame", GameStatus::Pregame, READY_COMMAND);
            send(host, player.uuid, encode_update_v2(&packet));
        }
    }

    fn dispatch(&mut self, host: &mut dyn ServerHost, events: Vec<Event>) {
        for event in events {
            match event {
                Event::StatusChanged(status) => {
                    send_all(host, self.game_status());
                    self.feed_status_changed(host, status);
                    if matches!(status, GameStatus::Starting | GameStatus::Playing) {
                        self.dismiss_ready_screen(host);
                    }
                    if status == GameStatus::Starting {
                        // Held for the whole start delay and the countdown (the original rides the players on bats
                        // from entering COUNTDOWN, CountdownController.kt:55-93, 145-148), not only the numbers.
                        let span = self.game.start_span_secs();
                        if span > 0 {
                            // A second over: the thaw at the 0 ends it.
                            self.freeze_players(host, span + 1);
                        }
                    }
                    if status == GameStatus::Playing {
                        self.begin_round(host);
                    }
                }
                Event::Countdown { seconds } => {
                    for player in host.players() {
                        if self.hears_game(player.uuid) {
                            send(host, player.uuid, wire::countdown(seconds));
                        }
                    }
                    if seconds <= 0 {
                        self.thaw_players(host);
                    }
                    self.countdown_titles(host, seconds);
                }
                Event::Timer { seconds_remaining } => send_all(host, wire::timer(seconds_remaining)),
                Event::Ended { winner } => self.announce_end(host, winner),
                Event::Reset => self.reset_round(host),
                Event::Resumed => {
                    // `GameResumeService`: an empty card display to everyone, which clears the clients' game over state
                    // and closes an open end screen.
                    send_all(host, wire::card_reset());
                    self.resume_modes(host);
                    send_all(host, self.game_status());
                    self.dismiss_ready_screen(host);
                    host.broadcast_line(&texts::game_continues());
                }
            }
        }
    }

    /// Who the countdown and the start's and the end's announcements are for: everyone in a lobby world, else the players
    /// on a team.
    fn hears_game(&self, player: u128) -> bool {
        self.options.lobby_mode || self.teams.team_of(player).is_some()
    }

    /// Holds every player on a team still for the countdown's `seconds` (the original rides them on invisible bats): slowness
    /// and jump boost at their top levels, queued as console commands.
    fn freeze_players(&mut self, host: &mut dyn ServerHost, seconds: i32) {
        if !self.options.lobby_mode {
            return;
        }
        for player in host.players() {
            if self.teams.team_of(player.uuid).is_some() {
                self.freeze_player(host, &player, seconds);
            }
        }
    }

    fn freeze_player(&mut self, host: &mut dyn ServerHost, player: &Player, seconds: i32) {
        for line in super::lobby_scene::freeze_commands(&player.name, seconds) {
            host.command(&line);
        }
        self.frozen.insert(player.uuid);
    }

    /// Lets the players go when the countdown ends or the round is reset during it. Nothing happens if they were not held.
    fn thaw_players(&mut self, host: &mut dyn ServerHost) {
        if self.frozen.is_empty() {
            return;
        }
        for player in host.players() {
            self.thaw_player(host, &player);
        }
    }

    fn thaw_player(&mut self, host: &mut dyn ServerHost, player: &Player) {
        if self.frozen.remove(&player.uuid) {
            for line in super::lobby_scene::thaw_commands(&player.name) {
                host.command(&line);
            }
        }
    }

    /// The titles of a countdown step (`CountdownService.sendCountdownPacket`): the number for each second left, and at zero
    /// `BINGO` in the team's colour (white without a team) over `Game has started!`. The start's own title
    /// (`announce_start`) goes out with the start; the first number follows after the start delay. With no countdown the 0
    /// comes with the start and shows nothing, the start title stays instead.
    fn countdown_titles(&mut self, host: &mut dyn ServerHost, seconds: i32) {
        if self.countdown_first {
            return;
        }
        for player in host.players().into_iter().filter(|player| self.hears_game(player.uuid)) {
            if seconds > 0 {
                host.show_title(player.uuid, &texts::countdown_number(seconds), &texts::no_subtitle(), None);
            } else if seconds == 0 {
                let color = self.teams.team_of(player.uuid).and_then(super::lobby_scene::team_color);
                let color = color.as_deref().unwrap_or("white");
                host.show_title(player.uuid, &texts::start_title(), &texts::started_subtitle(), Some(color));
            }
        }
    }

    /// The game ended: the end screen with the ranking of every team goes to each player, who wins if their team does.
    fn announce_end(&mut self, host: &mut dyn ServerHost, winner: Option<String>) {
        self.hide_boss_bars(host);
        // The sidebar's end (`GameOverService.getTitle` and `getMessage`): a win is `BINGO!`, else why the game ended.
        let reason = match winner {
            Some(_) => texts::bingo_reason(),
            None => self.end_reason.clone().unwrap_or_else(texts::out_of_time),
        };
        let teams = self.sidebar_teams(&host.players());
        let first_win = self.rules.end_when == EndWhen::FirstWin;
        let mut message = super::sidebar::end_message(&teams, winner.as_deref(), first_win);
        let by_stalemate = winner.as_ref().is_some_and(|key| {
            self.auto_wins.iter().rev().find(|(team, _)| team == key).is_some_and(|&(_, by_stalemate)| by_stalemate)
        });
        if let Some(message) = message.as_mut().filter(|_| by_stalemate) {
            message.key = "bingo.game.end.completed_card_by_stalemate";
            message.fallback = "%s won by stalemate.";
        }
        self.sidebar_end = Some(super::sidebar::End { reason, message });
        self.record_game(host, winner.as_deref());
        self.end_winner = Some(winner.clone());
        // The ended game is kept for a restart, as the original's saved Postgame.
        self.save_playing(host);
        for player in host.players() {
            self.postgame_mode(host, player.uuid, &player.name);
            self.send_game_over(host, player.uuid, false);
        }
        if !self.options.lobby_mode {
            // Outside Lobby Mode the elytra gear is taken back after a game (`elytraService.takeElytra`), and only it.
            self.take_elytra_gear(host);
        }
        self.send_vote_updates(host);
        // Postgame: everyone views every team's card, with nothing hidden and no outlines of other teams.
        for player in host.players() {
            self.send_card_views(host, player.uuid);
        }
        self.send_end_summary(host);
    }

    /// The end screen's packet to one player (`GameOverService.createPacket`), who wins if their team does. `is_update`
    /// refreshes a screen already open (a player who joins in Postgame), without opening it or playing the sound.
    fn send_game_over(&self, host: &mut dyn ServerHost, uuid: u128, is_update: bool) {
        let Some(winner) = self.end_winner.clone() else { return };
        let is_winner = winner.is_some() && self.teams.team_of(uuid) == winner.as_deref();
        let end = self.end_stats(Some(uuid));
        let extras = wire::EndExtras {
            // PORT-GAP: outside Lobby Mode the world's own seed is meant, which the mod API does not give.
            seed: self.options.lobby_mode.then(|| self.world_seed.unwrap_or(self.seed) as i64),
            ready_vote_available: self.options.lobby_mode,
            is_update,
            title: self.sidebar_end.as_ref().map(|end| (end.reason.key.to_owned(), end.reason.template.to_owned(), end.reason.args.clone())),
            subtitle: self.sidebar_end.as_ref().and_then(|end| end.message.as_ref()).map(|m| {
                let args = m.team.iter().map(|t| t.name.clone()).collect();
                (m.key.to_owned(), m.fallback.to_owned(), args)
            }),
        };
        let packet = wire::game_over_v2_with(winner.as_deref(), is_winner, self.game.elapsed_ms(), self.ranking(), &end, &extras);
        send(host, uuid, packet);
    }

    /// The end's chat for each player on a team (`GameOverController.broadcastGameOver`, `game_end.json`): a yellow rule,
    /// the message (yellow) or else the reason, the duration, the seed, the ranking of the teams after a blank line when
    /// there is more than one (unless the first win ends a game with one win condition), and a yellow rule.
    fn send_end_summary(&mut self, host: &mut dyn ServerHost) {
        self.end_reason = None;
        let Some(end) = self.sidebar_end.clone() else { return };
        let reason = match &end.message {
            Some(message) => {
                let name = message.team.as_ref().map(|team| Span::text(team.name.clone()));
                Span::translate(message.key, message.fallback, name.into_iter().collect()).in_color("yellow")
            }
            None => line_span(&end.reason),
        };
        let clock = texts::duration_text(self.game.elapsed_ms());
        let seed = self.world_seed.unwrap_or(self.seed) as i64;
        let ranking = self.ranking();
        let ranked = !(self.rules.end_when == EndWhen::FirstWin && self.rules.win_condition != WinCondition::Infinite)
            && ranking.len() > 1;
        for player in host.players() {
            if self.teams.team_of(player.uuid).is_none() {
                continue;
            }
            host.tell_spans(player.uuid, &texts::end_rule_spans());
            host.tell_spans(player.uuid, &[Span::text("  "), reason.clone()]);
            host.tell_spans(player.uuid, &texts::end_duration_spans(&clock));
            if self.options.lobby_mode {
                host.tell_spans(player.uuid, &texts::end_seed_spans(seed));
            }
            if ranked {
                host.tell_spans(player.uuid, &[]);
                for row in &ranking {
                    let score = texts::score_text(row.score);
                    let duration = row.duration.as_deref().map(|d| texts::duration_text(parse_java_duration(d)));
                    let line = texts::end_row_spans(row.index as usize + 1, team_name(&row.key), &score, duration.as_deref());
                    host.tell_spans(player.uuid, &line);
                }
            }
            host.tell_spans(player.uuid, &texts::end_rule_spans());
        }
    }

    /// Back to Pregame: the card, the progress and the ready flags go; the teams stay, but the server's team list drops
    /// the teams the start added.
    fn reset_round(&mut self, host: &mut dyn ServerHost) {
        self.missed_start.clear();
        self.thaw_players(host);
        self.send_to_lobby(host);
        self.hide_boss_bars(host);
        self.sidebar_end = None;
        self.end_winner = None;
        Self::clear_saved_game(host);
        for team in std::mem::take(&mut self.added_teams) {
            host.command(&format!("team remove {team}"));
        }
        if self.options.lobby_mode {
            send_all(host, wire::game_reset());
            send_all(host, wire::card_reset());
        } else {
            // These two would close the end screen, which stays open outside Lobby Mode (`BingoMapController`).
            self.dismiss_ready_screen(host);
        }
        // `card_reset` leaves the cards on the client's HUD; showing no card takes the last round's one away, as the
        // original's new card list on entering PREGAME does (`BingoMapController`).
        send_all(host, wire::display_cards_all(&[]));
        // Back in PREGAME: everyone is reset and in adventure mode (`PlayerController.updateGameMode`). The lobby book
        // goes with the inventory, so it is given again.
        let cleaned = if self.options.lobby_mode { host.players() } else { Vec::new() };
        for player in cleaned {
            self.reset_player(host, player.uuid, &player.name);
            self.books_given.remove(&player.uuid);
            host.command(&format!("gamemode adventure {}", player.name));
        }
        self.cards.clear();
        self.card_started.clear();
        self.team_card.clear();
        self.team_coords.clear();
        self.completions.clear();
        self.finished.clear();
        self.owners.clear();
        self.seen.clear();
        self.reached.clear();
        self.auto_wins.clear();
        self.stalemate_ended = false;
        self.thawed.clear();
        self.votes.clear();
        self.vote_order.clear();
        self.missed_start.clear();
        self.post.reset();
        if let Some((end_when, win_condition)) = self.resume_saved.take() {
            self.rules.end_when = end_when;
            self.rules.win_condition = win_condition;
        }
        if let Some(behaviour) = self.resume_stalemate.take() {
            self.rules.stalemate = behaviour;
        }
        if let Some(goal) = self.resume_goal.take() {
            self.rules.goal = goal;
        }
        // `BingoState.reset` puts the restore options back.
        if let Some(limit) = self.time_limit_restore.take() {
            self.game.set_time_limit(limit);
            self.save_options(host);
            send_all(host, self.game_status());
        }
        self.progress.clear();
        self.persistent.clear();
        self.objective_runtime.clear();
        self.flashes.clear();
        self.ready.clear();
        // Entering PREGAME, everyone chooses again (`TeamController`, `keepTeamsAfterRoundEnds` false by default).
        self.teams = Teams::new();
        self.seed = self.seed.wrapping_add(1);
        self.send_ready_updates(host);
    }

    /// `GameStatusPacket`: there is no time played before play begins (`startedAt` is null), only the limit.
    fn game_status(&self) -> (&'static str, Vec<u8>) {
        let played = matches!(self.game.status(), GameStatus::Playing | GameStatus::Postgame);
        wire::game_status(played.then(|| self.game.elapsed_ms()), self.game.remaining_ms())
    }

    /// Score of a team. A team with no progress yet has none. In a `ReplaceGoals` round the score is the total: the
    /// goals replaced so far plus what the card shows.
    fn score(&self, team: &str) -> TeamScore {
        if self.rules.win_condition == WinCondition::ReplaceGoals {
            let mut score = self.total_score(team);
            score.cards = i32::from(self.goal_met(team));
            return score;
        }
        let mut score = self
            .progress
            .get(team)
            .map_or_else(TeamScore::default, |progress| scoring::team_score_goal(progress, self.rules.goal));
        // `BingoTeam.countCards`: the cards a team has completed as the winner, whatever its current card holds.
        let won = self.completions.get(team).map_or(0, |list| list.iter().filter(|(_, is_winner)| *is_winner).count() as i32);
        if self.is_multi() || won > 0 {
            score.cards = won;
        }
        score
    }

    /// The items and lines a team has: those on its card, plus its persistent score (zero outside `ReplaceGoals`).
    fn total_score(&self, team: &str) -> TeamScore {
        let mut score = self.progress.get(team).map(scoring::team_score).unwrap_or_default();
        if let Some(done) = self.persistent.get(team) {
            score.items += done.items;
            score.lines += done.lines;
        }
        score
    }

    /// Whether a team has reached the round's goal. In a `ReplaceGoals` round the goals it had replaced count too, so
    /// the test is on the total: `Lines(n)` lines, `Items(n)` items, and 25 items for a full card.
    fn goal_met(&self, team: &str) -> bool {
        if self.rules.win_condition != WinCondition::ReplaceGoals {
            return self.progress.get(team).is_some_and(|progress| scoring::goal_reached(progress, self.rules.goal));
        }
        let total = self.total_score(team);
        match self.rules.goal {
            Goal::Lines(0) | Goal::Items(0) => false,
            Goal::Lines(n) => i64::from(total.lines) >= i64::from(n),
            Goal::Items(n) => i64::from(total.items) >= i64::from(n),
            Goal::FullCard => i64::from(total.items) >= CARD_SQUARES as i64,
        }
    }

    /// `ReplaceGoals`, run before the goals are read (`ScoredItemCheck.updateScores`): each square a team has scored is
    /// replaced by a new item of its tier, and the team's persistent score takes the squares and the full lines they
    /// made. An items round scores every found square; a lines round scores the squares of the full lines only. A team
    /// that has finished scores nothing more. A replaced square is new, so it loses its progress and its owner for every
    /// team, and the squares that are not replaced stay as they are.
    fn replace_scored_goals(&mut self, host: &mut dyn ServerHost) {
        let goal = self.rules.goal;
        let teams: Vec<String> = self.round_teams().into_iter().map(str::to_string).collect();
        let mut replaced: BTreeSet<usize> = BTreeSet::new();
        for key in &teams {
            if self.finished.contains_key(key) {
                continue;
            }
            let Some(progress) = self.progress.get(key) else { continue };
            let scored = scored_squares(&progress.found, goal);
            if scored.is_empty() {
                continue;
            }
            let lines = scoring::count_lines(&progress.found);
            let total = self.persistent.entry(key.clone()).or_default();
            total.items += scored.len() as i32;
            total.lines += lines;
            replaced.extend(scored);
        }
        if replaced.is_empty() {
            return;
        }

        let indices: Vec<usize> = replaced.iter().copied().collect();
        // The seed moves on with each batch: the scored items only grow, so no two batches share a seed.
        let batch: u64 = self.persistent.values().map(|score| score.items as u64).sum();
        let seed = self.seed.wrapping_add(batch);
        let pool = self.open_pool(&*host);
        if let Some(card) = self.cards.first_mut() {
            replace_squares(seed, &pool, card, &indices);
            objectives::roll_numbers(seed, card, indices.iter().copied());
        }
        if let Some(runtime) = self.objective_runtime.first_mut() {
            runtime.forget(&indices);
        }
        for progress in self.progress.values_mut() {
            progress.found.retain(|square| !replaced.contains(square));
        }
        for owners in self.owners.iter_mut() {
            owners.retain(|square, _| !replaced.contains(square));
        }
        for squares in self.seen.values_mut() {
            squares.retain(|square| !replaced.contains(square));
        }
        for key in &teams {
            // The replaced squares are flagged, so the client blinks them in (`shouldNotify` in play).
            self.send_new_card(host, key, true);
            self.send_score_to_all(host, key);
        }
    }

    /// Every team's found squares on card `index`, in the order of the presets, for [`wire::card_tiles_seen`]. Teams on
    /// another card are left out: their squares are not on this one.
    fn found_on(&self, index: usize) -> Vec<(&'static str, &[usize])> {
        self.round_teams()
            .into_iter()
            .filter(|&key| self.card_index_of(key) == index)
            .filter_map(|key| self.progress.get(key).map(|progress| (key, progress.found.as_slice())))
            .collect()
    }

    /// The tiles of a team's card, as the original's `CardViewService.getTileState` makes them. `None` before play,
    /// when there is no card.
    fn tiles_for(&self, host: &dyn ServerHost, viewer: &str, should_notify: bool) -> Option<(&'static str, Vec<u8>)> {
        let (path, payload) = self.plain_tiles(host, viewer, should_notify)?;
        let mut packet = decode(&payload, CardTilesPacket::read).ok()?;
        self.dress_tiles(&mut packet.tiles, viewer);
        Some((path, encode(|w| packet.write(w).expect("update_card_tiles: a tile fails to write"))))
    }

    /// The state of each square of a team's card: hidden, locked (lockout: another team has it), flashing (scored in the
    /// last 4 seconds) and the other teams that have it (their outlines; none in postgame). A hidden square keeps its lock
    /// and outlines, as in the original. Free space is never locked or outlined.
    fn dress_tiles(&self, tiles: &mut [(i32, CardTile)], viewer: &str) {
        let index = self.card_index_of(viewer);
        let Some(card) = self.cards.get(index) else { return };
        let views = self.views_for(Some(viewer));
        let found_on = self.found_on(index);
        let own = self.progress.get(viewer);
        let postgame = self.game.status() == GameStatus::Postgame;
        for (square, tile) in tiles {
            let square = *square as usize;
            if views.get(square).is_some_and(|view| view.hidden) {
                *tile = hidden_tile(views[square].tier);
            }
            let free = card.squares.get(square).is_some_and(|objective| objective.item == FREE_SPACE);
            let achieved = own.is_some_and(|progress| progress.found.contains(&square));
            let others: Vec<String> = found_on
                .iter()
                .filter(|(team, found)| !free && *team != viewer && found.contains(&square))
                .map(|(team, _)| team.to_string())
                .collect();
            tile.is_locked = self.rules.mode.lockout() && !achieved && !others.is_empty();
            tile.is_flashing = achieved
                && !free
                && self.flashes.flash_since(viewer, square).is_some_and(|since| self.ticks.saturating_sub(since) < FLASH_TICKS);
            tile.team_keys = if postgame || !SHOW_COMPLETED_ITEMS { Vec::new() } else { others };
        }
    }

    fn plain_tiles(&self, host: &dyn ServerHost, viewer: &str, should_notify: bool) -> Option<(&'static str, Vec<u8>)> {
        let index = self.card_index_of(viewer);
        let card = self.cards.get(index)?;
        let found = self.found_on(index);
        let item_id = |item: &str| host.item_numeric_id(item);
        let views = self.views_for(Some(viewer));
        let mut packet = wire::card_tiles_seen_packet(viewer, card, &found, &views, &item_id, should_notify);
        if let Some(squares) = self.card_objectives(index) {
            // A square that is not a plain item takes its own picture, name and lore; the hidden state and the other
            // teams stay as every card has them.
            for ((_, tile), (square, held)) in packet.tiles.iter_mut().zip(squares.iter().zip(&card.squares)) {
                if tile.is_hidden || matches!(square.objective, objectives::Objective::Item { .. }) {
                    continue;
                }
                let is_found = tile.image.is_achieved;
                let own = objectives::to_tile(viewer, square, 0, is_found, &item_id, &objectives::Tags::new());
                tile.id = own.id;
                tile.image = own.image;
                tile.image_list = own.image_list;
                tile.action = own.action;
                tile.name = own.name;
                let tier_line = tile.lore.pop();
                tile.lore = own.lore;
                tile.lore.pop();
                tile.lore.extend(tier_line);
                if let objectives::Objective::Advancement { id, .. } = &square.objective {
                    if let Some(item) = self.advancement_icons.get(id).and_then(Option::as_deref) {
                        tile.image.item =
                            item_id(item).map(|id| ItemStack { count: 1, item: id, added: vec![], removed: vec![] });
                    }
                }
                objectives::dress_tile(tile, &held.item, &item_id);
            }
        }
        Some(wire::encode_card_tiles(&packet))
    }

    /// Reads the pictures of the advancement squares the cards can hold, once.
    fn learn_advancement_icons(&mut self, host: &mut dyn ServerHost) {
        if !self.advancement_icons.is_empty() || !(self.rules.objectives || !self.cards.is_empty()) {
            return;
        }
        let pool = if self.rules.objectives { objectives::with_objectives(&self.pool) } else { self.pool.clone() };
        let cards = self.cards.iter().flat_map(|card| card.squares.iter().map(|square| &square.item));
        let ids: BTreeSet<String> = pool
            .tiers
            .iter()
            .flatten()
            .chain(cards)
            .filter_map(|key| match objectives::objective_of_key(key) {
                Some(objectives::Objective::Advancement { id, .. }) => Some(id),
                _ => None,
            })
            .collect();
        for id in ids {
            let icon = host.advancement_icon(&id);
            self.advancement_icons.insert(id, icon);
        }
    }

    /// An objective square's picture and mark on a map; plain item squares are left as they are.
    fn dress_map(&self, card: &Card, view: &mut CardView) {
        let Some(squares) = objectives::card_squares(card) else { return };
        for ((tile, square), held) in view.tiles.iter_mut().zip(&squares).zip(&card.squares) {
            if tile.hidden || matches!(square.objective, objectives::Objective::Item { .. } | objectives::Objective::Count { .. }) {
                continue;
            }
            let (item, mark) = match &square.objective {
                objectives::Objective::OneOf { entries, .. } | objectives::Objective::AllOf { entries, .. } => {
                    (objectives::expand(entries, &objectives::Tags::new()).into_iter().next(), MapDecoration::MultiItem)
                }
                objectives::Objective::Inverse { of, .. } => (
                    match of.as_ref() {
                        objectives::Objective::Item { item } => Some(item.clone()),
                        _ => None,
                    },
                    MapDecoration::Forbidden,
                ),
                objectives::Objective::Advancement { id, .. } => {
                    (self.advancement_icons.get(id).cloned().flatten(), MapDecoration::Advancement)
                }
                _ => (None, MapDecoration::Advancement),
            };
            let display = objectives::display_of_key(&held.item);
            tile.item = display.item.or(item);
            tile.decoration = if display.forbidden { MapDecoration::Forbidden } else { mark };
        }
    }

    /// Every square as `viewer` sees it (hidden-items mode, see `hidden_consume::tile_views`). `None` is a player on no
    /// team, who sees every square hidden. Postgame shows all.
    fn views_for(&self, viewer: Option<&str>) -> Vec<TileView> {
        let card = match viewer {
            Some(team) => self.card_of(team),
            None => self.cards.first(),
        };
        let Some(card) = card else { return Vec::new() };
        let none: &[usize] = &[];
        let sight = viewer.map(|team| Sight {
            seen: self.seen.get(team).map_or(none, |squares| squares.as_slice()),
            found: self.progress.get(team).map_or(none, |progress| progress.found.as_slice()),
            finished: self.reached.iter().any(|key| key == team),
        });
        let postgame = self.game.status() == GameStatus::Postgame;
        hidden_consume::tile_views(card, self.rules.hidden_consume, false, sight, postgame)
    }

    /// The squares of card `index` when it has objective squares (see `objectives::card_squares`), else `None`.
    fn card_objectives(&self, index: usize) -> Option<Vec<objectives::Square>> {
        self.cards.get(index).and_then(objectives::card_squares)
    }

    /// Scores the objective squares of a team's card from what its members hold now, their statistics and their
    /// advancements (`objectives::update_team`). Lockout gives each new square to the team when no team has it. A
    /// square found is announced and sent to the team, the goals are checked and the game is saved. Nothing happens
    /// until every online member's inventory has been reported.
    fn apply_objectives(&mut self, host: &mut dyn ServerHost, finder: Option<u128>, team: &str) {
        if self.is_frozen(team) {
            return;
        }
        let index = self.card_index_of(team);
        let Some(squares) = self.card_objectives(index) else { return };
        let members = self.teams.members(team);
        let online: Vec<u128> = host.players().iter().map(|player| player.uuid).collect();
        if members.is_empty() || online.iter().any(|uuid| members.contains(uuid) && !self.reported.contains(uuid)) {
            return;
        }
        let standing = self.standing(team);
        let before: Vec<usize> = self.progress.get(team).map(|progress| progress.found.clone()).unwrap_or_default();
        let mut found = before.clone();
        let inventory_mode = self.rules.mode.inventory();
        let tags = objectives::Tags::new();
        let holding: Vec<usize> = squares
            .iter()
            .enumerate()
            .filter(|(_, square)| {
                let items = objectives::seen_items(&square.objective, &tags);
                members.iter().filter_map(|member| self.held.get(member)).any(|held| items.iter().any(|item| held.get(item).is_some_and(|&count| count >= 1)))
            })
            .map(|(index, _)| index)
            .collect();
        let seen = self.seen.entry(team.to_string()).or_default();
        let seen_before = seen.len();
        hidden_consume::record_seen(seen, &holding);
        let newly_seen = seen.len() != seen_before;
        if self.objective_runtime.len() <= index {
            self.objective_runtime.resize_with(index + 1, Runtime::default);
        }
        let newly = {
            let facts = objectives::HostFacts { held: &self.held, host: &*host };
            let ctx = objectives::Ctx { facts: &facts, tags: &tags };
            let runtime = &mut self.objective_runtime[index];
            objectives::update_team(&squares, &mut found, &members, &ctx, runtime, inventory_mode)
        };
        let claimed: Vec<usize> = if self.rules.mode.lockout() {
            let Some(owners) = self.owners.get_mut(index) else { return };
            let dropped: Vec<usize> = before.iter().filter(|square| !found.contains(square)).copied().collect();
            // A square a team loses (a statistic out of range, inventory mode) is free again.
            release_lockout(owners, team, &dropped);
            // Lockout does not touch an inverse square: every team whose players kept clear of it holds it
            // (InverseObjectiveManager.kt does not go through `ObjectiveService.getPlayers`).
            let (inverse, others): (Vec<usize>, Vec<usize>) =
                newly.iter().partition(|&&square| matches!(squares[square].objective, objectives::Objective::Inverse { .. }));
            let mut claimed = scoring::claim_lockout(owners, team, &others);
            claimed.extend(inverse);
            claimed.sort_unstable();
            claimed
        } else {
            newly.clone()
        };
        found.retain(|square| !newly.contains(square) || claimed.contains(square));
        if found == before {
            if newly_seen && self.rules.hidden_consume.hidden_items {
                self.send_tiles_after_find(host, team);
                self.save_playing(host);
            }
            return;
        }
        let removed: Vec<usize> = before.iter().filter(|square| !found.contains(square)).copied().collect();
        self.progress.entry(team.to_string()).or_default().found = found;
        let who = finder.unwrap_or(members[0]);
        self.captures.gained(team, who, &claimed);
        self.captures.lost(team, &removed);
        self.flashes.note_scored(team, &claimed, self.ticks);
        let name = player_name(&*host, who);
        self.flashes.note_scored(team, &claimed, self.ticks);
        for square in &claimed {
            // Consume items: from the member whose report found the square, else from one who holds its items.
            let taker = finder.iter().chain(&members).find_map(|member| {
                let held = self.held.get(member)?;
                let items = objectives::consumed_items(&squares[*square].objective, held, &tags);
                (!items.is_empty()).then(|| (*member, held, items))
            });
            if let Some((member, held, items)) = taker {
                let from = player_name(&*host, member);
                self.queue_consume(host, &from, held, &items);
            }
        }
        let keys: Vec<(usize, String)> = claimed
            .iter()
            .chain(&removed)
            .filter_map(|&square| Some((square, self.cards.get(index)?.squares.get(square)?.item.clone())))
            .collect();
        for (square, key) in &keys {
            let (label, label_key) = square_label(&squares[*square].objective, key, &*host);
            let (shown, hidden) = if claimed.contains(square) {
                let finder = texts::team_symbol_name(team, &name, self.teams.members(team).len());
                (texts::objective_captured(&finder, &label), texts::hidden_item_captured(&finder))
            } else {
                (texts::item_lost(team_name(team), &label, String::new()), texts::hidden_item_lost(team_name(team)))
            };
            let (shown, hidden) = (self.scoring_line(shown, team, 0), self.scoring_line(hidden, team, 0));
            let shown = match label_key {
                Some(label_key) => shown.with_arg_key(1, label_key),
                None => {
                    let mut shown = shown;
                    shown.arg_keys.iter_mut().for_each(|arg| *arg = None);
                    shown
                }
            };
            let picture = feed_picture(host, team, &squares, *square, &tags);
            self.feed_item(host, team, !claimed.contains(square), picture, &shown, &hidden);
        }
        self.send_tiles_after_find(host, team);
        self.send_lost(host, team, removed.len());
        if !claimed.is_empty() {
            self.send_score_to_all(host, team);
        }
        self.announce_lines(host, team, &standing);
        self.check_goals(host);
        self.announce_leader(host, &standing);
        self.save_playing(host);
    }

    /// Scores every team's card: the poll of [`OBJECTIVE_POLL_TICKS`]. The original scores each tick, so an item
    /// already held counts when its square appears (a new card, replaced goals) with no change of the inventory.
    fn poll_objectives(&mut self, host: &mut dyn ServerHost) {
        let teams: Vec<String> = self.round_teams().into_iter().map(str::to_string).collect();
        for team in teams {
            if self.game.status() != GameStatus::Playing {
                break;
            }
            if self.card_objectives(self.card_index_of(&team)).is_some() {
                self.apply_objectives(host, None, &team);
            } else if self.teams.members(&team).iter().any(|member| self.reported.contains(member)) {
                self.score_team(host, None, &team);
            }
        }
    }

    /// Adds the squares whose items `held` holds to the team's seen squares. Returns whether any square was new.
    fn record_seen(&mut self, team: &str, held: &HashMap<String, u32>) -> bool {
        let Some(card) = self.card_of(team) else { return false };
        let holding: Vec<usize> = card
            .squares
            .iter()
            .enumerate()
            .filter(|(_, square)| held.get(&square.item).copied().unwrap_or(0) >= 1)
            .map(|(index, _)| index)
            .collect();
        let seen = self.seen.entry(team.to_string()).or_default();
        let before = seen.len();
        hidden_consume::record_seen(seen, &holding);
        seen.len() != before
    }

    /// Consume items: the items a team captured with this inventory are taken from the capturing player (`name`), one
    /// `clear` per square. Nothing when the mode is off, or in inventory mode (see `hidden_consume::consume_on_score`).
    /// Outside Lobby Mode nothing is ever taken.
    fn queue_consume(&self, host: &mut dyn ServerHost, name: &str, held: &HashMap<String, u32>, items: &[String]) {
        if !self.rules.hidden_consume.consume_items {
            return;
        }
        let mut stacks: Vec<HeldStack> = held
            .iter()
            .map(|(item, &count)| HeldStack { item: item.clone(), count, bingo_ignore: false, nested: Vec::new() })
            .collect();
        let inventory = self.rules.mode.inventory();
        for item in items {
            for (taken, count) in hidden_consume::consume_on_score(&mut stacks, item, 1, self.rules.hidden_consume, inventory, self.options.lobby_mode) {
                host.command(&format!("clear {name} {taken} {count}"));
            }
        }
    }

    /// After a find: each player gets the tiles of the cards they view. Only the finding team's card is flagged to
    /// notify.
    fn send_tiles_after_find(&self, host: &mut dyn ServerHost, finder: &str) {
        let online = host.players();
        for player in &online {
            for team in self.viewed_teams(&online, player.uuid) {
                if let Some(tiles) = self.tiles_for(&*host, team, team == finder) {
                    send(host, player.uuid, tiles);
                }
            }
        }
    }

    /// The score of one team, to everyone online. Only members of that team are "on the team" for their own view.
    fn send_score_to_all(&self, host: &mut dyn ServerHost, team: &str) {
        let score = self.score(team);
        for player in host.players() {
            let on_team = self.teams.team_of(player.uuid) == Some(team);
            send(host, player.uuid, wire::score_update(on_team, team, score.clone()));
        }
    }

    /// One `scored_item_lost` per square a team lost, to its own players (`ScoreUpdateService.sendItemLost`): their
    /// client plays the lost sound. A loss sends no score packet, which would play a capture sound.
    fn send_lost(&self, host: &mut dyn ServerHost, team: &str, squares: usize) {
        for player in host.players() {
            if self.teams.team_of(player.uuid) == Some(team) {
                for _ in 0..squares {
                    send(host, player.uuid, wire::item_lost());
                }
            }
        }
    }

    /// The end-screen ranking in the order of `ScoreRankingService`: the teams that finished first, then by cards, lines and
    /// items, a tie sharing its place. A team that finished has the time it took; one that did not has none (`DNF`),
    /// except in infinite mode, where every team has the game's duration.
    fn ranking(&self) -> Vec<ScoreRanking> {
        let teams = self.sidebar_teams(&[]);
        let infinite = self.rules.win_condition == WinCondition::Infinite;
        super::sidebar::ranked(&teams)
            .into_iter()
            .map(|(place, team)| ScoreRanking {
                index: place as i32,
                key: team.key.clone(),
                name: Text::plain(team_name(&team.key)),
                score: self.score(&team.key),
                duration: match team.finished {
                    _ if infinite => Some(java_duration(self.game.elapsed_ms())),
                    Some(ms) => Some(java_duration(ms)),
                    None => None,
                },
            })
            .collect()
    }

    /// The boss bar of each team member online, every 10 ticks of play (`BossBarController`): the time left (or that
    /// there is no limit) and the goal. The bar empties as a time limit runs, and stays empty without one.
    fn send_boss_bars(&mut self, host: &mut dyn ServerHost) {
        let (progress, time) = match self.game.remaining_ms() {
            Some(remaining) => {
                let total = remaining + self.game.elapsed_ms();
                if total <= 0 {
                    return;
                }
                let time = match remaining {
                    0 => "(Game Over)".to_string(),
                    left => texts::duration_text(left),
                };
                ((remaining as f32 / total as f32).clamp(0.0, 1.0), time)
            }
            None => (0.0, "(No Time Limit)".to_string()),
        };
        let goal = super::sidebar::english(&[super::sidebar::goal_part(&self.sidebar_facts(&host.players()))]);
        let title = texts::bossbar_title(&time, &goal).render();
        let online: Vec<u128> = host.players().iter().map(|player| player.uuid).collect();
        for key in self.round_teams() {
            let id = format!("bingo:{key}");
            for member in self.teams.members(key) {
                // A player who sent no settings sees the bar; one who turned `bossbar` off does not.
                let wants = self.settings.get(&member).map_or(true, |settings| settings.bossbar);
                if online.contains(&member) && wants {
                    host.boss_bar(member, &id, &title, progress, true);
                    self.boss_bars.insert((member, id.clone()));
                }
            }
        }
    }

    fn hide_boss_bars(&mut self, host: &mut dyn ServerHost) {
        for (player, id) in std::mem::take(&mut self.boss_bars) {
            host.boss_bar(player, &id, "", 0.0, false);
        }
    }

    /// Team chat is on now: the option is on and the game is Starting or Playing (`chat.rs`).
    pub fn team_chat_on(&self) -> bool {
        self.rules.team_chat && matches!(self.game.status(), GameStatus::Starting | GameStatus::Playing)
    }

    /// Where a chat line of `sender` goes during team chat, and the line (`chat.rs`).
    pub fn team_chat_route(&self, online: &[Player], sender: u128, message: &str) -> super::chat::Routed {
        let name = online.iter().find(|player| player.uuid == sender).map_or("", |player| player.name.as_str());
        let roster: Vec<(u128, Option<&str>)> = online.iter().map(|player| (player.uuid, self.teams.team_of(player.uuid))).collect();
        super::chat::route(name, self.teams.team_of(sender), &roster, message)
    }

    /// The sidebar's lines (`sidebar.rs`), or `None` when the sidebar is off in the options. `online` is who is online:
    /// the lobby's ready count and the name of a team's only player.
    pub fn sidebar_rows(&self, online: &[Player]) -> Option<Vec<super::sidebar::Row>> {
        self.rules.sidebar.then(|| super::sidebar::rows(&self.sidebar_facts(online)))
    }

    /// The colours of the teams with members, whose players see the sidebar outside Lobby Mode (`Shown::update_for_teams`).
    pub fn sidebar_colors(&self) -> Vec<String> {
        self.teams.teams().into_iter().filter_map(teams::preset).map(|preset| preset.color.to_ascii_lowercase()).collect()
    }

    /// The teams that play, as the sidebar shows them, in preset order: names, colours, symbols, scores and finish times.
    fn sidebar_teams(&self, online: &[Player]) -> Vec<super::sidebar::Standing> {
        self.round_teams()
            .into_iter()
            .filter_map(|key| {
                let preset = teams::preset(key)?;
                let score = self.score(key);
                let player = match self.teams.members(key).as_slice() {
                    [only] => online.iter().find(|player| player.uuid == *only).map(|player| player.name.clone()),
                    _ => None,
                };
                Some(super::sidebar::Standing {
                    key: key.to_string(),
                    name: preset.name.to_string(),
                    color: preset.color.to_ascii_lowercase(),
                    symbol: Some(preset.symbol.to_string()),
                    player,
                    items: score.items,
                    lines: score.lines,
                    cards: score.cards,
                    finished: self.finished.get(key).map(|&ms| ms as i64),
                })
            })
            .collect()
    }

    fn sidebar_facts(&self, online: &[Player]) -> super::sidebar::Facts {
        use super::sidebar::{Clock, Features, Phase};
        let phase = match self.game.status() {
            GameStatus::Pregame => Phase::Lobby,
            GameStatus::Starting | GameStatus::Playing => Phase::Live,
            GameStatus::Postgame => Phase::Over,
        };
        let clock = match phase {
            Phase::Lobby => match self.game.time_limit_secs() {
                Some(secs) => Clock::Limit(i64::from(secs) * 1000),
                None => Clock::NoLimit,
            },
            Phase::Over => Clock::NoLimit,
            Phase::Live => match self.game.remaining_ms() {
                Some(ms) => Clock::Left(ms),
                None => Clock::Elapsed(self.game.elapsed_ms()),
            },
        };
        let teams = self.sidebar_teams(online);
        let (ready_up, countdown) = match phase {
            // Outside Lobby Mode there is no ready timer to tell of.
            Phase::Lobby if self.options.lobby_mode => {
                let online_ids: Vec<u128> = online.iter().map(|player| player.uuid).collect();
                let (ready_up, countdown) = self.ready.sidebar_lines(&online_ids);
                (ready_up, Some(countdown))
            }
            _ => (None, None),
        };
        let end = match phase {
            Phase::Over => self.sidebar_end.clone(),
            _ => None,
        };
        // The cards still to play after this one (`remainingCards`): a team's own wins are taken off when one team plays.
        let more_cards = match self.rules.win_condition {
            WinCondition::Cards(cards) => {
                let won = match teams.as_slice() {
                    [only] => self.completions.get(only.key.as_str()).map_or(0, |list| {
                        list.iter().filter(|(_, is_winner)| *is_winner).count() as i32
                    }),
                    _ => 0,
                };
                let more = (cards as i32 - 1 - won).max(0);
                (more > 0).then_some(more)
            }
            WinCondition::Infinite | WinCondition::ReplaceGoals => None,
        };
        super::sidebar::Facts {
            phase,
            mode: self.rules.mode,
            hidden_items: self.rules.hidden_consume.hidden_items,
            consume_items: self.rules.hidden_consume.consume_items,
            replace_goals: self.rules.win_condition == WinCondition::ReplaceGoals,
            features: Features {
                elytra: self.rules.elytra,
                night_vision: self.rules.night_vision,
                keep_inventory: self.rules.keep_inventory,
                pvp: self.rules.pvp,
            },
            goal: self.rules.goal,
            infinite: self.rules.win_condition == WinCondition::Infinite,
            more_cards,
            multi_card: match self.rules.win_condition {
                WinCondition::Cards(cards) => cards > 1,
                WinCondition::Infinite => true,
                WinCondition::ReplaceGoals => false,
            },
            clock,
            teams,
            ready_up,
            countdown,
            end,
        }
    }

    /// A command run by a button of the lobby panel or menu. Every button emits `OptionsChangedEvent` in the original
    /// (`Button.kt`), which resets the ready countdown; the typed `shuffleteams` does not, so the shuffle button's reset
    /// is made here (the other buttons' commands reset it themselves).
    pub fn button_command(&mut self, host: &mut dyn ServerHost, player: u128, line: &str) -> String {
        let reply = self.command(host, Some(player), line);
        if line.starts_with("shuffleteams") && self.is_pregame() {
            self.options_changed(host);
        }
        reply
    }

    /// `/bingo status`: the state of the game, then one line per team that plays.
    fn status_text(&self) -> String {
        let mut lines = vec![format!("Status: {:?}.", self.game.status())];
        if let Some(remaining_ms) = self.game.remaining_ms() {
            lines[0].push_str(&format!(" Time left: {} s.", remaining_ms / 1000));
        }
        for key in self.round_teams() {
            let score = self.score(key);
            lines.push(format!(
                "{}: {} players, {} items, {} lines",
                team_name(key),
                self.teams.members(key).len(),
                score.items,
                score.lines
            ));
        }
        lines.join("\n")
    }

    /// `/bingo shuffleteams <n>`: deals the online players into `n` teams. Those whose team changes lose their ready flag.
    fn shuffle_teams(&mut self, host: &mut dyn ServerHost, count: usize) -> String {
        if !self.is_pregame() {
            return "Teams can be changed only before the game starts.".to_string();
        }
        let online: Vec<u128> = host.players().iter().map(|player| player.uuid).collect();
        let mut teams = self.teams.clone();
        if let Err(error) = teams.shuffle(&online, count, &mut self.rng) {
            return error;
        }
        let before = std::mem::replace(&mut self.teams, teams);
        for &player in &online {
            if before.team_of(player) != self.teams.team_of(player) {
                self.team_moved(host, player);
            }
        }
        self.send_ready_updates(host);
        self.say(texts::shuffle_success())
    }

    /// `/bingo join <team>`: the player joins the team, leaving their old one or the spectators.
    fn join_team(&mut self, host: &mut dyn ServerHost, player: Option<u128>, team: &str) -> String {
        let Some(player) = player else {
            return "Only a player can join a team.".to_string();
        };
        // `/join spectators` (JoinCommand.SPECTATORS) is the spectator command.
        if team == "spectators" {
            return match self.game.status() {
                GameStatus::Playing => self.leave_to_spectate(host, player),
                _ => self.become_spectator(host, Some(player)),
            };
        }
        if self.game.status() == GameStatus::Playing {
            // `JoinCommand`: once the game has started only `command.join_player` (operators) may join a team.
            if !host.is_operator(player) {
                return self.say(texts::join_game_started());
            }
            return self.join_midgame(host, player, team);
        }
        if self.game.status() != GameStatus::Pregame {
            return "Teams can be changed only before the game starts.".to_string();
        }
        let before = self.teams.team_of(player);
        // Changing teams keeps the ready flag (`ReadyController.onChangeTeam` only un-readies a player who left their team).
        if self.teams.join(player, team).is_err() {
            return self.say(texts::team_does_not_exist(team));
        }
        if before != self.teams.team_of(player) {
            self.sync_team(host, player);
        }
        self.send_ready_updates(host);
        host.play_sound(player, super::lobby_scene::SOUND_TEAM_CHANGED);
        let name = player_name(&*host, player);
        self.say(texts::joined_team(&name, team_name(team)))
    }

    /// `/join <team> <player>` (operators): moves another online player, who is told; the caller gets the answer.
    fn join_other(&mut self, host: &mut dyn ServerHost, caller: Option<u128>, team: &str, name: &str) -> String {
        let Some(target) = host.players().into_iter().find(|p| p.name.eq_ignore_ascii_case(name)) else {
            return format!("{name} is not online.");
        };
        let spectators = team == "spectators";
        match self.game.status() {
            GameStatus::Pregame if spectators => {
                self.become_spectator(host, Some(target.uuid));
            }
            GameStatus::Pregame => {
                if self.teams.join(target.uuid, team).is_err() {
                    return self.say(texts::team_does_not_exist(team));
                }
                self.send_ready_updates(host);
            }
            GameStatus::Playing if spectators => {
                self.leave_to_spectate(host, target.uuid);
            }
            GameStatus::Playing => {
                let answer = self.join_midgame(host, target.uuid, team);
                if self.teams.team_of(target.uuid) != teams::preset(team).map(|preset| preset.key) {
                    return answer;
                }
            }
            _ => return "Teams can be changed only before or during the game.".to_string(),
        }
        let line = if spectators {
            texts::joined_spectators(&target.name)
        } else {
            texts::joined_team(&target.name, team_name(team))
        };
        if caller != Some(target.uuid) {
            if self.game.status() == GameStatus::Pregame && !spectators {
                self.team_moved(host, target.uuid);
            } else {
                self.tell_team_change(host, target.uuid);
            }
        }
        self.say(line)
    }

    /// A player moved by someone else (a shuffle, an operator) gets the new team on the server and is told of it.
    fn team_moved(&mut self, host: &mut dyn ServerHost, player: u128) {
        self.sync_team(host, player);
        self.tell_team_change(host, player);
    }

    /// `You have been moved to ...` (`TeamService.joinTeam` and `joinSpectators`).
    fn tell_team_change(&self, host: &mut dyn ServerHost, player: u128) {
        let line = match self.teams.team_of(player) {
            Some(key) => texts::team_changed(&format!("[{} Team]", teams::preset(key).map_or(key, |preset| preset.name))),
            None => texts::moved_to_spectators(),
        };
        host.tell_line(player, &line);
    }

    /// Keeps the server's team list in step with the player's team, so their name is coloured in the lobby too (the
    /// original puts them on the vanilla team as they join, `TeamService.joinTeam`).
    fn sync_team(&mut self, host: &mut dyn ServerHost, player: u128) {
        // `GameMessageController`: a team change clears the player's feed and sends it again.
        let (path, payload) = feed::clear();
        host.send(player, path, payload);
        self.feed.request_resend(player);
        let name = player_name(&*host, player);
        match self.teams.team_of(player) {
            Some(key) => {
                self.add_server_team(host, key);
                host.command(&format!("team join {key} {name}"));
            }
            None => host.command(&format!("team leave {name}")),
        }
    }

    /// Adds a team to the server's team list with its colour, once until the reset removes it.
    fn add_server_team(&mut self, host: &mut dyn ServerHost, key: &str) {
        if self.added_teams.iter().any(|added| added == key) {
            return;
        }
        host.command(&format!("team add {key}"));
        let color = teams::preset(key).map_or("WHITE", |preset| preset.color).to_ascii_lowercase();
        host.command(&format!("team modify {key} color {color}"));
        self.added_teams.push(key.to_string());
    }

    /// The teams of the round, in preset order: those with members, and those that started it and are empty now (the
    /// original keeps a preset team that everyone left, with its score).
    fn round_teams(&self) -> Vec<&'static str> {
        let with_members = self.teams.teams();
        teams::PRESETS
            .iter()
            .map(|preset| preset.key)
            .filter(|key| with_members.contains(key) || self.progress.contains_key(*key))
            .collect()
    }

    /// `/bingo spectator` and `join spectators`: the player leaves their team and watches, before the game or during it.
    fn become_spectator(&mut self, host: &mut dyn ServerHost, player: Option<u128>) -> String {
        let status = self.game.status();
        if !matches!(status, GameStatus::Pregame | GameStatus::Playing) {
            return "Teams can be changed only before or during the game.".to_string();
        }
        let Some(player) = player else {
            return "Only a player can become a spectator.".to_string();
        };
        let was_on_team = self.teams.team_of(player).is_some();
        self.teams.spectate(player);
        if was_on_team {
            self.sync_team(host, player);
        }
        if status == GameStatus::Playing {
            // `PlayerController.updateGameMode` of a player who left the game.
            if self.options.lobby_mode {
                let name = player_name(&*host, player);
                host.command(&format!("gamemode spectator {name}"));
            }
            self.send_round(host, player);
            self.save_playing(host);
        } else {
            if was_on_team {
                self.ready.set_ready(player, false);
            }
            self.send_ready_updates(host);
        }
        "You are now a spectator.".to_string()
    }

    /// `/bingo ready`: toggles the caller's ready flag.
    fn toggle_ready(&mut self, host: &mut dyn ServerHost, player: Option<u128>) -> String {
        if !matches!(self.game.status(), GameStatus::Pregame | GameStatus::Postgame) {
            return "Ready is possible only before and after a game.".to_string();
        }
        let Some(player) = player else {
            return "Only a player can ready up.".to_string();
        };
        if self.game.status() == GameStatus::Postgame {
            let current = self.post.current(&self.votes, &self.vote_order);
            let leading = self.post.leading(&self.votes, &self.vote_order);
            let ready = leading.is_none() || self.votes.get(&player).copied() != leading;
            return self.postgame_answer(host, player, ready.then_some(current));
        }
        let ready = !self.ready.is_ready(player);
        match self.set_player_ready(host, player, ready) {
            Ok(()) => {
                let name = player_name(&*host, player);
                self.say(if ready { texts::ready_true(&name) } else { texts::ready_false(&name) })
            }
            Err(line) => self.say(line),
        }
    }

    /// `ReadyService.setReady` before the game: a player must be on a team or a spectator (or be alone), a ready press
    /// starts a countdown that is not running when the start rules hold, and it is refused while none runs. An operator
    /// who takes their ready back clears everyone's.
    fn set_player_ready(&mut self, host: &mut dyn ServerHost, player: u128, ready: bool) -> Result<(), Line> {
        if !self.options.lobby_mode {
            return Err(texts::ready_not_running());
        }
        let players = host.players();
        let chosen = self.teams.team_of(player).is_some() || self.teams.is_spectator(player);
        if !chosen && players.len() != 1 {
            return Err(texts::ready_not_on_team("/join spectators"));
        }
        let online: Vec<u128> = players.iter().map(|p| p.uuid).collect();
        if ready {
            let eligible = self.lobby_start_eligible(&players);
            self.ready.start_on_ready(&online, eligible);
        }
        if !self.ready.is_running() {
            return Err(texts::ready_not_running());
        }
        self.ready.set_ready(player, ready);
        if !ready && host.is_operator(player) {
            for &other in &online {
                self.ready.set_ready(other, false);
            }
        }
        self.send_ready_updates(host);
        Ok(())
    }

    /// Whether the lobby's countdown may run now (`ReadyService.isConditionSatisfied`): every player who is not a
    /// spectator is on a team, the teams plan, and no lockout warning stops the start.
    fn lobby_start_eligible(&self, players: &[Player]) -> bool {
        let waiting = players
            .iter()
            .any(|p| self.teams.team_of(p.uuid).is_none() && !self.teams.is_spectator(p.uuid));
        if waiting {
            return false;
        }
        match self.plan_start(players, false) {
            Ok(teams) => self.lockout_warning(&teams).is_none(),
            Err(_) => false,
        }
    }

    /// `/bingo ready cancel`: stops the ready timer and keeps it from starting again until someone is ready.
    fn cancel_ready(&mut self, host: &mut dyn ServerHost) -> String {
        match self.game.status() {
            GameStatus::Pregame => {
                self.ready.cancel();
                self.send_ready_updates(host);
            }
            GameStatus::Postgame => {
                if self.post.running {
                    self.post.reset();
                    self.post.cancelled = true;
                    self.votes.clear();
                    self.vote_order.clear();
                }
                self.send_vote_updates(host);
            }
            _ => return "The ready timer can be cancelled only before or after a game.".to_string(),
        }
        self.say(texts::ready_cancelled())
    }

    /// `/bingo timelimit <minutes|off>`, in Pregame or Playing (`OptionsService.setTimeLimit`). During play the minutes
    /// are the time left, so the time already played is added, and the reset puts back the minutes alone. Turning the
    /// limit off during play records nothing to put back.
    fn set_time_limit(&mut self, host: &mut dyn ServerHost, minutes: Option<u32>) -> String {
        if !matches!(self.game.status(), GameStatus::Pregame | GameStatus::Playing) {
            return "The time limit can be changed only in Pregame or Playing.".to_string();
        }
        let secs = minutes.map(|minutes| i32::try_from(minutes.saturating_mul(60)).unwrap_or(i32::MAX));
        let playing = self.game.status() == GameStatus::Playing;
        // Whole seconds, rounded up, so the time left is never under what was asked for.
        let played = if playing { i32::try_from((self.game.elapsed_ms() + 999) / 1000).unwrap_or(i32::MAX) } else { 0 };
        self.game.set_time_limit(secs.map(|secs| secs.saturating_add(played)));
        if playing && secs.is_some() {
            self.time_limit_restore = Some(secs);
        }
        send_all(host, self.game_status());
        if self.is_pregame() {
            self.options_changed(host);
        }
        self.save_playing(host);
        self.save_options(host);
        self.say(texts::time_limit_changed(secs))
    }

    /// `/bingo stats`: the caller's statistics, all time and this month, from the history.
    fn stats(&self, host: &dyn ServerHost, player: Option<u128>) -> String {
        let Some(player) = player else {
            return "Only a player has statistics.".to_string();
        };
        self.stats_of(host, player)
    }

    /// `/bingo stats <player>` (operators): the statistics of an online player.
    fn stats_of_player(&self, host: &dyn ServerHost, name: &str) -> String {
        match host.players().into_iter().find(|player| player.name.eq_ignore_ascii_case(name)) {
            Some(player) => self.stats_of(host, player.uuid),
            None => format!("No player named {name} is online."),
        }
    }

    /// The `bingo stats` text of one player: all time, then this month.
    fn stats_of(&self, host: &dyn ServerHost, uuid: u128) -> String {
        let month = stats::year_month(host.now_ms());
        stats::summary_text(
            &player_name(host, uuid),
            &stats::totals(&self.history, uuid, None),
            &stats::totals(&self.history, uuid, Some(month)),
        )
    }

    /// The end screen's numbers for `viewer` (`None`: the game-wide part only), from the round that just ended, which is
    /// the last history entry. Empty when there is none.
    fn end_stats(&self, viewer: Option<u128>) -> stats::EndStats {
        match self.history.split_last() {
            Some((game, prior)) => stats::end_stats(prior, game, viewer),
            None => stats::EndStats::default(),
        }
    }

    /// Records the finished game: one line in the history file, and in memory for `stats`.
    fn record_game(&mut self, host: &mut dyn ServerHost, winner: Option<&str>) {
        let ended_at_ms = host.now_ms();
        let players = host.players();
        let teams = self
            .teams
            .teams()
            .into_iter()
            .map(|key| {
                let score = self.score(key);
                HistoryTeam { key: key.to_string(), name: team_name(key).to_string(), items: score.items, lines: score.lines, won: winner == Some(key) }
            })
            .collect();
        // The roster: everyone on a team at the end, online or not. A name that is not online comes from the history.
        let mut roster = Vec::new();
        for key in self.round_teams() {
            for uuid in self.teams.members(key) {
                let name = match players.iter().find(|player| player.uuid == uuid) {
                    Some(player) => player.name.clone(),
                    None => self
                        .history
                        .iter()
                        .rev()
                        .flat_map(|entry| entry.players.iter())
                        .find(|known| known.uuid == uuid)
                        .map_or_else(|| "A player".to_string(), |known| known.name.clone()),
                };
                let items = self.captures.items(uuid) as i32;
                roster.push(HistoryPlayer { uuid, name, team: key.to_string(), items });
            }
        }
        let entry = HistoryEntry {
            id: (u128::from(self.seed) << 64) | ended_at_ms.max(0) as u128,
            ended_at_ms,
            duration_ms: self.game.elapsed_ms(),
            winner: winner.map(str::to_string),
            forfeit: self.forfeit,
            teams,
            players: roster,
            rules: Some(stats::rules_key(&self.rules)),
        };
        host.append_line(HISTORY_FILE, &store::entry_to_line(&entry));
        self.history.push(entry);
    }

    /// `/bingo reroll`: a new seed for the card the game will start with, drawn from the shuffle generator. Only before the
    /// game starts (there is no card to redraw before that: the native lobby shows none). The seed is not saved, as the
    /// round's seed is not saved outside a game in progress.
    fn reroll(&mut self, host: &mut dyn ServerHost, player: Option<u128>) -> String {
        if !self.is_pregame() {
            return "The card can be rerolled only before the game starts.".to_string();
        }
        self.seed = self.rng.next_u64();
        self.options_changed(host);
        if let Some(player) = player {
            self.reroll_effect(host, player);
        }
        "Card re-rolled.".to_string()
    }

    /// The reroll's sound, or its spam, for the player (`CardReroll.kt`): a repeat within a second plays the primed TNT.
    fn reroll_effect(&mut self, host: &mut dyn ServerHost, player: u128) {
        let effect = self.reroll_spam.reroll(std::time::Instant::now(), false);
        let name = player_name(&*host, player);
        match effect {
            Effect::Quiet => {}
            Effect::Sound { volume, pitch } => host.command(&reroll_spam::sound_command(&name, volume, pitch)),
            // The spam summons primed TNT: never where it could break something of the players'.
            Effect::Spam if !self.options.lobby_mode => {}
            Effect::Spam => {
                for line in reroll_spam::spam_commands(&name, reroll_spam::random_unit) {
                    host.command(&line);
                }
            }
        }
    }

    /// The options changed before the game: the ready countdown starts over with nobody ready (`ReadyController`'s
    /// `onChangeOptions`, which every button of the panel emits).
    fn options_changed(&mut self, host: &mut dyn ServerHost) {
        self.ready.clear();
        self.send_ready_updates(host);
    }

    /// Changes one round rule. Only before the game starts.
    fn set_rule(&mut self, host: &mut dyn ServerHost, change: impl FnOnce(&mut Options), what: &str) -> String {
        if !self.is_pregame() {
            return format!("The {what} can be changed only before the game starts.");
        }
        change(&mut self.rules);
        self.save_options(host);
        self.options_changed(host);
        self.options_text()
    }

    /// A rule the original also changes while the game is played (`hasConfigureGame`: Pregame or Playing). In play
    /// it takes effect at once: the game rules are written (`GameRuleController`) and the end is checked again.
    fn set_live_rule(&mut self, host: &mut dyn ServerHost, change: impl FnOnce(&mut Options), what: &str) -> String {
        if self.game.status() != GameStatus::Playing {
            return self.set_rule(host, change, what);
        }
        let before = self.rules.clone();
        change(&mut self.rules);
        self.save_options(host);
        let answer = self.options_text();
        if self.options.lobby_mode && before.pvp != self.rules.pvp {
            host.set_game_rule("pvp", self.rules.pvp);
        }
        if self.options.lobby_mode && before.keep_inventory != self.rules.keep_inventory {
            host.set_game_rule("keep_inventory", self.rules.keep_inventory);
        }
        // Turned off in play, the gear goes at once (`toggleElytra`).
        if self.options.lobby_mode && before.elytra && !self.rules.elytra {
            self.take_elytra_gear(host);
        }
        if before.end_when != self.rules.end_when || before.stalemate != self.rules.stalemate {
            self.check_goals(host);
        }
        self.save_playing(host);
        answer
    }

    /// `/bingo options`: the rules of the round.
    fn options_text(&self) -> String {
        let goal = match self.rules.goal {
            Goal::Lines(n) => format!("{n} line(s)"),
            Goal::Items(n) => format!("{n} item(s)"),
            Goal::FullCard => "full card".to_string(),
        };
        let mode = match self.rules.mode {
            Mode::Standard => "standard",
            Mode::Inventory => "inventory",
            Mode::Lockout => "lockout",
            Mode::LockoutInventory => "lockout, inventory",
        };
        let end = match self.rules.end_when {
            EndWhen::Never => "never".to_string(),
            EndWhen::FirstWin => "first win".to_string(),
            EndWhen::TeamsWin(n) => format!("{n} teams win"),
            EndWhen::AllWin => "all teams win".to_string(),
        };
        let on = |value: bool| if value { "on" } else { "off" };
        // The end is named only when it is not the default, as the original's summary does.
        let end = if self.rules.end_when == EndWhen::FirstWin { String::new() } else { format!(" End: {end}.") };
        let mut text = format!(
            "Goal: {goal}. Mode: {mode}.{end} PvP: {}. Keep inventory: {}. Elytra: {}. Night vision: {}. Spawn distance: {} chunks.",
            on(self.rules.pvp),
            on(self.rules.keep_inventory),
            on(self.rules.elytra),
            on(self.rules.night_vision),
            self.rules.spawn_distance
        );
        // The time limit is named only when one is set, as the original's summary does (`Time Limit: 1h 30m`).
        if let Some(minutes) = self.time_limit_minutes() {
            text.push_str(&format!(" Time limit: {}h {:02}m.", minutes / 60, minutes % 60));
        }
        if !self.rules.preview_card {
            text.push_str(" Preview card: off.");
        }
        // The win condition and the stalemate behaviour are named only when they are not the defaults.
        if self.rules.win_condition != WinCondition::default() {
            let win = match self.rules.win_condition {
                WinCondition::Cards(n) => format!("{n} cards"),
                WinCondition::Infinite => "infinite".to_string(),
                WinCondition::ReplaceGoals => "replace goals".to_string(),
            };
            text.push_str(&format!(" Win: {win}."));
        }
        if self.rules.stalemate != StalemateBehavior::default() {
            let behaviour = match self.rules.stalemate {
                StalemateBehavior::EndGame => "end game",
                StalemateBehavior::RerollCard => "reroll card",
                StalemateBehavior::Nothing => "do nothing",
            };
            text.push_str(&format!(" Stalemate: {behaviour}."));
        }
        // The difficulty and the auto shuffle are named only when they are not the defaults.
        if self.rules.tier_counts != card_gen::DEFAULT_DISTRIBUTION {
            text.push_str(&format!(" Difficulty: {}.", difficulty::describe(self.rules.tier_counts)));
        }
        if self.rules.team_auto_shuffle {
            text.push_str(&format!(" Auto shuffle: on, {} teams.", self.rules.team_count));
        }
        // The advanced squares are named only when on, as the other rules that are off by default.
        if self.rules.objectives {
            text.push_str(" Objectives: on.");
        }
        text
    }

    /// `/bingo vote` (the original's `/ready next_round|keep_playing|lobby`): only in Postgame.
    fn vote(&mut self, host: &mut dyn ServerHost, player: u128, choice: VoteChoice) -> String {
        if self.game.status() != GameStatus::Postgame {
            return "Voting is possible only after the game ends.".to_string();
        }
        self.postgame_answer(host, player, Some(choice))
    }

    /// Sets the player's vote (`None` takes it back) and words the answer: ready or not, or the action it carried out.
    fn postgame_answer(&mut self, host: &mut dyn ServerHost, player: u128, choice: Option<VoteChoice>) -> String {
        let name = player_name(&*host, player);
        match self.set_postgame_vote(host, player, choice) {
            Ok(Some(done)) => done,
            Ok(None) => self.say(if choice.is_some() { texts::ready_true(&name) } else { texts::ready_false(&name) }),
            Err(line) => self.say(line),
        }
    }

    /// `ReadyService.setReady` after the game: a vote starts the countdown, an operator's vote is the pending one for
    /// everybody and drops the other votes, and a countdown that this empties runs at once. Returns what the countdown
    /// carried out, if it ran.
    fn set_postgame_vote(
        &mut self,
        host: &mut dyn ServerHost,
        player: u128,
        choice: Option<VoteChoice>,
    ) -> Result<Option<String>, Line> {
        if !self.options.lobby_mode {
            return Err(texts::ready_not_running());
        }
        if choice.is_some() && !self.post.running {
            self.post.running = true;
            self.post.elapsed_ms = 0;
            self.post.cancelled = false;
        }
        if !self.post.running {
            return Err(texts::ready_not_running());
        }
        match choice {
            Some(choice) => {
                self.votes.insert(player, choice);
                if !self.vote_order.contains(&choice) {
                    self.vote_order.push(choice);
                }
            }
            None => {
                self.votes.remove(&player);
            }
        }
        if host.is_operator(player) {
            self.post.operator = choice;
            for other in host.players() {
                if self.votes.get(&other.uuid).copied() != choice {
                    self.votes.remove(&other.uuid);
                }
            }
        }
        let done = self.run_due_vote(host);
        if done.is_none() {
            self.send_vote_updates(host);
        }
        Ok(done)
    }

    /// One tick of the postgame countdown: it starts once someone online is ready (`nextRoundWhenReadyWaitsForFirstVote`),
    /// counts, and carries out the pending vote when it runs out.
    fn tick_postgame(&mut self, host: &mut dyn ServerHost) {
        if !self.post.running {
            let leading = self.post.leading(&self.votes, &self.vote_order);
            let voted = host.players().iter().any(|p| leading.is_some() && self.votes.get(&p.uuid).copied() == leading);
            if !voted || self.post.cancelled {
                return;
            }
            self.post.running = true;
            self.post.elapsed_ms = 0;
        } else {
            self.post.elapsed_ms += TICK_MILLIS;
        }
        if self.run_due_vote(host).is_none() && self.ticks % 10 == 0 {
            self.send_vote_updates(host);
        }
    }

    /// Carries out the pending vote once the countdown has run out; `None` while it has time left.
    fn run_due_vote(&mut self, host: &mut dyn ServerHost) -> Option<String> {
        let online: Vec<u128> = host.players().iter().map(|p| p.uuid).collect();
        if !self.post.running || online.is_empty() || self.post.remaining_ms(&self.votes, &self.vote_order, &online) > 0 {
            return None;
        }
        let winner = self.post.current(&self.votes, &self.vote_order);
        self.post.reset();
        self.post.previous = Some(winner);
        Some(match winner {
            VoteChoice::NextRound => {
                // The original's NEXT_ROUND: reset the round, then start it at once, ignoring the warnings.
                // `STARTING_NEXT_ROUND` puts the teams of the last round back (`TeamController`); a return to the lobby does not.
                let teams = self.teams.clone();
                let events = self.game.reset();
                self.dispatch(host, events);
                self.teams = teams;
                match self.start_game(host, true, true) {
                    Ok(()) => self.say(texts::vote_starts_next_round()),
                    Err(error) => error,
                }
            }
            VoteChoice::KeepPlaying => self.resume(host),
            VoteChoice::ReturnToLobby => {
                let events = self.game.reset();
                self.dispatch(host, events);
                "The vote is over: back to the lobby.".to_string()
            }
        })
    }

    /// `/bingo resume`: Postgame back to Playing. A condition that would end the game again at once is turned off.
    fn resume(&mut self, host: &mut dyn ServerHost) -> String {
        if self.game.status() != GameStatus::Postgame {
            return "The game can be resumed only after it ends.".to_string();
        }
        if !self.auto_wins.is_empty() {
            return "A game won by a stalemate cannot be resumed.".to_string();
        }
        let ended_by_rule = if self.is_multi() {
            round_ends(self.rules.end_when, &self.rounds_view())
        } else {
            scoring::game_should_end(self.rules.end_when, self.reached.len(), self.round_teams().len())
        };
        let choice = self.resume_choice();
        let near_limit = resume::near_time_limit(self.game.remaining_ms());
        let limit_before = self.game.time_limit_secs();
        match self.game.resume(self.options.extend_secs) {
            Ok(mut events) => {
                if near_limit {
                    // `GameResumeService`: a limit near its end is extended by the "extend time" choice and removed by
                    // any other, until the reset.
                    self.time_limit_restore.get_or_insert(limit_before);
                    if choice != resume::Resume::IncreaseTimeLimit {
                        self.game.set_time_limit(None);
                        events.retain(|event| !matches!(event, Event::Timer { .. }));
                    }
                    host.broadcast_line(&texts::time_limit_changed(self.game.time_limit_secs()));
                    self.save_options(host);
                }
                self.resume_saved.get_or_insert((self.rules.end_when, self.rules.win_condition));
                match choice {
                    resume::Resume::IncreaseGoal { goal, .. } => {
                        // `RestoreGoal`: the goal the win was made for comes back at the reset.
                        self.resume_goal.get_or_insert(self.rules.goal);
                        self.rules.goal = goal;
                    }
                    resume::Resume::WaitUntilAllWin => self.rules.end_when = EndWhen::AllWin,
                    resume::Resume::InfiniteMode => self.rules.win_condition = WinCondition::Infinite,
                    resume::Resume::KeepPlaying if ended_by_rule => self.rules.end_when = EndWhen::Never,
                    resume::Resume::KeepPlaying | resume::Resume::IncreaseTimeLimit => {}
                }
                if std::mem::take(&mut self.stalemate_ended) {
                    self.resume_stalemate.get_or_insert(self.rules.stalemate);
                    self.rules.stalemate = StalemateBehavior::Nothing;
                }
                self.votes.clear();
                self.vote_order.clear();
                self.thawed = self.reached.clone();
                self.post.reset();
                self.post.previous = Some(VoteChoice::KeepPlaying);
                self.dispatch(host, events);
                self.save_playing(host);
                "The game continues.".to_string()
            }
            Err(error) => error.to_string(),
        }
    }

    /// What Keep Playing does now, from the finished teams and the time left (`GameResumeService.getResumeInfo`).
    fn resume_choice(&self) -> resume::Resume {
        resume::choose(resume::Situation {
            no_team_finished: self.finished.is_empty(),
            unfinished_teams: self.finished.len() < self.round_teams().len(),
            near_time_limit: resume::near_time_limit(self.game.remaining_ms()),
            // Only a team that has finished the round has a winning card whose goal can grow.
            winner_goal: (!self.finished.is_empty()).then_some(self.rules.goal),
            replace_goals: self.rules.win_condition == WinCondition::ReplaceGoals,
        })
    }

    /// `/bingo card`: opens the card of the caller's team.
    fn open_card(&self, host: &mut dyn ServerHost, player: Option<u128>) -> String {
        let Some(player) = player else {
            return "Only a player can open a card.".to_string();
        };
        // The original sends the open packet to every player, a player on no team too (no team key): the client then
        // opens the lobby preview card, as `CardViewService.openCard` does.
        send(host, player, wire::open_card(self.teams.team_of(player)));
        "Opening your card".to_string()
    }
}

/// A card as `card_value` writes it: its squares, each an item and a tier.
fn card_value(card: &Card) -> Value {
    Value::Array(card.squares.iter().map(|square| json!({ "item": square.item, "tier": square.tier.name() })).collect())
}

/// A card read from its squares, as `card_value` writes them.
fn parse_card(value: &Value) -> Result<Card, String> {
    let squares = value.as_array().ok_or("a card is not a list")?.iter().map(parse_square).collect::<Result<Vec<_>, _>>()?;
    if squares.len() != CARD_SQUARES {
        return Err(format!("a card has {CARD_SQUARES} squares, not {}", squares.len()));
    }
    Ok(Card { squares })
}

/// The chat line when a team completes a card: `Red completed card 1/2!`, or `Red completed card 1!` when the win has
/// no number of cards (`Infinite`).
fn completion_notice(round: &TeamRound, rules: &Rules) -> String {
    let name = team_name(&round.key);
    let done = round.count_cards();
    match rules.win.required_cards() {
        Some(total) => format!("{name} completed card {done}/{total}!"),
        None => format!("{name} completed card {done}!"),
    }
}

/// The reason the end's chat gives for a stalemate that ended the game.
fn stalemate_end_reason(cause: EndCause) -> Line {
    match cause {
        EndCause::Stalemate => texts::stalemate_reason(),
        EndCause::Lockout => texts::lockout_reason(),
        EndCause::ImpossibleGoal => texts::soft_locked_reason(),
    }
}

/// Frees the squares `team` owns among `lost` (lockout with inventory mode).
fn release_lockout(owners: &mut HashMap<usize, String>, team: &str, lost: &[usize]) {
    for square in lost {
        if owners.get(square).is_some_and(|owner| owner == team) {
            owners.remove(square);
        }
    }
}

/// The name of a goal as the warnings write it: `2 lines`, `6 items`, `full card`.
fn goal_text(goal: Goal) -> String {
    match goal {
        Goal::Lines(n) => texts::count_text(n, "line", "lines"),
        Goal::Items(n) => texts::count_text(n, "item", "items"),
        Goal::FullCard => "full card".to_string(),
    }
}

/// The chat line for a stalemate that ends the game.
fn stalemate_text(cause: EndCause) -> Line {
    match cause {
        EndCause::Stalemate => texts::stalemate_no_team_can_win(),
        EndCause::Lockout => texts::stalemate_lockout(),
        EndCause::ImpossibleGoal => texts::stalemate_impossible_goal(),
    }
}

/// A snapshot read and checked in full, ready to be applied to a session.
struct SavedGame {
    game: GameSnapshot,
    seed: u64,
    rules: Options,
    added_teams: Vec<String>,
    cards: Vec<Card>,
    card_started: Vec<u64>,
    team_card: BTreeMap<String, usize>,
    completions: BTreeMap<String, Vec<(usize, bool)>>,
    finished: BTreeMap<String, u64>,
    progress: BTreeMap<String, TeamProgress>,
    persistent: BTreeMap<String, TeamScore>,
    owners: Vec<HashMap<usize, String>>,
    seen: BTreeMap<String, Vec<usize>>,
    reached: Vec<String>,
    votes: BTreeMap<u128, VoteChoice>,
    teams: Teams,
}

/// Reads a snapshot from [`Session::snapshot_json`]. A missing field, a wrong type, an unknown name, a bad uuid, a square
/// off the card, or a card that does not match the phase is an error.
fn parse_snapshot(text: &str) -> Result<SavedGame, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    let object = root.as_object().ok_or("the snapshot is not a JSON object")?;
    let version = u64_field(object, "version")?;
    if version != GAME_STATE_VERSION {
        return Err(format!("unknown snapshot version {version}"));
    }
    let phase = str_field(object, "phase")?;
    let status = status_from_name(phase).ok_or_else(|| format!("unknown phase \"{phase}\""))?;
    let countdown_ticks = u64_field(object, "countdownTicks")?;
    let playing_ticks = u64_field(object, "elapsedTicks")?;
    let time_limit_secs = match field(object, "timeLimitSecs")? {
        Value::Null => None,
        value => {
            let secs = value.as_i64().and_then(|secs| i32::try_from(secs).ok()).filter(|secs| *secs >= 0);
            Some(secs.ok_or("\"timeLimitSecs\" is not a whole number of seconds")?)
        }
    };
    let seed = u64_field(object, "seed")?;

    let rules_value = field(object, "rules")?;
    let rules = store::options_from_json(&rules_value.to_string());
    let canonical = serde_json::from_str::<Value>(&store::options_to_json(&rules)).expect("round options are JSON");
    if canonical != *rules_value {
        return Err("\"rules\" are not valid round options".to_string());
    }

    let added_teams = str_list(array_field(object, "addedTeams")?)?
        .iter()
        .map(|team| team_key(team))
        .collect::<Result<Vec<_>, _>>()?;

    let card = match field(object, "card")? {
        Value::Null => None,
        value @ Value::Array(_) => Some(parse_card(value)?),
        _ => return Err("\"card\" is neither null nor a list".to_string()),
    };
    let needs_card = matches!(status, GameStatus::Playing | GameStatus::Postgame);
    if card.is_some() != needs_card {
        return Err(format!("phase {phase} does not go with the card the snapshot has"));
    }

    // A round with several cards, or a multi-card round, writes its cards and the state of each team on them. Any
    // other snapshot is a one-card round: its one card is `card`, and the state comes from the older keys.
    let grouped = object.contains_key("cards");
    let cards: Vec<Card> = if grouped {
        array_field(object, "cards")?.iter().map(parse_card).collect::<Result<Vec<_>, _>>()?
    } else {
        card.into_iter().collect()
    };
    if cards.is_empty() == needs_card {
        return Err(format!("phase {phase} does not go with the cards the snapshot has"));
    }
    let card_started: Vec<u64> = if grouped {
        array_field(object, "cardStarted")?
            .iter()
            .map(|tick| tick.as_u64().ok_or("a card's start is not a whole number"))
            .collect::<Result<Vec<u64>, &str>>()?
    } else {
        vec![0; cards.len()]
    };
    if card_started.len() != cards.len() {
        return Err("\"cardStarted\" does not match the cards".to_string());
    }
    let mut team_card = BTreeMap::new();
    if grouped {
        for (team, index) in object_field(object, "teamCard")? {
            let index = index
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n < cards.len())
                .ok_or_else(|| format!("team {team} plays a card that is not in the round"))?;
            team_card.insert(team_key(team)?, index);
        }
    }

    let mut progress = BTreeMap::new();
    for (team, found) in object_field(object, "progress")? {
        let found = found
            .as_array()
            .ok_or("a team's progress is not a list")?
            .iter()
            .map(square_index)
            .collect::<Result<Vec<_>, _>>()?;
        progress.insert(team_key(team)?, TeamProgress { found });
    }

    // Written only by a ReplaceGoals round; a snapshot without it has no persistent scores.
    let mut persistent = BTreeMap::new();
    if let Some(value) = object.get("persistent") {
        let teams = value.as_object().ok_or("\"persistent\" is not an object")?;
        for (team, score) in teams {
            let score = score.as_object().ok_or("a team's persistent score is not an object")?;
            let score = TeamScore { items: score_count(score, "items")?, lines: score_count(score, "lines")?, cards: 0 };
            persistent.insert(team_key(team)?, score);
        }
    }

    // Written only while hidden-items mode is on; a snapshot without it has nothing seen.
    let mut seen = BTreeMap::new();
    if let Some(value) = object.get("seen") {
        let teams = value.as_object().ok_or("\"seen\" is not an object")?;
        for (team, squares) in teams {
            let squares = squares
                .as_array()
                .ok_or("a team's seen squares are not a list")?
                .iter()
                .map(square_index)
                .collect::<Result<Vec<_>, _>>()?;
            seen.insert(team_key(team)?, squares);
        }
    }

    let mut owners: Vec<HashMap<usize, String>> = vec![HashMap::new(); cards.len()];
    for (square, team) in object_field(object, "owners")? {
        let index = square.parse::<usize>().map_err(|_| format!("owner square \"{square}\" is not a number"))?;
        let (card_index, slot) = (index / CARD_SQUARES, index % CARD_SQUARES);
        if card_index >= cards.len() {
            return Err(format!("owner square {index} is off the card"));
        }
        owners[card_index].insert(slot, team_key(team_text(team)?)?);
    }

    let reached = str_list(array_field(object, "reached")?)?
        .iter()
        .map(|team| team_key(team))
        .collect::<Result<Vec<_>, _>>()?;

    // The completions and the finish times are written with the cards; a one-card round has them only as its reached
    // teams, each of which completed card 0 as a win and finished at once (the time is not kept, so it is 0).
    let (completions, finished): (BTreeMap<String, Vec<(usize, bool)>>, BTreeMap<String, u64>) = if grouped {
        let mut completions = BTreeMap::new();
        for (team, list) in object_field(object, "completions")? {
            let mut done = Vec::new();
            for entry in list.as_array().ok_or("a team's completions are not a list")? {
                let pair = entry.as_array().filter(|pair| pair.len() == 2).ok_or("a completion is not a pair")?;
                let index = pair[0]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&n| n < cards.len())
                    .ok_or("a completion is of a card that is not in the round")?;
                let won = pair[1].as_bool().ok_or("a completion's win is not a flag")?;
                done.push((index, won));
            }
            completions.insert(team_key(team)?, done);
        }
        let mut finished = BTreeMap::new();
        for (team, at) in object_field(object, "finished")? {
            let at = at.as_u64().ok_or("a team's finish time is not a whole number")?;
            finished.insert(team_key(team)?, at);
        }
        (completions, finished)
    } else {
        let completions = reached.iter().map(|team| (team.clone(), vec![(0, true)])).collect();
        let finished = reached.iter().map(|team| (team.clone(), 0)).collect();
        (completions, finished)
    };

    let mut votes = BTreeMap::new();
    for (player, choice) in object_field(object, "votes")? {
        votes.insert(player_uuid(player)?, vote_from_name(team_text(choice)?)?);
    }

    let mut members: Vec<(u128, String)> = Vec::new();
    for entry in array_field(object, "members")? {
        let entry = entry.as_object().ok_or("a member is not an object")?;
        members.push((player_uuid(str_field(entry, "uuid")?)?, team_key(str_field(entry, "team")?)?));
    }
    let member_refs: Vec<(u128, &str)> = members.iter().map(|(player, team)| (*player, team.as_str())).collect();
    let mut spectators = Vec::new();
    for text in str_list(array_field(object, "spectators")?)? {
        spectators.push(player_uuid(&text)?);
    }
    let teams = Teams::from_parts(&member_refs, &spectators)?;

    Ok(SavedGame {
        game: GameSnapshot { status, countdown_ticks, playing_ticks, time_limit_secs },
        seed,
        rules,
        added_teams,
        cards,
        card_started,
        team_card,
        completions,
        finished,
        progress,
        persistent,
        owners,
        seen,
        reached,
        votes,
        teams,
    })
}

/// The squares a team's score is made of in a `ReplaceGoals` round: every found square for an items goal, the squares
/// of the full lines for a lines goal. Sorted, without repeats.
fn scored_squares(found: &[usize], goal: Goal) -> Vec<usize> {
    match goal {
        Goal::Lines(_) => scoring::squares_of_full_lines(found),
        Goal::Items(_) | Goal::FullCard => {
            let mut squares: Vec<usize> = found.iter().copied().filter(|&square| square < CARD_SQUARES).collect();
            squares.sort_unstable();
            squares.dedup();
            squares
        }
    }
}

/// A count of a persistent score in a snapshot: a whole number that fits an `i32`.
fn score_count(object: &Map<String, Value>, key: &str) -> Result<i32, String> {
    i32::try_from(u64_field(object, key)?).map_err(|_| format!("\"{key}\" is too large"))
}

/// The phase a snapshot text names, or `None` when the text is not a snapshot.
fn saved_phase(text: &str) -> Option<GameStatus> {
    let value: Value = serde_json::from_str(text).ok()?;
    status_from_name(value.get("phase")?.as_str()?)
}

fn field<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a Value, String> {
    object.get(key).ok_or_else(|| format!("\"{key}\" is missing"))
}

fn u64_field(object: &Map<String, Value>, key: &str) -> Result<u64, String> {
    field(object, key)?.as_u64().ok_or_else(|| format!("\"{key}\" is not a whole number"))
}

fn str_field<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    field(object, key)?.as_str().ok_or_else(|| format!("\"{key}\" is not text"))
}

fn array_field<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a Vec<Value>, String> {
    field(object, key)?.as_array().ok_or_else(|| format!("\"{key}\" is not a list"))
}

fn object_field<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a Map<String, Value>, String> {
    field(object, key)?.as_object().ok_or_else(|| format!("\"{key}\" is not an object"))
}

fn team_text(value: &Value) -> Result<&str, String> {
    value.as_str().ok_or_else(|| "a name in the snapshot is not text".to_string())
}

fn str_list(values: &[Value]) -> Result<Vec<&str>, String> {
    values.iter().map(team_text).collect()
}

/// A team key as the snapshot writes it (`bingo_red`). Any other spelling, or an unknown team, is an error.
fn team_key(text: &str) -> Result<String, String> {
    match teams::preset(text) {
        Some(preset) if preset.key == text => Ok(preset.key.to_string()),
        _ => Err(format!("unknown team \"{text}\"")),
    }
}

fn player_uuid(text: &str) -> Result<u128, String> {
    store::uuid_from(text).ok_or_else(|| format!("\"{text}\" is not a player uuid"))
}

fn square_index(value: &Value) -> Result<usize, String> {
    let index = value.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or("a square is not a whole number")?;
    if index >= CARD_SQUARES {
        return Err(format!("square {index} is off the card"));
    }
    Ok(index)
}

fn parse_square(value: &Value) -> Result<Objective, String> {
    let object = value.as_object().ok_or("a square is not an object")?;
    let item = str_field(object, "item")?;
    if item.is_empty() {
        return Err("a square has no item".to_string());
    }
    let tier = tier_from_name(str_field(object, "tier")?)?;
    Ok(Objective { item: item.to_string(), tier })
}

fn tier_from_name(name: &str) -> Result<TierLabel, String> {
    [TierLabel::S, TierLabel::A, TierLabel::B, TierLabel::C, TierLabel::D]
        .into_iter()
        .find(|tier| tier.name() == name)
        .ok_or_else(|| format!("unknown tier \"{name}\""))
}

fn status_name(status: GameStatus) -> &'static str {
    match status {
        GameStatus::Pregame => "Pregame",
        GameStatus::Starting => "Starting",
        GameStatus::Playing => "Playing",
        GameStatus::Postgame => "Postgame",
    }
}

fn status_from_name(name: &str) -> Option<GameStatus> {
    GameStatus::ALL.into_iter().find(|&status| status_name(status) == name)
}

fn vote_name(choice: VoteChoice) -> &'static str {
    match choice {
        VoteChoice::NextRound => "next_round",
        VoteChoice::KeepPlaying => "keep_playing",
        VoteChoice::ReturnToLobby => "return_to_lobby",
    }
}

fn vote_from_name(name: &str) -> Result<VoteChoice, String> {
    match name {
        "next_round" => Ok(VoteChoice::NextRound),
        "keep_playing" => Ok(VoteChoice::KeepPlaying),
        "return_to_lobby" => Ok(VoteChoice::ReturnToLobby),
        _ => Err(format!("unknown vote \"{name}\"")),
    }
}

fn send(host: &mut dyn ServerHost, player: u128, (path, payload): (&'static str, Vec<u8>)) {
    host.send(player, path, payload);
}

/// The picture of a square for the feed (`toCardTileImage`): the square's item and decoration, and for a square of several
/// items the first four (`SomeOfEntry`).
fn feed_picture(host: &dyn ServerHost, team: &str, squares: &[objectives::Square], index: usize, tags: &objectives::Tags) -> (CardTileImage, Vec<CardTileImage>) {
    let item_id = |item: &str| host.item_numeric_id(item);
    let tile = objectives::to_tile(team, &squares[index], index, false, &item_id, tags);
    (tile.image, tile.image_list.into_iter().take(4).collect())
}

fn send_all(host: &mut dyn ServerHost, (path, payload): (&'static str, Vec<u8>)) {
    for player in host.players() {
        host.send(player.uuid, path, payload.clone());
    }
}

fn player_name(host: &dyn ServerHost, uuid: u128) -> String {
    host.players()
        .into_iter()
        .find(|player| player.uuid == uuid)
        .map_or_else(|| "A player".to_string(), |player| player.name)
}

/// The team's display name: the preset's name, or the key itself for a team that is not a preset.
fn team_name(team: &str) -> &str {
    teams::preset(team).map_or(team, |preset| preset.name)
}

/// The item's path without the `minecraft:` namespace, for chat.
fn short_name(item: &str) -> &str {
    item.strip_prefix("minecraft:").unwrap_or(item)
}

/// The milliseconds of a `Duration.toString()` text this module wrote (`PT1H2M3.5S`); 0 for anything else.
fn parse_java_duration(text: &str) -> i64 {
    let Some(mut rest) = text.strip_prefix("PT") else { return 0 };
    let mut millis = 0.0;
    while let Some(at) = rest.find(|c: char| c.is_ascii_alphabetic()) {
        let value: f64 = rest[..at].parse().unwrap_or(0.0);
        millis += value
            * match &rest[at..=at] {
                "H" => 3_600_000.0,
                "M" => 60_000.0,
                _ => 1_000.0,
            };
        rest = &rest[at + 1..];
    }
    millis.round() as i64
}

/// A translatable line as a styled piece, its arguments plain.
fn line_span(line: &Line) -> Span {
    Span::translate(line.key, line.template, line.args.iter().map(|arg| Span::text(arg.clone())).collect())
}

/// `Duration.toString()` of a span in milliseconds: `PT5S`, `PT1M`, `PT1H2M3.5S`; zero is `PT0S`.
fn java_duration(millis: i64) -> String {
    let total_secs = millis / 1000;
    let hours = total_secs / 3600;
    let minutes = total_secs % 3600 / 60;
    let secs = total_secs % 60;
    let fraction = format!("{:03}", millis % 1000);
    let fraction = fraction.trim_end_matches('0');

    let mut out = String::from("PT");
    if hours > 0 {
        out.push_str(&format!("{hours}H"));
    }
    if minutes > 0 {
        out.push_str(&format!("{minutes}M"));
    }
    if secs > 0 || !fraction.is_empty() || out == "PT" {
        out.push_str(&secs.to_string());
        if !fraction.is_empty() {
            out.push('.');
            out.push_str(fraction);
        }
        out.push('S');
    }
    out
}

/// A new card from `pool`, with the random goals of its challenge squares rolled.
fn new_card(seed: u64, pool: &Pool, tier_counts: [usize; 5]) -> Card {
    let mut card = generate_card(seed, pool, tier_counts);
    objectives::roll_numbers(seed, &mut card, 0..CARD_SQUARES);
    card
}

/// What a chat line calls a square, with the translation key a client shows in its place when there is one.
fn square_label(objective: &objectives::Objective, key: &str, host: &dyn ServerHost) -> (String, Option<String>) {
    match objective {
        objectives::Objective::Item { item } | objectives::Objective::Count { item, .. } => {
            (short_name(item).to_string(), Some(host.item_name_key(item)))
        }
        objectives::Objective::Advancement { id, .. } => {
            (id.clone(), Some(objectives::advancement_text_key(id, "title")))
        }
        _ => match objectives::display_of_key(key).name {
            // A name with arguments cannot be a bare key in a line: its English is sent.
            Some((translate, fallback, args)) => (fallback, args.is_empty().then_some(translate)),
            None => (objectives::describe(objective), None),
        },
    }
}

/// `bingo.card.team_card_title` ("%s Team") with the team's translated name.
fn card_title(team: &str) -> Text {
    let name = Nbt::compound(vec![
        ("translate", Nbt::string(&format!("bingo.team.{}", team.to_lowercase()))),
        ("fallback", Nbt::string(team)),
    ]);
    Text(Nbt::compound(vec![
        ("translate", Nbt::string("bingo.card.team_card_title")),
        ("fallback", Nbt::string("%s Team")),
        ("with", Nbt::list(vec![name])),
    ]))
}

/// The `display_cards` packet of these cards.
fn display_packet(display: Vec<(Option<String>, CardDisplay)>) -> (&'static str, Vec<u8>) {
    let packet = CardDisplayPacket { display };
    ("display_cards", encode(|w| packet.write(w).expect("display_cards: a text component fails to write")))
}

/// A hidden square (`CardTile` with `isHidden`): no id, picture, action, name or lore; its tier only when the view
/// gives one.
fn hidden_tile(tier: Option<TierLabel>) -> CardTile {
    CardTile { is_hidden: true, item_tier: tier, ..crate::state::empty_tile() }
}

/// `bingo.card.preview_card`.
fn preview_title() -> Text {
    Text(Nbt::compound(vec![
        ("translate", Nbt::string("bingo.card.preview_card")),
        ("fallback", Nbt::string("Preview Card")),
    ]))
}
