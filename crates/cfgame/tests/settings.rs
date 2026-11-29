//! The settings file: defaults, round trips, and hand-edited or old files
//! that must never crash the game or be overwritten by loading.

use cfgame::settings::*;
use std::path::PathBuf;

fn temp(name: &str, text: Option<&str>) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cfgame-settings-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("cfgame.toml");
    let _ = std::fs::remove_file(&p);
    if let Some(t) = text {
        std::fs::write(&p, t).unwrap();
    }
    p
}

#[test]
fn defaults_when_missing() {
    let (s, notices) = Settings::load(&temp("missing", None));
    assert_eq!(s, Settings::default());
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(s.video.scale, Scale::Fixed(2));
    assert_eq!(s.video.aspect, Aspect::Wide, "the game is natively 16:9");
    assert_eq!(s.video.filter, Filter::Game);
    assert!(s.video.vsync);
    assert_eq!(s.video.window, WindowMode::Windowed);
    assert_eq!(s.audio.volume, 80);
    assert!(s.text.replace);
    assert_eq!(s.rom, None);
}

#[test]
fn round_trip() {
    let p = temp("round", None);
    let mut s = Settings::default();
    s.rom = Some(PathBuf::from(r"E:\roms\Clay Fighter.z64"));
    s.video.scale = Scale::MatchWindow;
    s.video.aspect = Aspect::Stretch;
    s.video.filter = Filter::Sharp;
    s.video.vsync = false;
    s.video.window = WindowMode::Borderless;
    s.audio.volume = 35;
    s.text.replace = false;
    s.save(&p).unwrap();
    let (back, notices) = Settings::load(&p);
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(back, s);
    assert!(!p.with_extension("toml.tmp").exists(), "the temporary file is renamed into place");
}

#[test]
fn bad_scale_falls_back_with_notice() {
    let p = temp("badscale", Some("[video]\nscale = { Fixed = 99 }\nvsync = false\n"));
    let (s, notices) = Settings::load(&p);
    assert_eq!(s.video.scale, Scale::Fixed(2));
    assert!(!s.video.vsync, "the good value next to it is kept");
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("video.scale"), "{notices:?}");
}

#[test]
fn wrong_types_fall_back_per_field() {
    let p = temp("types", Some("rom = 5\n[audio]\nvolume = 300\n[video]\nfilter = \"Blurry\"\nwindow = \"Fullscreen\"\n"));
    let (s, notices) = Settings::load(&p);
    assert_eq!(s.rom, None);
    assert_eq!(s.audio.volume, 80);
    assert_eq!(s.video.filter, Filter::Game);
    assert_eq!(s.video.window, WindowMode::Fullscreen);
    for key in ["rom", "audio.volume", "video.filter"] {
        assert!(notices.iter().any(|n| n.contains(key)), "no notice for {key}: {notices:?}");
    }
    assert_eq!(notices.len(), 3, "{notices:?}");
}

#[test]
fn not_toml_gives_defaults_and_one_notice() {
    let p = temp("nottoml", Some("this is { not toml at all\n\x00\x01"));
    let (s, notices) = Settings::load(&p);
    assert_eq!(s, Settings::default());
    assert_eq!(notices.len(), 1, "{notices:?}");
}

#[test]
fn unknown_key_is_ignored_with_notice() {
    let p = temp("unknown", Some("colour = \"red\"\n[video]\nscale = { Fixed = 4 }\nbloom = true\n[network]\nport = 1\n"));
    let (s, notices) = Settings::load(&p);
    assert_eq!(s.video.scale, Scale::Fixed(4));
    for key in ["colour", "video.bloom", "network"] {
        assert!(notices.iter().any(|n| n.contains(key)), "no notice for {key}: {notices:?}");
    }
}

#[test]
fn a_section_that_is_not_a_table_falls_back() {
    let p = temp("section", Some("video = 3\n[audio]\nvolume = 10\n"));
    let (s, notices) = Settings::load(&p);
    assert_eq!(s.video, Video::default());
    assert_eq!(s.audio.volume, 10);
    assert!(notices.iter().any(|n| n.contains("video")), "{notices:?}");
}

