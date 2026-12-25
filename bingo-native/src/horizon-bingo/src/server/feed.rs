//! The message feed: the `game_message` packets the client lists (what was found, lost, scored, completed, and who leads),
//! and `game_message_clear`, which empties it. Mirrors the original's `GameMessage` list of a game (`state.gameMessages`),
//! `GameMessageService` (the packet, and who gets it) and `GameMessageController` (the resend on join and team change, the
//! clear before play, the resend after the game).
//!
//! The session keeps the entries and decides who sees each one (`Session::feed_viewer`); this module builds the packets.

use super::texts::Line;
use super::types::FREE_SPACE;
use crate::buf::encode;
use crate::card_tile_image::{CardTileImage, Decoration};
use crate::game_message::{GameMessagePacket, MessageType};
use crate::game_status::JavaDuration;
use crate::item::ItemStack;
use crate::nbt::Nbt;
use crate::scoring::GameMessageClearPacket;
use crate::text::Text;

/// The channel path of `GameMessagePacket.V1`, without the namespace.
pub const PATH: &str = "game_message";
/// The channel path of `GameMessageClearPacket.V1`, without the namespace.
pub const CLEAR_PATH: &str = "game_message_clear";

/// The kinds of `GameMessage` the mod keeps, each with its own rule for who gets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A scored item found (`lost` false) or lost (`lost` true).
    Item { lost: bool },
    /// A team that scored lines (`GameMessage.LineScored`).
    Line,
    /// A team that completed its card and won it (`GameMessage.CardCompleted`).
    Card,
    /// The leading team, or the tie (`GameMessage.LeadingTeam`).
    Leading,
}

/// A message about to be kept: what the session knows when it makes it.
#[derive(Debug, Clone)]
pub struct Draft {
    pub kind: Kind,
    pub team: String,
    /// The line everyone who may see the message gets.
    pub shown: Line,
    /// The line of the players an item is hidden from (items only).
    pub hidden: Option<Line>,
    /// The colour of the whole message (`yellow` for the team messages, none for an item).
    pub color: Option<&'static str>,
    pub image: CardTileImage,
    pub image_list: Vec<CardTileImage>,
}

impl Draft {
    /// A line about a team (a line scored, a card won, the leader): yellow, with no picture.
    pub fn team_line(kind: Kind, team: &str, line: Line) -> Self {
        Self { kind, team: team.to_owned(), shown: line, hidden: None, color: Some("yellow"), image: CardTileImage::default(), image_list: Vec::new() }
    }

    /// A scored item found or lost, with its picture (the item's, and the items of a multi-item square).
    pub fn item(team: &str, lost: bool, shown: Line, hidden: Line, picture: (CardTileImage, Vec<CardTileImage>)) -> Self {
        Self {
            kind: Kind::Item { lost },
            team: team.to_owned(),
            shown,
            hidden: Some(hidden),
            color: None,
            image: picture.0,
            image_list: picture.1,
        }
    }
}

/// One kept message. `shown` is the line everyone who may see the item gets, `hidden` the line of the players the hidden
/// items mode keeps the item from (items only).
#[derive(Debug, Clone)]
pub struct Entry {
    /// The message's id, unique within a game (the mod's is a random UUID).
    pub id: u128,
    /// The game's elapsed time when the message was made, in milliseconds.
    pub at_ms: u64,
    pub team: String,
    pub kind: Kind,
    pub shown: Line,
    pub hidden: Option<Line>,
    pub color: Option<&'static str>,
    pub image: CardTileImage,
    pub image_list: Vec<CardTileImage>,
}

impl Entry {
    /// The entry as a chat line for a client without the feed, with the game clock in front.
    pub fn chat_line(&self, viewer: Viewer) -> Line {
        let line = match &self.hidden {
            Some(hidden) if viewer.hidden => hidden.clone(),
            _ => self.shown.clone(),
        };
        let line = line.timed(self.at_ms as i64);
        match self.color {
            Some(color) => line.colored(color),
            None => line,
        }
    }
}

/// What a player gets of one entry: whether they get it at all, and whether the item is hidden from them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewer {
    pub enabled: bool,
    pub hidden: bool,
}

/// The messages of the current game, in the order they were made, and the players owed a resend of them.
#[derive(Debug, Default)]
pub struct Feed {
    entries: Vec<Entry>,
    pending: Vec<u128>,
    next: u64,
}

