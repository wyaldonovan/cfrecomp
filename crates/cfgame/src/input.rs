//! Keyboard and gamepads to N64 controllers.
//!
//! The keyboard always plays controller 1, together with the first gamepad;
//! the second gamepad plays controller 2. Controller 1 is always plugged in.

use n64types::{buttons, PadState};

/// The N64 controls a key can press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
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

#[derive(Debug, Clone, Default)]
pub struct KeyState {
    down: Vec<Key>,
}

impl KeyState {
    pub fn press(&mut self, k: Key) {
        if !self.down.contains(&k) {
            self.down.push(k);
        }
    }

    pub fn release(&mut self, k: Key) {
        self.down.retain(|&d| d != k);
    }

    pub fn is_down(&self, k: Key) -> bool {
        self.down.contains(&k)
    }
}

/// One gamepad, already in N64 terms.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GamepadState {
    pub buttons: u16,
    pub x: i8,
    pub y: i8,
}

/// Full stick deflection a direction key gives.
const STICK: i8 = 80;

fn keyboard_pad(k: &KeyState) -> PadState {
    let map = [
        (Key::Up, buttons::D_UP),
        (Key::Down, buttons::D_DOWN),
        (Key::Left, buttons::D_LEFT),
        (Key::Right, buttons::D_RIGHT),
        (Key::A, buttons::A),
        (Key::B, buttons::B),
        (Key::Z, buttons::Z),
        (Key::Start, buttons::START),
        (Key::L, buttons::L),
        (Key::R, buttons::R),
        (Key::CUp, buttons::C_UP),
        (Key::CDown, buttons::C_DOWN),
        (Key::CLeft, buttons::C_LEFT),
        (Key::CRight, buttons::C_RIGHT),
    ];
    let mut p = PadState::default();
    for (key, bit) in map {
        if k.is_down(key) {
            p.buttons |= bit;
        }
    }
    p.x = (k.is_down(Key::Right) as i8 - k.is_down(Key::Left) as i8) * STICK;
    p.y = (k.is_down(Key::Up) as i8 - k.is_down(Key::Down) as i8) * STICK;
    p
}

fn add_axis(a: i8, b: i8) -> i8 {
    (a as i16 + b as i16).clamp(-STICK as i16 - 5, STICK as i16 + 5) as i8
}

/// The four controllers the game sees.
pub fn pads_from(keys: &KeyState, gamepads: &[GamepadState]) -> [PadState; 4] {
    let mut pads = [PadState::default(); 4];
    pads[0] = keyboard_pad(keys);
    if let Some(g) = gamepads.first() {
        pads[0].buttons |= g.buttons;
        pads[0].x = add_axis(pads[0].x, g.x);
        pads[0].y = add_axis(pads[0].y, g.y);
    }
    if let Some(g) = gamepads.get(1) {
        pads[1] = PadState { buttons: g.buttons, x: g.x, y: g.y };
    }
    pads
}

/// Which controllers are plugged in: controller 1 always.
pub fn present_from(gamepads: &[GamepadState]) -> [bool; 4] {
    [true, gamepads.len() >= 2, false, false]
}
