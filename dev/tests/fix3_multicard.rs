//! "Show multiple cards": the HUD draws the other shown cards beside the selected one, as `drawHudCards` does. The
//! expected positions are worked out by hand from the original (`BingoHudController.drawHudCards`): the i-th other
//! card sits (i + 1) card widths (122 GUI px) from the selected card, to the right, or to the left for a right
//! alignment, and a card whose far edge is off the window is not drawn.
use horizon_bingo::assets::Assets;
use horizon_bingo::buf::{decode, encode};
use horizon_bingo::channels::id;
use horizon_bingo::client::BingoClient;
use horizon_bingo::config::{CardAlignment, ClientConfig};
use horizon_bingo::display_cards::CardDisplayPacket;
use horizon_bingo::host::{Argb, Host};
use horizon_bingo::state::SoundKey;

#[derive(Default)]
struct Fake {
    sprites: Vec<([f32; 4], [f32; 4])>,
    gui: Option<(i32, i32)>,
}

impl Host for Fake {
    fn send_to_server(&mut self, _channel: &str, _data: &[u8]) -> Result<(), String> {
        Ok(())
    }
    fn fill_rect(&mut self, _x: i32, _y: i32, _w: i32, _h: i32, _color: Argb) {}
    fn draw_text(&mut self, _x: i32, _y: i32, _text: &str, _color: Argb, _shadow: bool) {}
    fn draw_text_xf(&mut self, _text: &str, _anchor: (f32, f32), _offset: (f32, f32), _scale: f32, _rotation: f32, _color: Argb, _shadow: bool) {}
    fn text_width(&self, text: &str) -> i32 {
        text.len() as i32 * 6
    }
    fn upload_image(&mut self, _width: u32, _height: u32, _rgba: &[u8]) -> bool {
        true
    }
    fn draw_sprite(&mut self, src: [f32; 4], dst: [f32; 4]) {
        self.sprites.push((src, dst));
    }
    fn draw_vanilla_nine_slice(&mut self, _sprite: &str, _x: f32, _y: f32, _w: f32, _h: f32, _argb: Argb) {}
    fn draw_tooltip(&mut self, _lines: &[String], _x: i32, _y: i32) {}
    fn draw_item(&mut self, _name: &str, _x: f32, _y: f32, _size: f32) {}
    fn gui_width(&self) -> Option<i32> {
        self.gui.map(|(w, _)| w)
    }
    fn gui_size(&self) -> Option<(i32, i32)> {
        self.gui
    }
    fn cursor(&self) -> (i32, i32) {
        (-1, -1)
    }
    fn is_playing_screen(&self) -> bool {
        true
    }
    fn key_down(&self, _key: &str) -> bool {
        false
    }
    fn open_screen(&mut self) -> bool {
        false
    }
    fn close_screen(&mut self) {}
    fn screen_is_open(&self) -> bool {
        false
    }
    fn play_sound(&mut self, _key: SoundKey, _volume: f32, _pitch: f32) {}
}

/// The card textures the HUD looks up, as the mod's asset folder has them: the red card's and the outline.
fn prepared_assets() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("bingo-fix3-multicard-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    let png = |name: &str, w: u32, h: u32| {
        let path = dir.join("sprites/bingo").join(format!("{name}.png"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![255u8; (w * h * 4) as usize]).unwrap();
    };
    png("card_red", 122, 132);
    png("card_preview", 122, 132);
    png("outline", 122, 132);
    std::fs::create_dir_all(dir.join("vanilla_lang")).unwrap();
    std::fs::write(dir.join("vanilla_lang/en_us.json"), r#"{"item.minecraft.stick":"Stick"}"#).unwrap();
    std::fs::write(
        dir.join("card_colors.json"),
        r##"{"teams":{"red":{"textColor":"#ffe3a64b","outlineColor":"#ffff5555","cardTexture":"minecraft:bingo/card_red"}}}"##,
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("lang")).unwrap();
    std::fs::write(dir.join("lang/en_us.json"), "{}").unwrap();
    let names: String = (0..1700).map(|i| format!("minecraft:item_{i}\n")).collect();
    std::fs::write(dir.join("item_names.txt"), names).unwrap();
    dir
}

fn cap(s: &str) -> Vec<u8> {
    let s = s.trim();
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
}

/// Two cards are shown on the HUD: the captured card for the red team (selected, the first) and for the blue team.
fn client_with_two_cards() -> BingoClient {
    let mut client = BingoClient::new();
    client.set_assets(Assets::load(&prepared_assets()));
    assert!(client.has_assets(), "{:?}", client.asset_error);
    let mut p = decode(&cap(include_str!("captures/display_cards.hex")), CardDisplayPacket::read).unwrap();
    let one = p.display[0].1.clone();
    p.display = vec![(Some("bingo_red".into()), one.clone()), (Some("bingo_blue".into()), one)];
    client.on_packet(&id("display_cards"), &encode(|w| p.write(w).unwrap()));
    client.on_packet(&id("update_card_tiles"), &cap(include_str!("captures/update_card_tiles.hex")));
    client
}

/// The HUD's card backgrounds (the 122 x 132 sprites), by their top left corner, in the order they were drawn.
fn card_corners(client: &mut BingoClient, config: ClientConfig, gui: (i32, i32)) -> Vec<(f32, f32)> {
    client.set_config(config);
    let mut host = Fake { gui: Some(gui), ..Fake::default() };
    client.on_tick(&mut host);
    host.sprites.clear();
    client.draw(&mut host);
    host.sprites.iter().filter(|(_, dst)| dst[2] == 122.0 && dst[3] == 132.0).map(|(_, dst)| (dst[0], dst[1])).collect()
}

#[test]
fn with_show_multiple_cards_the_other_shown_cards_are_drawn_beside_the_selected_one() {
    let mut client = client_with_two_cards();
    let config = ClientConfig { show_multiple_cards: true, ..ClientConfig::default() };
    // Top left in a 427 px window: the selected card at the corner, the other one a card width to its right.
    assert_eq!(card_corners(&mut client, config, (427, 240)), [(0.0, 0.0), (122.0, 0.0)]);
}

#[test]
fn without_show_multiple_cards_only_the_selected_card_is_drawn() {
    let mut client = client_with_two_cards();
    let config = ClientConfig { show_multiple_cards: false, ..ClientConfig::default() };
    assert_eq!(card_corners(&mut client, config, (427, 240)), [(0.0, 0.0)]);
}

#[test]
fn a_card_whose_far_edge_is_off_the_window_is_not_drawn() {
    // The other card's far edge would be at 2 * 122 = 244, past a 200 px window.
    let mut client = client_with_two_cards();
    let config = ClientConfig { show_multiple_cards: true, ..ClientConfig::default() };
    assert_eq!(card_corners(&mut client, config, (200, 240)), [(0.0, 0.0)]);
}

#[test]
fn a_top_right_card_has_the_other_cards_to_its_left() {
    // The selected card's left edge is 427 - 122 = 305; the other one is one card width further left, at 183.
    let mut client = client_with_two_cards();
    let config = ClientConfig { card_alignment: CardAlignment::TopRight, show_multiple_cards: true, ..ClientConfig::default() };
    assert_eq!(card_corners(&mut client, config, (427, 240)), [(305.0, 0.0), (183.0, 0.0)]);
}
