//! Player Settings rows on the client settings screen. Layout as `settings_screen.rs` tests it: a 400 x 600 window, scroll 0.
//! The Player Settings header sits after the GUI rows at y 476; bossbar's widget is at (200, 494, 150, 20), scoreboard's
//! at y 518 and night vision's at y 542, and a click at the widget's centre (250, y + 10) reaches it.
use horizon_bingo::config::ClientConfig;
use horizon_bingo::server::prefs::Setting;
use horizon_bingo::settings_screen::{SettingsScreen, SettingsView};
use horizon_bingo::ui_draw::UiDraw;
use horizon_bingo::update_settings::PlayerSettings;

fn lang(key: &str) -> Option<String> {
    match key {
        "options.on" => Some("ON".into()),
        "options.off" => Some("OFF".into()),
        _ => Some(format!("L:{key}")),
    }
}

fn width(s: &str) -> i32 {
    6 * s.chars().count() as i32
}

fn frame(screen: &mut SettingsScreen, config: &ClientConfig, mouse: (f64, f64)) -> Vec<UiDraw> {
    let lang_fn: &dyn Fn(&str) -> Option<String> = &lang;
    let width_fn: &dyn Fn(&str) -> i32 = &width;
    let view = SettingsView { lang: lang_fn, text_width: width_fn };
    screen.frame(config, mouse, (400, 600), &view)
}

fn texts(draws: &[UiDraw]) -> Vec<(f32, f32, String)> {
    draws
        .iter()
        .filter_map(|d| match d {
            UiDraw::Text { x, y, text, .. } => Some((*x, *y, text.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_player_settings_row_shows_the_server_value_and_a_click_asks_for_the_flipped_one() {
    let config = ClientConfig::default();
    let mut screen = SettingsScreen::new();
    // The server's settings say bossbar off and scoreboard on, as the defaults do.
    screen.set_player(PlayerSettings::default());
    let draws = frame(&mut screen, &config, (-1.0, -1.0));
    // Scoreboard's widget is at (200, 518): its ON is 12 px wide, centred at 275, and 6 px below the widget's top.
    assert!(texts(&draws).contains(&(269.0, 524.0, "ON".to_string())));
    // Clicking bossbar asks for it on, and the config does not change.
    let mut config = config;
    assert!(!screen.click(&mut config, (250.0, 504.0)));
    assert_eq!(screen.take_player_change(), Some((Setting::Bossbar, true)));
    assert_eq!(screen.take_player_change(), None);
    assert_eq!(config, ClientConfig::default());
}

#[test]
fn night_vision_asks_for_off_when_the_server_has_it_on() {
    let mut screen = SettingsScreen::new();
    let mut config = ClientConfig::default();
    // Night vision is on for this player; the row's widget is at (200, 542).
    screen.set_player(PlayerSettings { night_vision: true, ..PlayerSettings::default() });
    let _ = frame(&mut screen, &config, (-1.0, -1.0));
    screen.click(&mut config, (250.0, 552.0));
    assert_eq!(screen.take_player_change(), Some((Setting::NightVision, false)));
}
