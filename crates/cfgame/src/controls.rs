//! Keyboard and gamepads to N64 controllers, rebindable, for two players.
//!
//! Each player has bindings from keys (winit `KeyCode` names) and gamepad
//! buttons (gilrs `Button` names) to N64 controls. Player 1 has the
//! keyboard and gamepad 0, player 2 gamepad 1. A player's gamepad is named
//! by its gilrs id, which a reconnected gamepad gets back: unplugged, that
//! player goes neutral and their port is unplugged; plugged back in, they
//! carry on in the same port. The left stick is the analog stick and the
//! right stick the C buttons, on every gamepad.

use n64types::{buttons, PadState};
use serde::{Deserialize, Serialize};

/// The N64 controls a key or button can press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Control {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    Z,
    Start,
    L,
    R,
    CUp,
    CDown,
    CLeft,
    CRight,
}

impl Control {
    pub const ALL: [Control; 14] = [
        Control::Up,
        Control::Down,
        Control::Left,
        Control::Right,
        Control::A,
        Control::B,
        Control::Z,
        Control::Start,
        Control::L,
        Control::R,
        Control::CUp,
        Control::CDown,
        Control::CLeft,
        Control::CRight,
    ];

    pub fn bit(self) -> u16 {
        match self {
            Control::Up => buttons::D_UP,
            Control::Down => buttons::D_DOWN,
            Control::Left => buttons::D_LEFT,
            Control::Right => buttons::D_RIGHT,
            Control::A => buttons::A,
            Control::B => buttons::B,
            Control::Z => buttons::Z,
            Control::Start => buttons::START,
            Control::L => buttons::L,
            Control::R => buttons::R,
            Control::CUp => buttons::C_UP,
            Control::CDown => buttons::C_DOWN,
            Control::CLeft => buttons::C_LEFT,
            Control::CRight => buttons::C_RIGHT,
        }
    }

    /// The name the menu shows.
    pub fn label(self) -> &'static str {
        match self {
            Control::Up => "Up",
            Control::Down => "Down",
            Control::Left => "Left",
            Control::Right => "Right",
            Control::A => "A",
            Control::B => "B",
            Control::Z => "Z",
            Control::Start => "Start",
            Control::L => "L",
            Control::R => "R",
            Control::CUp => "C Up",
            Control::CDown => "C Down",
            Control::CLeft => "C Left",
            Control::CRight => "C Right",
        }
    }

    /// Stick deflection the direction controls also give: fighters walk
    /// with the stick, menus move with the D-pad.
    fn stick(self) -> (i8, i8) {
        match self {
            Control::Up => (0, STICK),
            Control::Down => (0, -STICK),
            Control::Left => (-STICK, 0),
            Control::Right => (STICK, 0),
            _ => (0, 0),
        }
    }
}

/// A key or gamepad button, by name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Input {
    /// A winit `KeyCode` name, e.g. "KeyK".
    Key(String),
    /// A gilrs `Button` name, e.g. "South".
    Pad(String),
}

impl Input {
    fn same_kind(&self, o: &Input) -> bool {
        matches!((self, o), (Input::Key(_), Input::Key(_)) | (Input::Pad(_), Input::Pad(_)))
    }