impl Feed {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.pending.clear();
    }

    /// Keeps a new message made at `at_ms` and returns it.
    pub fn push(&mut self, at_ms: u64, draft: Draft) -> Entry {
        self.next += 1;
        let entry = Entry {
            id: u128::from(self.next),
            at_ms,
            team: draft.team,
            kind: draft.kind,
            shown: draft.shown,
            hidden: draft.hidden,
            color: draft.color,
            image: draft.image,
            image_list: draft.image_list,
        };
        self.entries.push(entry.clone());
        entry
    }

    /// Asks for the whole feed to be sent to a player on the next tick (`scheduleResendMessages`). A player already owed
    /// one is not asked twice.
    pub fn request_resend(&mut self, player: u128) {
        if !self.pending.contains(&player) {
            self.pending.push(player);
        }
    }

    /// The players owed a resend, in the order they asked.
    pub fn take_pending(&mut self) -> Vec<u128> {
        std::mem::take(&mut self.pending)
    }
}

/// The picture of an item square: the item, and the free-space decoration on the free square (`toCardTileImage`).
pub fn item_image(item: &str, item_id: &dyn Fn(&str) -> Option<i32>) -> CardTileImage {
    let stack = item_id(item).map(|id| ItemStack { count: 1, item: id, added: vec![], removed: vec![] });
    let decoration = if item == FREE_SPACE { Decoration::FreeSpace } else { Decoration::None };
    CardTileImage { item: stack, decoration, ..CardTileImage::default() }
}

/// The `game_message` packet of one entry for one viewer. A resend has `is_update` set, so the client does not list it
/// again as a new message. A hidden item has no picture and the hidden line.
pub fn payload(entry: &Entry, viewer: Viewer, is_update: bool) -> (&'static str, Vec<u8>) {
    let (line, image, image_list) = match (&entry.hidden, viewer.hidden) {
        (Some(hidden), true) => (hidden, CardTileImage::default(), Vec::new()),
        _ => (&entry.shown, entry.image.clone(), entry.image_list.clone()),
    };
    let packet = GameMessagePacket {
        id: entry.id,
        time_elapsed: JavaDuration::of_millis(entry.at_ms as i64),
        team: entry.team.clone(),
        image,
        image_list,
        message_type: message_type(entry.kind),
        message: message_text(line, entry.at_ms, entry.color),
        is_update,
    };
    (PATH, encode(|w| packet.write(w).expect("game_message: a text component fails to write")))
}

/// The empty `game_message_clear`.
pub fn clear() -> (&'static str, Vec<u8>) {
    (CLEAR_PATH, encode(|w| GameMessageClearPacket.write(w)))
}

fn message_type(kind: Kind) -> MessageType {
    match kind {
        Kind::Item { .. } => MessageType::ItemScored,
        Kind::Line => MessageType::LineScored,
        Kind::Card => MessageType::CardCompleted,
        Kind::Leading => MessageType::LeadingTeam,
    }
}

/// `GameMessageService.formatWithTime`: the elapsed time in gray brackets, a space, then the message. An item's name is
/// in brackets, as the chat shows it.
fn message_text(line: &Line, at_ms: u64, color: Option<&str>) -> Text {
    let args: Vec<Nbt> = line
        .args
        .iter()
        .zip(line.arg_keys.iter())
        .enumerate()
        .map(|(index, (arg, key))| {
            // Every argument is a compound, as an NBT list needs one element type (an item's name is one).
            let mut text = match key {
                Some(key) => vec![
                    ("text", Nbt::string("[")),
                    ("extra", Nbt::list(vec![
                        Nbt::compound(vec![("translate", Nbt::string(key))]),
                        Nbt::compound(vec![("text", Nbt::string("]"))]),
                    ])),
                ],
                None => vec![("text", Nbt::string(arg))],
            };
            if let Some(color) = line.arg_colors.get(index).and_then(Option::as_deref) {
                text.push(("color", Nbt::string(color)));
            }
            Nbt::compound(text)
        })
        .collect();
    let mut message = vec![("translate", Nbt::string(line.key)), ("fallback", Nbt::string(line.template))];
    if !args.is_empty() {
        message.push(("with", Nbt::list(args)));
    }
    if let Some(color) = color {
        message.push(("color", Nbt::string(color)));
    }
    let clock = Nbt::compound(vec![
        ("text", Nbt::string(&format!("[{}]", super::texts::clock_text(at_ms as i64)))),
        ("color", Nbt::string("gray")),
    ]);
    Text(Nbt::compound(vec![
        ("text", Nbt::string("")),
        ("extra", Nbt::list(vec![clock, Nbt::compound(vec![("text", Nbt::string(" "))]), Nbt::compound(message)])),
    ]))
}
