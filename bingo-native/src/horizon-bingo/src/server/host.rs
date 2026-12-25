//! What the server logic needs from the game. The api adapter implements it over Horizon's `Host`; tests use a fake.
use super::map_render::DirtyRect;
use super::texts::Line;
use super::types::Player;
use super::world_reset::WorldPort;

pub trait ServerHost {
    /// Send a plugin message on `yet-another-minecraft-bingo:<path>` to one player. `path` is the channel path only.
    fn send(&mut self, player: u128, path: &str, payload: Vec<u8>);
    /// A chat line to one player, plain text.
    fn tell(&mut self, player: u128, line: &str);
    /// A chat line to everyone.
    fn broadcast(&mut self, line: &str);
    /// A translatable chat line to one player. The default sends its English, so a test host need not implement it.
    fn tell_line(&mut self, player: u128, line: &Line) {
        self.tell(player, &line.render());
    }
    /// A chat line of styled pieces (colours, a click that copies) to one player. The default sends its English with no
    /// colours, so a test host need not implement it.
    fn tell_spans(&mut self, player: u128, spans: &[super::texts::Span]) {
        let plain: String = spans.iter().map(super::texts::Span::plain).collect();
        self.tell(player, &plain);
    }
    /// A translatable chat line to everyone. The default sends its English.
    fn broadcast_line(&mut self, line: &Line) {
        self.broadcast(&line.render());
    }
    /// Players online right now.
    fn players(&self) -> Vec<Player>;
    /// The item's registry id on the wire (the `ItemStack.item` number), or `None` if the item does not exist.
    fn item_numeric_id(&self, item: &str) -> Option<i32>;
    /// A console command (for example `team add bingo_red`), queued and run at the next server tick. Commands
    /// that fail are only logged by the game. The default does nothing, so a test host need not implement it.
    fn command(&mut self, _line: &str) {}
    /// Sets a boolean game rule to `value`, as `gamerule <rule> <value>` does, but without the command's refusal when the
    /// rule already has that value (the defaults `pvp true` and `keep_inventory false` are such values). The default queues
    /// the command, so a test host sees the same line it saw before.
    fn set_game_rule(&mut self, rule: &str, value: bool) {
        self.command(&format!("gamerule {rule} {value}"));
    }
    /// The value of a boolean game rule, or `None` when the host cannot read it (the default).
    fn game_rule_bool(&self, _rule: &str) -> Option<bool> {
        None
    }
    /// Runs a console command now and returns its result (vanilla's count for `clear ... 0`, a success count for others),
    /// or `None` when the host cannot read it. Unlike `command`, this is not queued. The default is `None`; the Horizon
    /// adapter answers from `run_command_with_output` (Horizon 918dc1f01d and later), and a host without it gets `None`,
    /// so callers fall back to the queued commands alone.
    fn command_result(&mut self, _line: &str) -> Option<i32> {
        None
    }
    /// A player's effect of this id (`minecraft:night_vision`): `Some(None)` when they have none, `Some(Some(-1))` an
    /// infinite one, else the ticks left. `None` when the host cannot read effects (the default).
    fn effect_duration(&self, _player: u128, _effect: &str) -> Option<Option<i32>> {
        None
    }
    /// Takes away every stack of a player with the custom-data tag `tag`. The default does nothing.
    fn remove_tagged(&mut self, _player: u128, _tag: &str) {}
    /// Opens a dialog (`dialog`, a dialog as a data pack's file writes it) on one player's screen. `false` when the
    /// host cannot, which is the default: the caller then sends the same lines in chat.
    fn show_dialog(&mut self, _player: u128, _dialog: &crate::nbt::Nbt) -> bool {
        false
    }
    /// Shows or updates a boss bar for one player. `progress` is 0.0 to 1.0. `visible` false removes it.
    fn boss_bar(&mut self, _player: u128, _id: &str, _title: &str, _progress: f32, _visible: bool) {}
    /// A title and a subtitle in the middle of one player's screen (`/title`), with the default times. The default does
    /// nothing, so a test host need not implement it.
    fn title(&mut self, _player: u128, _title: &Line, _subtitle: &Line) {}
    /// A title and a subtitle for one player, the title in the chat colour `color` (`red`, `light_purple`) when given. The
    /// subtitle is the empty line for none. The default is `title`, which has no colour; the Horizon adapter runs `/title`.
    fn show_title(&mut self, player: u128, title: &Line, subtitle: &Line, _color: Option<&str>) {
        self.title(player, title, subtitle);
    }
    /// Plays a vanilla sound (`minecraft:block.wooden_button.click_on`) to one player, at their place, as a queued console
    /// command. Nothing is played for a player who is not online.
    fn play_sound(&mut self, player: u128, sound: &str) {
        if let Some(found) = self.players().into_iter().find(|p| p.uuid == player) {
            self.command(&super::lobby_scene::sound_command(&found.name, sound));
        }
    }
    /// Reads a file of the mod's data folder (for example `options.json`), or `None` if it is missing. The default
    /// has no files, so a test host need not implement it.
    fn read_file(&mut self, _name: &str) -> Option<String> {
        None
    }
    /// Replaces a file of the mod's data folder.
    fn write_file(&mut self, _name: &str, _content: &str) {}
    /// Logs one warning line for the operator (not a player). The default logs nothing.
    fn warn(&mut self, _line: &str) {}
    /// Appends one line (the `\n` is added) to a file of the mod's data folder.
    fn append_line(&mut self, _name: &str, _line: &str) {}
    /// Wall-clock time in milliseconds since the Unix epoch, for the history. The default is 0.
    fn now_ms(&self) -> i64 {
        0
    }
    /// A statistic's counter for a player (`stat_type` such as `minecraft:mined`, `stat_name` such as `minecraft:stone`),
    /// or `None` when the host cannot read it. The default is `None`, so a test host need not implement it.
    fn stat_value(&self, _player: u128, _stat_type: &str, _stat_name: Option<&str>) -> Option<i64> {
        None
    }
    /// How many items a player carries (armour and off hand too) in stacks whose custom data has the key `tag`. `None`
    /// when the host cannot read the inventory, which is the default.
    fn tagged_items(&self, _player: u128, _tag: &str) -> Option<u32> {
        None
    }
    /// Whether a player wears nothing on the chest. `None` when the host cannot tell, which is the default.
    fn chest_slot_empty(&self, _player: u128) -> Option<bool> {
        None
    }
    /// Empties a player's ender chest, which `/clear` does not reach. The default does nothing.
    fn clear_ender_chest(&mut self, _player: u128) {}
    /// Sets every statistic of a player back to 0 (the original resets them with each round). The default does nothing.
    fn reset_stats(&mut self, _player: u128) {}
    /// Whether a player has the advancement done (`minecraft:story/root`). The default is `false`.
    fn has_advancement(&self, _player: u128, _id: &str) -> bool {
        false
    }
    /// Takes every advancement from a player, as a round's start does (`PlayerController.respawnPlayer`,
    /// `clearAdvancements`). The default queues vanilla's command.
    fn clear_advancements(&mut self, _player: u128, name: &str) {
        self.command(&format!("advancement revoke {name} everything"));
    }
    /// The item an advancement is shown with in vanilla (`DisplayInfo.icon`), the picture of its square. `None` when
    /// the host cannot read it. The default is `None`.
    fn advancement_icon(&mut self, _id: &str) -> Option<String> {
        None
    }
    /// A new map of the overworld showing `pixels` (16 384 map colour ids, row by row), kept by the world, under an id
    /// that stays for the server's life. `None` when the host cannot make one. The default is `None`.
    fn new_map(&mut self, _pixels: &[u8]) -> Option<i32> {
        None
    }
    /// Replaces the whole picture of a map made by `new_map`, for everyone carrying it. `dirty` is the part that changed;
    /// a host that can only send the whole picture may ignore it. False when the map is not there. The default is false.
    fn paint_map(&mut self, _map_id: i32, _pixels: &[u8], _dirty: DirtyRect) -> bool {
        false
    }
    /// Sends a map's picture to one player, for a map they hold. False when the player is not here. The default is false.
    fn send_map(&mut self, _player: u128, _map_id: i32, _pixels: &[u8]) -> bool {
        false
    }
    /// Gives one item, from its SNBT text (`{id:"minecraft:filled_map",count:1,components:{...}}`). False when it could
    /// not be given. The default is false.
    fn give_map(&mut self, _player: u128, _snbt: &str) -> bool {
        false
    }
    /// Whether a player has the bingo operator level (`bingo.op`), which the lobby's book and menu read. The default is
    /// `false`.
    fn is_operator(&self, _player: u128) -> bool {
        false
    }
    /// Gives one item of a kind with its components, in the `give` command's syntax (`minecraft:written_book[...]`),
    /// for example the tutorial book (`infobook`). The adapter runs it as a `give` command, so a `true` means the player
    /// was online to get it, not that the item is already in their inventory. The default is false.
    fn give_item(&mut self, _player: u128, _item: &str, _components: &str) -> bool {
        false
    }
    /// How many of a player's stacks carry the custom-data tag `tag` (the tutorial book's `infobook::HELD_TAG`), read from
    /// their inventory. `None` when the host cannot read it. The default is `None`.
    fn held_tagged(&self, _player: u128, _tag: &str) -> Option<usize> {
        None
    }
    /// Replaces the stacks a player holds that carry the custom-data tag `tag` with one stack given as SNBT
    /// (`item_from_snbt`): the first of them takes the new stack and the others are emptied, so one stack is left. Nothing
    /// is held, or the host cannot write it, gives false and changes nothing. The default is false.
    fn replace_held_tagged(&mut self, _player: u128, _tag: &str, _snbt: &str) -> bool {
        false
    }
    /// The translation key of an item's name, as the client shows it: vanilla's `item.<ns>.<path>`, or
    /// `block.<ns>.<path>` for an item that is a block. The default is the item key.
    fn item_name_key(&self, item: &str) -> String {
        format!("item.{}", item.replacen(':', ".", 1))
    }
    /// A player's block position and dimension identifier (`minecraft:overworld`), for `/coords`. `None` when the host
    /// cannot tell, which is the default.
    fn player_block(&self, _player: u128) -> Option<([i32; 3], String)> {
        None
    }
    /// Whether this is a dedicated server, whose operator may turn Lobby Mode on (`/bingo lobby`). The default is no.
    fn is_dedicated_server(&self) -> bool {
        false
    }
    /// Turns Lobby Mode on for this world (`/bingo lobby confirm`, after its warnings) and asks the server to stop, so it
    /// begins with the next start. False when it could not be turned on; nothing then changes. The default cannot.
    fn turn_on_lobby_mode(&mut self) -> bool {
        false
    }
    /// The world's control for the lobby flow (the lobby level, the vanilla reset, the players' moves). `None` when the
    /// host has none: a game then starts at once, without the lobby. The default is `None`.
    fn world_port(&mut self) -> Option<&mut dyn WorldPort> {
        None
    }
}
