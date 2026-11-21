use cfgame::audio::AudioOut;
use cfgame::input::{pads_from, present_from, GamepadState, Key, KeyState};
use cfgame::window::{surface_action, SurfaceAction};
use n64types::buttons;

#[test]
fn keyboard_is_pad1_without_gamepads() {
    let mut k = KeyState::default();
    k.press(Key::A);
    k.press(Key::Right);
    let pads = pads_from(&k, &[]);
    assert_eq!(pads[0].buttons & buttons::A, buttons::A);
    assert_eq!(pads[0].buttons & buttons::D_RIGHT, buttons::D_RIGHT);
    assert!(pads[0].x > 0, "right also pushes the stick");
    assert_eq!(pads[1].buttons, 0);
}

#[test]
fn releasing_a_key_releases_the_button() {
    let mut k = KeyState::default();
    k.press(Key::Start);
    k.release(Key::Start);
    assert_eq!(pads_from(&k, &[])[0].buttons, 0);
}

#[test]
fn first_gamepad_and_keyboard_share_pad1_second_gamepad_is_pad2() {
    let mut k = KeyState::default();
    k.press(Key::B);
    let g1 = GamepadState { buttons: buttons::Z, x: -40, y: 0 };
    let g2 = GamepadState { buttons: buttons::START, x: 0, y: 70 };
    let pads = pads_from(&k, &[g1, g2]);
    assert_eq!(pads[0].buttons, buttons::B | buttons::Z);
    assert_eq!(pads[0].x, -40);
    assert_eq!(pads[1].buttons, buttons::START);
    assert_eq!(pads[1].y, 70);
}

#[test]
fn gamepad_unplug_keeps_pad1_present() {
    assert_eq!(present_from(&[]), [true, false, false, false]);
    let g = GamepadState::default();
    assert_eq!(present_from(&[g, g]), [true, true, false, false]);
    assert_eq!(present_from(&[g]), [true, false, false, false]);
}

#[test]
fn no_audio_device_runs_silent() {
    let mut a = AudioOut::silent();
    assert!(a.is_silent());
    let start = std::time::Instant::now();
    for _ in 0..10 {
        a.push(&[0i16; 1000], 32000);
    }
    assert!(start.elapsed().as_millis() < 100, "push never waits");
}

#[test]
fn zero_size_surface_skips_draw() {
    assert_eq!(surface_action(0, 0), SurfaceAction::Skip);
    assert_eq!(surface_action(640, 0), SurfaceAction::Skip);
    assert_eq!(surface_action(640, 480), SurfaceAction::Draw);
}

#[test]
fn wav_header_and_data() {
    let bytes = cfgame::wav::encode(&[1, -1, 2, -2], 32000);
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..16], b"WAVEfmt ");
    assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 32000);
    assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 2, "stereo");
    assert_eq!(&bytes[44..52], &[1, 0, 0xFF, 0xFF, 2, 0, 0xFE, 0xFF]);
}

#[test]
fn present_mode_falls_back() {
    use cfgame::window::choose_present_mode;
    use wgpu::PresentMode::*;
    assert_eq!(choose_present_mode(true, &[Fifo, Immediate, Mailbox]), Fifo);
    assert_eq!(choose_present_mode(false, &[Fifo, Immediate, Mailbox]), Immediate);
    assert_eq!(choose_present_mode(false, &[Fifo, Mailbox]), Mailbox);
    assert_eq!(choose_present_mode(false, &[Fifo]), Fifo);
    assert_eq!(choose_present_mode(true, &[]), Fifo, "Fifo is always supported");
}
