use cfgame::audio::AudioOut;
use cfgame::window::{surface_action, SurfaceAction};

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