#[test]
fn load_never_writes() {
    let text = "[video]\nscale = { Fixed = 99 }\nmystery = 1\n";
    let p = temp("nowrite", Some(text));
    let _ = Settings::load(&p);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
}

#[test]
fn settings_live_beside_the_executable() {
    let p = settings_path();
    assert_eq!(p.file_name().unwrap(), "cfgame.toml");
    assert_eq!(p.parent(), std::env::current_exe().unwrap().parent());
}

#[test]
fn controls_round_trip_and_bad_ones_fall_back() {
    use cfgame::controls::{Control, Input};
    let p = temp("controls", None);
    let mut s = Settings::default();
    s.controls.bind(0, Control::A, Input::Key("KeyM".into()));
    s.controls.deadzone = 35;
    s.save(&p).unwrap();
    let (back, notices) = Settings::load(&p);
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(back.controls, s.controls);

    let p = temp("badcontrols", Some("[controls]
deadzone = 250
players = 7
"));
    let (s, notices) = Settings::load(&p);
    assert_eq!(s.controls, cfgame::controls::Controls::default());
    assert!(notices.iter().any(|n| n.contains("controls.deadzone")), "{notices:?}");
    assert!(notices.iter().any(|n| n.contains("controls.players")), "{notices:?}");
}

#[test]
fn escape_in_the_file_is_dropped_with_notice() {
    let text = "[controls]
[[controls.players]]
keyboard = true
bindings = [[\"Start\", { Key = \"Escape\" }], [\"A\", { Key = \"KeyK\" }]]
[[controls.players]]
keyboard = false
";
    let (s, notices) = Settings::load(&temp("esc", Some(text)));
    let b = &s.controls.players[0].bindings;
    assert_eq!(b.len(), 1, "{b:?}");
    assert!(notices.iter().any(|n| n.contains("Esc")), "{notices:?}");
}

/// A hand-edited player section keeps the defaults for what it leaves out.
#[test]
fn a_partial_player_section_keeps_the_rest_of_its_defaults() {
    let text = "[controls]
[[controls.players]]
keyboard = false
[[controls.players]]
keyboard = true
";
    let (s, notices) = Settings::load(&temp("partial", Some(text)));
    let d = cfgame::controls::Controls::default();
    assert!(!s.controls.players[0].keyboard);
    assert_eq!(s.controls.players[0].bindings, d.players[0].bindings, "player 1 keeps the default bindings");
    assert_eq!(s.controls.players[0].pad, d.players[0].pad);
    assert!(s.controls.players[1].keyboard);
    assert_eq!(s.controls.players[1].pad, d.players[1].pad, "player 2 keeps the second gamepad");
    assert_eq!(s.controls.players[1].bindings, d.players[1].bindings);
    assert!(notices.is_empty(), "{notices:?}");
}

/// One unreadable binding is dropped by itself, with a short notice.
#[test]
fn one_bad_binding_drops_only_itself() {
    let text = "[controls]
[[controls.players]]
bindings = [[\"A\", { Key = \"KeyM\" }], [\"Jump\", { Key = \"KeyN\" }]]
mystery = 1
[[controls.players]]
";
    let (s, notices) = Settings::load(&temp("onebad", Some(text)));
    let b = &s.controls.players[0].bindings;
    assert_eq!(b.len(), 1, "{b:?}");
    assert_eq!(s.controls.players[1], cfgame::controls::Controls::default().players[1], "player 2 untouched");
    assert!(notices.iter().any(|n| n.contains("controls.players[1].bindings") && n.contains("Jump")), "{notices:?}");
    assert!(notices.iter().any(|n| n.contains("mystery")), "{notices:?}");
    assert!(notices.iter().all(|n| n.len() < 160), "short notices: {notices:?}");
}

/// A player set to no gamepad stays that way across a save and load.
#[test]
fn no_gamepad_round_trips() {
    let p = temp("nopad", None);
    let mut s = Settings::default();
    s.controls.players[1].pad = None;
    s.save(&p).unwrap();
    let (back, notices) = Settings::load(&p);
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(back.controls.players[1].pad, None);
}

/// A gamepad button gilrs could not name ("Unknown") matches nothing and
/// was only ever bound by a device it cannot read: loading drops it.
#[test]
fn an_unknown_pad_button_binding_is_dropped() {
    use cfgame::controls::{Control, Input};
    let p = temp("unknownpad", None);
    let mut s = Settings::default();
    s.controls.players[0].bindings.push((Control::Right, Input::Pad("Unknown".into())));
    s.save(&p).unwrap();
    let (back, _) = Settings::load(&p);
    assert!(!back.controls.players[0].bindings.iter().any(|(_, i)| *i == Input::Pad("Unknown".into())));
    assert_eq!(back.controls, Settings::default().controls);
}

/// Online input delay: 2 frames unless set, kept when saved, and a value
/// past 4 falls back with a notice.
#[test]
fn online_input_delay_defaults_saves_and_checks() {
    assert_eq!(Settings::default().online.input_delay, 2);
    assert!(Settings::default().online.auto_delay, "chosen from ping unless set");
    let p = temp("online", None);
    let mut s = Settings::default();
    s.online.input_delay = 3;
    s.save(&p).unwrap();
    let (back, notices) = Settings::load(&p);
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(back.online.input_delay, 3);
    let p = temp("badonline", Some("[online]\ninput_delay = 9\n"));
    let (s, notices) = Settings::load(&p);
    assert_eq!(s.online.input_delay, 2);
    assert!(notices.iter().any(|n| n.contains("online.input_delay")), "{notices:?}");
}

/// The Players list's settings: no name or key until first used, kept when
/// saved, and a relay that is not a WebSocket address falls back to the
/// built-in relays with a notice.
#[test]
fn players_settings_default_save_and_check() {
    let d = Settings::default();
    assert!(d.players.name.is_empty() && d.players.key.is_empty() && d.players.hidden.is_empty() && d.players.relays.is_empty());
    let p = temp("players", None);
    let mut s = Settings::default();
    s.players.name = "Bob".into();
    s.players.key = "11".repeat(32);
    s.players.hidden = vec!["22".repeat(32)];
    s.players.relays = vec!["wss://relay.example".into()];
    s.save(&p).unwrap();
    let (back, notices) = Settings::load(&p);
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(back.players, s.players);
    let p = temp("badplayers", Some("[players]\nrelays = [\"http://not-a-relay\"]\nkey = \"xyz\"\n"));
    let (s, notices) = Settings::load(&p);
    assert!(s.players.relays.is_empty() && s.players.key.is_empty());
    assert!(notices.iter().any(|n| n.contains("players.relays")), "{notices:?}");
    assert!(notices.iter().any(|n| n.contains("players.key")), "{notices:?}");
}

/// Settings saved before 16:9 existed say 4:3 ("Bars", the old default):
/// they move to 16:9 once. A 4:3 picture chosen since is kept.
#[test]
fn old_settings_move_to_16_9_once() {
    use cfgame::settings::Aspect;
    assert_eq!(Settings::default().video.aspect, Aspect::Wide);
    let p = temp("oldaspect", Some("[video]\naspect = \"Bars\"\n"));
    let (s, notices) = Settings::load(&p);
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(s.video.aspect, Aspect::Wide, "a pre-16:9 file moves to 16:9");
    // Saved again (now marked as knowing 16:9), a chosen 4:3 stays 4:3.
    let mut s = s;
    s.video.aspect = Aspect::Bars;
    let p = temp("chosen43", None);
    s.save(&p).unwrap();
    assert_eq!(Settings::load(&p).0.video.aspect, Aspect::Bars);
}
