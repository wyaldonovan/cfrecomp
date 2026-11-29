//! The settings file, `cfgame.toml` beside the game.
//!
//! Loading never fails and never writes: a missing file gives the defaults,
//! and anything unreadable, out of range or unknown falls back field by
//! field with a notice for the menu to show. The file is written only when
//! the player changes a setting.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use toml::{Table, Value};

/// The settings file's format: 2 since the 16:9 picture (a file without a
/// version is older, and its 4:3 default moves to 16:9 once).
pub const SETTINGS_VERSION: u32 = 2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The player's ROM, remembered after the first run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rom: Option<PathBuf>,
    /// The format this file was written in (see `SETTINGS_VERSION`).
    pub version: u32,
    pub video: Video,
    pub audio: Audio,
    pub controls: Controls,
    pub text: Text,
    pub online: Online,
    pub players: Players,
    pub game: Game,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            rom: None,
            version: SETTINGS_VERSION,
            video: Video::default(),
            audio: Audio::default(),
            controls: Controls::default(),
            text: Text::default(),
            online: Online::default(),
            players: Players::default(),
            game: Game::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scale {
    /// 1..=8 times the game's 320x240.
    Fixed(u32),
    /// As sharp as the window allows (up to 8x).
    MatchWindow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Aspect {
    /// 4:3 with black bars.
    Bars,
    Stretch,
    /// 16:9: the game drawn wider, seeing more of each arena (see
    /// `render::Aspect::Wide`). Rendering only, so online play is unchanged.
    Wide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Filter {
    /// The game's own choice per texture.
    Game,
    Sharp,
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowMode {
    Windowed,
    Borderless,
    Fullscreen,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    pub scale: Scale,
    pub aspect: Aspect,
    pub filter: Filter,
    pub vsync: bool,
    pub window: WindowMode,
}

impl Default for Video {
    fn default() -> Self {
        Video { scale: Scale::Fixed(2), aspect: Aspect::Wide, filter: Filter::Game, vsync: true, window: WindowMode::Windowed }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    /// 0..=100.
    pub volume: u8,
}

impl Default for Audio {
    fn default() -> Self {
        Audio { volume: 80 }
    }
}

pub use crate::controls::Controls;
use crate::controls::{Control, Input, PlayerControls, MENU_KEY};

/// The start of `v` as written, for a notice.
fn short(v: &Value) -> String {
    let t = v.to_string();
    if t.chars().count() > 40 {
        format!("{}...", t.chars().take(40).collect::<String>())
    } else {
        t
    }
}

/// One `[[controls.players]]` section over that player's defaults: what it
/// leaves out keeps the default, an unreadable binding is dropped by itself.
fn player(v: &Value, p: usize, into: &mut PlayerControls, n: &mut Vec<String>) {
    let section = format!("controls.players[{}]", p + 1);
    let Value::Table(t) = v else {
        n.push(format!("{section} should be a section; using its defaults"));
        return;
    };
    unknown(t, &section, &["keyboard", "pad", "bindings"], n);
    field(t, &section, "keyboard", &mut into.keyboard, |_| true, n);
    if let Some(pad) = t.get("pad") {
        match pad.as_integer() {
            Some(id) => into.pad = (id >= 0).then_some(id as usize),
            None => n.push(format!("{section}.pad = {} is not a gamepad number; using the default", short(pad))),
        }
    }
    match t.get("bindings") {
        None => {}
        Some(Value::Array(list)) => {
            into.bindings = list
                .iter()
                .filter_map(|b| match b.clone().try_into::<(Control, Input)>() {
                    Ok(x) => Some(x),
                    Err(_) => {
                        n.push(format!("{section}.bindings: {} is not a binding we understand; dropped", short(b)));
                        None
                    }
                })
                .collect();
        }
        Some(other) => n.push(format!("{section}.bindings = {} is not a list of bindings; using the default", short(other))),
    }
}

/// The Players list: this player's name and key, the players they hid,
/// and relays to use instead of the built-in ones.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Players {
    /// Shown in the list (3 to 16 characters); asked for the first time.
    pub name: String,
    /// This player's secret key (64 hex digits), made on first use.
    pub key: String,
    /// Public keys never shown or heard from.
    pub hidden: Vec<String>,
    /// WebSocket addresses of relays; empty for the built-in ones.
    pub relays: Vec<String>,
}

fn is_key_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Online {
    /// Choose the input delay from the ping (recommended).
    pub auto_delay: bool,
    /// Frames each player's input waits before it takes effect online
    /// (0 to 4) when not chosen from the ping: more hides more lag, less
    /// feels quicker.
    pub input_delay: u8,
}

impl Default for Online {
    fn default() -> Self {
        Online { auto_delay: true, input_delay: 2 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Text {
    /// Redraw the game's text from a sharp font.
    pub replace: bool,
}

impl Default for Text {
    fn default() -> Self {
        Text { replace: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    /// Every secret fighter selectable from the start.
    pub unlock_all: bool,
    /// Each fighter's moves in the side bars during a fight.
    pub move_lists: bool,
}

impl Default for Game {
    fn default() -> Self {
        Game { unlock_all: true, move_lists: true }
    }
}

/// `cfgame.toml` beside the executable.
pub fn settings_path() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cfgame"));
    exe.with_file_name("cfgame.toml")
}

fn name(section: &str, key: &str) -> String {
    if section.is_empty() {
        key.to_string()
    } else {
        format!("{section}.{key}")
    }
}

/// Reads one field: absent keeps the default silently; unreadable or
/// rejected by `valid` keeps the default with a notice.
fn field<T: DeserializeOwned>(t: &Table, section: &str, key: &str, into: &mut T, valid: impl Fn(&T) -> bool, notices: &mut Vec<String>) {
    let Some(v) = t.get(key) else { return };
    match v.clone().try_into::<T>() {
        Ok(x) if valid(&x) => *into = x,
        _ => notices.push(format!("{} = {v} is not a setting we understand; using the default", name(section, key))),
    }
}

fn unknown(t: &Table, section: &str, known: &[&str], notices: &mut Vec<String>) {
    for k in t.keys().filter(|k| !known.contains(&k.as_str())) {
        notices.push(format!("{} is not a setting we know; ignored", name(section, k)));
    }
}

/// The section's table, or a notice when it is something else.
fn section<'a>(t: &'a Table, key: &str, notices: &mut Vec<String>) -> Option<&'a Table> {
    match t.get(key) {
        None => None,
        Some(Value::Table(s)) => Some(s),
        Some(_) => {
            notices.push(format!("{key} should be a [{key}] section; using its defaults"));
            None
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> (Settings, Vec<String>) {
        let mut s = Settings::default();
        let mut notices = Vec::new();
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (s, notices),
            Err(e) => {
                notices.push(format!("could not read {}: {e}; using the default settings", path.display()));
                return (s, notices);
            }
        };
        let t: Table = match text.parse() {
            Ok(t) => t,
            Err(e) => {
                let first = e.to_string().lines().next().unwrap_or("").to_string();
                notices.push(format!("{} is not a settings file we can read ({first}); using the default settings", path.display()));
                return (s, notices);
            }
        };
        let n = &mut notices;
        unknown(&t, "", &["rom", "version", "video", "audio", "controls", "text", "game", "online", "players"], n);
        field(&t, "", "rom", &mut s.rom, |_| true, n);
        let mut written_in = 1;
        field(&t, "", "version", &mut written_in, |_| true, n);
        if let Some(v) = section(&t, "video", n) {
            unknown(v, "video", &["scale", "aspect", "filter", "vsync", "window"], n);
            field(v, "video", "scale", &mut s.video.scale, |x| !matches!(x, Scale::Fixed(k) if !(1..=8).contains(k)), n);
            field(v, "video", "aspect", &mut s.video.aspect, |_| true, n);
            field(v, "video", "filter", &mut s.video.filter, |_| true, n);
            field(v, "video", "vsync", &mut s.video.vsync, |_| true, n);
            field(v, "video", "window", &mut s.video.window, |_| true, n);
        }
        if let Some(a) = section(&t, "audio", n) {
            unknown(a, "audio", &["volume"], n);
            field(a, "audio", "volume", &mut s.audio.volume, |v| *v <= 100, n);
        }
        if let Some(c) = section(&t, "controls", n) {
            unknown(c, "controls", &["players", "deadzone"], n);
            match c.get("players") {
                None => {}
                Some(Value::Array(players)) => {
                    for (p, v) in players.iter().enumerate() {
                        if p >= 2 {
                            n.push(format!("controls.players has {} players; only 2 are used", players.len()));
                            break;
                        }
                        player(v, p, &mut s.controls.players[p], n);
                    }
                }
                Some(_) => n.push("controls.players should be a list of [[controls.players]] sections; using the default controls".into()),
            }
            field(c, "controls", "deadzone", &mut s.controls.deadzone, |d| *d <= 90, n);
            for (p, pc) in s.controls.players.iter_mut().enumerate() {
                // An unnamed gamepad button matches nothing: drop it quietly.
                pc.bindings.retain(|(_, i)| *i != Input::Pad("Unknown".into()));
                let before = pc.bindings.len();
                pc.bindings.retain(|(_, i)| *i != Input::Key(MENU_KEY.into()));
                if pc.bindings.len() != before {
                    n.push(format!("player {} had Esc bound; Esc always opens the menu, so it was dropped", p + 1));
                }
            }
        }
        if let Some(g) = section(&t, "game", n) {
            unknown(g, "game", &["unlock_all", "move_lists"], n);
            field(g, "game", "unlock_all", &mut s.game.unlock_all, |_| true, n);
            field(g, "game", "move_lists", &mut s.game.move_lists, |_| true, n);
        }
        if let Some(pl) = section(&t, "players", n) {
            unknown(pl, "players", &["name", "key", "hidden", "relays"], n);
            field(pl, "players", "name", &mut s.players.name, |x: &String| x.chars().count() <= 16 && !x.chars().any(char::is_control), n);
            // The secret key is never repeated in a notice.
            if let Some(v) = pl.get("key") {
                match v.as_str() {
                    Some(k) if k.is_empty() || is_key_hex(k) => s.players.key = k.to_string(),
                    _ => n.push("players.key is not a valid key (64 hex digits); a new one will be made".into()),
                }
            }
            field(pl, "players", "hidden", &mut s.players.hidden, |x: &Vec<String>| x.iter().all(|k| is_key_hex(k)), n);
            field(
                pl,
                "players",
                "relays",
                &mut s.players.relays,
                |x: &Vec<String>| x.iter().all(|r| r.starts_with("wss://") || r.starts_with("ws://")),
                n,
            );
        }
        if let Some(o) = section(&t, "online", n) {
            unknown(o, "online", &["auto_delay", "input_delay"], n);
            field(o, "online", "auto_delay", &mut s.online.auto_delay, |_| true, n);
            field(o, "online", "input_delay", &mut s.online.input_delay, |d| *d <= 4, n);
        }
        if let Some(x) = section(&t, "text", n) {
            unknown(x, "text", &["replace"], n);
            field(x, "text", "replace", &mut s.text.replace, |_| true, n);
        }
        if written_in < 2 && s.video.aspect == Aspect::Bars {
            // Written before 16:9 existed, when 4:3 was the default.
            s.video.aspect = Aspect::Wide;
        }
        s.version = SETTINGS_VERSION;
        (s, notices)
    }

    /// Writes the file whole: to `<path>.tmp`, then renamed over the old one.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }
}

impl From<Filter> for render::Filter {
    fn from(f: Filter) -> render::Filter {
        match f {
            Filter::Game => render::Filter::Game,
            Filter::Sharp => render::Filter::Sharp,
            Filter::Smooth => render::Filter::Smooth,
        }
    }
}

impl Scale {
    /// The fixed scale, or `None` to match the window.
    pub fn fixed(self) -> Option<u32> {
        match self {
            Scale::Fixed(k) => Some(k),
            Scale::MatchWindow => None,
        }
    }
}