    /// The name the menu shows.
    pub fn label(&self) -> String {
        match self {
            Input::Key(k) => k.strip_prefix("Key").or_else(|| k.strip_prefix("Digit")).unwrap_or(k).to_string(),
            Input::Pad(b) => match b.strip_prefix("Raw") {
                Some(n) => format!("Pad button {n}"),
                None => format!("Pad {b}"),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerControls {
    /// The keyboard plays for this player.
    pub keyboard: bool,
    /// The gilrs id of this player's gamepad (written -1 for none).
    #[serde(with = "pad_id")]
    pub pad: Option<usize>,
    pub bindings: Vec<(Control, Input)>,
}

impl Default for PlayerControls {
    fn default() -> Self {
        PlayerControls { keyboard: false, pad: None, bindings: Vec::new() }
    }
}

/// A gamepad id in the settings file: -1 is no gamepad, so a player set to
/// none stays none rather than falling back to the default pad.
pub mod pad_id {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<usize>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i64(v.map_or(-1, |id| id as i64))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<usize>, D::Error> {
        let v = i64::deserialize(d)?;
        Ok((v >= 0).then_some(v as usize))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Controls {
    pub players: [PlayerControls; 2],
    /// Left stick dead zone, percent of full deflection.
    pub deadzone: u8,
}

const DEFAULT_KEYS: [(Control, &str); 18] = [
    (Control::Up, "ArrowUp"),
    (Control::Up, "KeyW"),
    (Control::Down, "ArrowDown"),
    (Control::Down, "KeyS"),
    (Control::Left, "ArrowLeft"),
    (Control::Left, "KeyA"),
    (Control::Right, "ArrowRight"),
    (Control::Right, "KeyD"),
    (Control::A, "KeyK"),
    (Control::B, "KeyJ"),
    (Control::Z, "Space"),
    (Control::Start, "Enter"),
    (Control::L, "KeyQ"),
    (Control::R, "KeyE"),
    (Control::CUp, "KeyI"),
    (Control::CDown, "KeyL"),
    (Control::CLeft, "KeyU"),
    (Control::CRight, "KeyO"),
];

const DEFAULT_PAD: [(Control, &str); 13] = [
    (Control::A, "South"),
    (Control::B, "West"),
    (Control::CLeft, "North"),
    (Control::CDown, "East"),
    (Control::Z, "LeftTrigger2"),
    (Control::Z, "RightTrigger2"),
    (Control::L, "LeftTrigger"),
    (Control::R, "RightTrigger"),
    (Control::Start, "Start"),
    (Control::Up, "DPadUp"),
    (Control::Down, "DPadDown"),
    (Control::Left, "DPadLeft"),
    (Control::Right, "DPadRight"),
];

fn pad_bindings() -> Vec<(Control, Input)> {
    DEFAULT_PAD.iter().map(|&(c, b)| (c, Input::Pad(b.into()))).collect()
}

impl Default for Controls {
    fn default() -> Self {
        let mut p1 = PlayerControls { keyboard: true, pad: Some(0), bindings: Vec::new() };
        p1.bindings.extend(DEFAULT_KEYS.iter().map(|&(c, k)| (c, Input::Key(k.into()))));
        p1.bindings.extend(pad_bindings());
        let p2 = PlayerControls { keyboard: false, pad: Some(1), bindings: pad_bindings() };
        Controls { players: [p1, p2], deadzone: 20 }
    }
}

/// The key Esc: always the menu, never a control.
pub const MENU_KEY: &str = "Escape";

impl Controls {
    /// Binds `input` to `control` for `player`, replacing that control's
    /// other input of the same kind. The input leaves every other control
    /// and player; the notice says what it replaced. Esc is refused.
    pub fn bind(&mut self, player: usize, control: Control, input: Input) -> Option<String> {
        if input == Input::Key(MENU_KEY.into()) {
            return Some("Esc always opens the menu".into());
        }
        let mut replaced = Vec::new();
        let my_pad = self.players[player.min(1)].pad;
        for (p, pc) in self.players.iter_mut().enumerate() {
            // Keys are one keyboard; a button is the same only on the same gamepad.
            if matches!(input, Input::Pad(_)) && p != player && (pc.pad.is_none() || pc.pad != my_pad) {
                continue;
            }
            pc.bindings.retain(|(c, i)| {
                if *i != input || (p == player && *c == control) {
                    return true;
                }
                replaced.push(format!("player {} {}", p + 1, c.label()));
                false
            });
        }
        let pc = &mut self.players[player.min(1)];
        pc.bindings.retain(|(c, i)| !(*c == control && i.same_kind(&input)));
        pc.bindings.push((control, input.clone()));
        (!replaced.is_empty()).then(|| format!("{} was {}; now player {} {}", input.label(), replaced.join(", "), player.min(1) + 1, control.label()))
    }

    /// A gamepad that came back as a new device (another port, Bluetooth)
    /// gets a new id: when exactly one connected gamepad belongs to nobody
    /// and a player's gamepad is missing, that player takes it. Returns a
    /// notice when it does.
    pub fn adopt(&mut self, connected: &[usize]) -> Option<String> {
        // One gamepad, and it is player 2's while player 1's is missing:
        // player 1 takes it (gilrs ids change from run to run).
        if let ([only], Some(mine), Some(theirs)) = (connected, self.players[0].pad, self.players[1].pad) {
            if mine != *only && theirs == *only {
                self.players[0].pad = Some(theirs);
                self.players[1].pad = Some(mine);
                return Some("The only gamepad connected: player 1 plays with it now".into());
            }
        }
        let claimed: Vec<usize> = self.players.iter().filter_map(|p| p.pad).collect();
        let free: Vec<usize> = connected.iter().copied().filter(|id| !claimed.contains(id)).collect();
        let [id] = free[..] else { return None };
        let p = self.players.iter().position(|pc| pc.pad.is_some_and(|mine| !connected.contains(&mine)))?;
        self.players[p].pad = Some(id);
        Some(format!("A gamepad came back as a new device: player {} plays with it now", p + 1))
    }

    /// The inputs bound to one player's control.
    pub fn inputs(&self, player: usize, control: Control) -> Vec<&Input> {
        self.players[player.min(1)].bindings.iter().filter(|(c, _)| *c == control).map(|(_, i)| i).collect()
    }
}

/// What the game knows of a connected gamepad, to choose which to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PadInfo {
    pub id: usize,
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    /// gilrs knows its layout (buttons and sticks by name).
    pub mapped: bool,
}

/// The gamepads to use: all of them, layout known or not (an unknown one
/// plays by button number), except an unknown device that is a raw copy
/// of a known one with the same vendor and product (some pads show up
/// twice: the GameSir's raw twin read its sticks pinned at full tilt).
pub fn usable_pads(pads: &[PadInfo]) -> Vec<usize> {
    pads.iter()
        .filter(|p| {
            p.mapped || p.vid.is_none() || p.pid.is_none() || !pads.iter().any(|q| q.mapped && q.vid == p.vid && q.pid == p.pid)
        })
        .map(|p| p.id)
        .collect()
}

/// What a gamepad button does in the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKey {
    /// Opens or closes the menu (Back / View / Select, or the guide button).
    Toggle,
    Up,
    Down,
    Left,
    Right,
    /// Presses the highlighted item (A).
    Choose,
    /// One page back, or closes the menu (B).
    Back,
}

/// The menu keys among buttons just pressed (gilrs names).
pub fn menu_keys(pressed: &[String]) -> Vec<MenuKey> {
    pressed
        .iter()
        .filter_map(|b| match b.as_str() {
            "Select" | "Mode" => Some(MenuKey::Toggle),
            "DPadUp" => Some(MenuKey::Up),
            "DPadDown" => Some(MenuKey::Down),
            "DPadLeft" => Some(MenuKey::Left),
            "DPadRight" => Some(MenuKey::Right),
            "South" => Some(MenuKey::Choose),
            "East" => Some(MenuKey::Back),
            _ => None,
        })
        .collect()
}

/// The keys held now, by winit `KeyCode` name.
#[derive(Debug, Clone, Default)]
pub struct KeySet {
    down: Vec<String>,
}

impl KeySet {
    pub fn press(&mut self, k: &str) {
        if !self.is_down(k) {
            self.down.push(k.to_string());
        }
    }

    pub fn release(&mut self, k: &str) {
        self.down.retain(|d| d != k);
    }

    pub fn clear(&mut self) {
        self.down.clear();
    }

    pub fn is_down(&self, k: &str) -> bool {
        self.down.iter().any(|d| d == k)
    }
}

/// One gamepad as it is now: the gilrs `Button` names held, and the sticks
/// from -1 to 1 (up is positive).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GamepadState {
    pub pressed: Vec<String>,
    pub left: (f32, f32),
    pub right: (f32, f32),
}

/// Which gamepads' sticks have been seen at rest. A stick counts only after
/// that: some devices (a second, raw view of a controller) report a stick
/// pinned at full deflection with nobody touching it.
#[derive(Debug, Clone, Default)]
pub struct StickRest {
    /// (gilrs id, 0 left / 1 right) seen inside the dead zone.
    rested: Vec<(usize, u8)>,
}

impl StickRest {
    /// Zeroes each stick of gamepad `id` not yet seen at rest.
    pub fn filter(&mut self, id: usize, g: &mut GamepadState, deadzone: u8) {
        let dz = (deadzone.max(5) as f32) / 100.0;
        for (side, stick) in [(0u8, &mut g.left), (1u8, &mut g.right)] {
            let key = (id, side);
            if !self.rested.contains(&key) {
                if stick.0.abs() <= dz && stick.1.abs() <= dz {
                    self.rested.push(key);
                } else {
                    *stick = (0.0, 0.0);
                }
            }
        }
    }

    /// Forgets gamepads not connected now, so one plugged back in rests again.
    pub fn forget_missing(&mut self, connected: &[usize]) {
        self.rested.retain(|(id, _)| connected.contains(id));
    }
}

/// Full stick deflection a direction gives.
const STICK: i8 = 80;

fn add_axis(a: i8, b: i8) -> i8 {
    (a as i16 + b as i16).clamp(-STICK as i16 - 5, STICK as i16 + 5) as i8
}

fn analog(v: f32, deadzone: u8) -> i8 {
    let dz = (deadzone.min(90) as f32) / 100.0;
    let m = v.abs().min(1.0);
    if m <= dz {
        return 0;
    }
    (v.signum() * (m - dz) / (1.0 - dz) * STICK as f32).round() as i8
}

/// The four controllers the game sees, and which are plugged in. `pads`
/// lists the connected gamepads by gilrs id. Port 1 is always plugged in;
/// port 2 when player 2 has the keyboard or their gamepad is connected.
pub fn pads(controls: &Controls, keys: &KeySet, pads: &[(usize, GamepadState)]) -> ([PadState; 4], [bool; 4]) {
    let mut out = [PadState::default(); 4];
    let mut present = [true, false, false, false];
    for (p, pc) in controls.players.iter().enumerate() {
        let gamepad = pc.pad.and_then(|id| pads.iter().find(|(i, _)| *i == id)).map(|(_, g)| g);
        present[p] |= pc.keyboard || gamepad.is_some();
        let pad = &mut out[p];
        for (c, input) in &pc.bindings {
            let down = match input {
                Input::Key(k) => pc.keyboard && keys.is_down(k),
                Input::Pad(b) => gamepad.is_some_and(|g| g.pressed.iter().any(|x| x == b)),
            };
            if down && pad.buttons & c.bit() == 0 {
                pad.buttons |= c.bit();
                let (x, y) = c.stick();
                pad.x = add_axis(pad.x, x);
                pad.y = add_axis(pad.y, y);
            }
        }
        if let Some(g) = gamepad {
            pad.x = add_axis(pad.x, analog(g.left.0, controls.deadzone));
            pad.y = add_axis(pad.y, analog(g.left.1, controls.deadzone));
            let (rx, ry) = g.right;
            for (on, bit) in [(rx > 0.5, buttons::C_RIGHT), (rx < -0.5, buttons::C_LEFT), (ry > 0.5, buttons::C_UP), (ry < -0.5, buttons::C_DOWN)] {
                if on {
                    pad.buttons |= bit;
                }
            }
        }
    }
    (out, present)
}

/// One line for the controls page: what `player`'s controller sends the
/// game now, and what it came from (keys held, the gamepad's stick and
/// buttons), so input nobody means can be traced to its source.
pub fn live_input(controls: &Controls, keys: &KeySet, gamepads: &[(usize, GamepadState)], player: usize) -> String {
    let (out, _) = pads(controls, keys, gamepads);
    let pad = out[player];
    let sent: Vec<&str> = Control::ALL.iter().filter(|c| pad.buttons & c.bit() != 0).map(|c| c.label()).collect();
    let mut from = Vec::new();
    let pc = &controls.players[player];
    if pc.keyboard && !keys.down.is_empty() {
        from.push(format!("keys {}", keys.down.join(" ")));
    }
    if let Some(g) = pc.pad.and_then(|id| gamepads.iter().find(|(i, _)| *i == id)).map(|(_, g)| g) {
        if g.left != (0.0, 0.0) {
            from.push(format!("left stick {:.2}, {:.2}", g.left.0, g.left.1));
        }
        if g.right != (0.0, 0.0) {
            from.push(format!("right stick {:.2}, {:.2}", g.right.0, g.right.1));
        }
        if !g.pressed.is_empty() {
            from.push(format!("buttons {}", g.pressed.join(" ")));
        }
    }
    format!(
        "Sending: stick {}, {}  {}   From: {}",
        pad.x,
        pad.y,
        if sent.is_empty() { "no buttons".to_string() } else { sent.join(" ") },
        if from.is_empty() { "nothing held".to_string() } else { from.join(", ") }
    )
}
