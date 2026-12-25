//! The lobby panel's tile tooltips and interaction entities. The expected positions are the original's, from
//! `docs/original-ledger/panel-dump.json`; the expected lines are its lang file's, not the code's.
use horizon_bingo::buf::Reader;
use horizon_bingo::nbt::Nbt;
use horizon_bingo::server::lobby_scene::{self, Click, PanelAction, Tile, TILE_UUID_BASE};
use horizon_bingo::server::texts::PanelMode;
use horizon_bingo::text::Text;
use horizon_bingo::tooltip_v2::TooltipPacket;

/// The UUID a summon command gives its entity, read back from `UUID:[I;a,b,c,d]`.
fn uuid_of(command: &str) -> u128 {
    let ints = command.split("UUID:[I;").nth(1).unwrap().split(']').next().unwrap();
    let [a, b, c, d]: [i32; 4] = ints.split(',').map(|n| n.parse::<i32>().unwrap()).collect::<Vec<_>>().try_into().unwrap();
    let msb = (u64::from(a as u32) << 32) | u64::from(b as u32);
    let lsb = (u64::from(c as u32) << 32) | u64::from(d as u32);
    (u128::from(msb) << 64) | u128::from(lsb)
}

fn title(key: &str, fallback: &str) -> Text {
    Text(Nbt::compound(vec![
        ("translate", Nbt::string(key)),
        ("fallback", Nbt::string(fallback)),
        ("color", Nbt::string("green")),
    ]))
}

fn line(key: &str, fallback: &str) -> Text {
    Text(Nbt::compound(vec![("translate", Nbt::string(key)), ("fallback", Nbt::string(fallback))]))
}

#[test]
fn a_tile_and_its_interaction_uuid_name_each_other_both_ways() {
    let tiles: Vec<Tile> = lobby_scene::TILES.iter().map(|(tile, _)| *tile).collect();
    for tile in &tiles {
        let uuid = lobby_scene::tile_uuid(*tile).unwrap();
        assert_eq!(lobby_scene::tile_for_uuid(uuid), Some(*tile));
    }
    assert_eq!(lobby_scene::tile_for_uuid(TILE_UUID_BASE - 1), None);
    assert_eq!(lobby_scene::tile_for_uuid(TILE_UUID_BASE + tiles.len() as u128), None);
    // One interaction per clickable tile, each named by its tile's UUID, and no other tile has one.
    let summoned: Vec<Tile> = lobby_scene::interaction_commands()
        .iter()
        .map(|command| lobby_scene::tile_for_uuid(uuid_of(command)).unwrap())
        .collect();
    let clickable: Vec<Tile> = tiles.iter().copied().filter(|tile| lobby_scene::tile_click(*tile).is_some()).collect();
    assert_eq!(summoned.len(), 23);
    assert_eq!(summoned, clickable);
}

#[test]
fn the_interaction_summon_has_the_dumps_place_size_and_fixed_uuid() {
    // Lockout is the second tile of the table: its UUID is the base plus 1, as four signed ints (msb high, lsb low).
    let commands = lobby_scene::interaction_commands();
    let lockout = commands
        .iter()
        .find(|command| command.contains("summon minecraft:interaction -4.200 17.700 -5.550 "))
        .expect("the Lockout interaction");
    assert_eq!(
        lockout,
        "execute in bingo:lobby run summon minecraft:interaction -4.200 17.700 -5.550 \
         {Tags:[\"bingo_lobby_ui\"],UUID:[I;1651076711,1862287360,-2147483648,1],width:1.2f,height:0.7f,response:0b}"
    );
    assert_eq!(uuid_of(lockout), lobby_scene::tile_uuid(Tile::Mode(PanelMode::Lockout)).unwrap());
    // Start: 2.1 wide and 1.1 high, from the dump (4.75, 16.9, -6.0).
    let start = commands.iter().find(|command| command.contains("summon minecraft:interaction 4.750 16.900 -6.000 ")).unwrap();
    assert!(start.ends_with("width:2.1f,height:1.1f,response:0b}"));
}

#[test]
fn three_tiles_tooltips_are_the_originals_title_and_description() {
    assert_eq!(
        lobby_scene::tile_tooltip(Tile::Mode(PanelMode::Lockout)).unwrap(),
        vec![
            title("bingo.options.mode_lockout", "Lockout"),
            line(
                "bingo.options.mode_lockout.tooltip",
                "Once an item is captured, that tile is locked and no other teams can collect it."
            ),
        ]
    );
    assert_eq!(
        lobby_scene::tile_tooltip(Tile::AutoShuffle).unwrap(),
        vec![
            title("bingo.options.teams_shuffle_auto", "Auto Shuffle"),
            line(
                "bingo.options.teams_shuffle_auto.tooltip",
                "Teams will be shuffled automatically at the start of each round."
            ),
        ]
    );
    assert_eq!(
        lobby_scene::tile_tooltip(Tile::ResetDefaults).unwrap(),
        vec![
            title("bingo.options.reset_defaults", "Reset Defaults"),
            line(
                "bingo.options.reset_defaults.tooltip",
                "This will reset all options to their default values! Any modified settings will be cleared."
            ),
        ]
    );
    assert_eq!(lobby_scene::tile_tooltip(Tile::Features), None);
}

#[test]
fn a_tooltip_packet_is_keyed_by_the_interaction_uuid_of_its_tile() {
    let payloads = lobby_scene::tooltip_payloads();
    assert_eq!(payloads.len(), 10);
    let (uuid, bytes) = payloads
        .iter()
        .find(|(uuid, _)| lobby_scene::tile_for_uuid(*uuid) == Some(Tile::AutoShuffle))
        .unwrap();
    let packet = TooltipPacket::read(&mut Reader::new(bytes)).unwrap();
    assert_eq!(packet.entity_id, *uuid);
    assert_eq!(packet.text, lobby_scene::tile_tooltip(Tile::AutoShuffle).unwrap());
}

#[test]
fn a_click_on_a_tiles_interaction_is_the_tiles_click() {
    let uuid = lobby_scene::tile_uuid(Tile::Mode(PanelMode::Lockout)).unwrap();
    assert_eq!(lobby_scene::click_for_uuid(uuid), Some(Click::Panel(PanelAction::Mode(PanelMode::Lockout))));
    assert_eq!(lobby_scene::click_for_uuid(1), None, "another entity");
}

#[test]
fn a_difficulty_tile_names_its_preset_and_the_squares_of_each_tier() {
    let lines = lobby_scene::tile_tooltip(Tile::Difficulty(2)).unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[1], line("bingo.options.card_difficulty.tooltip", "Changes the difficulty of items that can appear on the card."));
    // `hard` in the original's config: 0 S, 1 A, 5 B, 10 C, 9 D.
    let part = |text: &str, color: &str| Nbt::compound(vec![("text", Nbt::string(text)), ("color", Nbt::string(color))]);
    let space = || Nbt::compound(vec![("text", Nbt::string(" "))]);
    let tiers = vec![
        part("0", "dark_red"), space(), part("1", "red"), space(), part("5", "gold"), space(), part("10", "yellow"), space(),
        part("9", "green"),
    ];
    assert_eq!(lines[2], Text(Nbt::compound(vec![("text", Nbt::string("")), ("extra", Nbt::list(tiers))])));
}
