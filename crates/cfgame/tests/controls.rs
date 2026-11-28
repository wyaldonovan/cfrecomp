//! Rebindable controls for two players, keyboard and gamepads.

use cfgame::controls::*;
use n64types::buttons;

fn key(k: &str) -> Input {
    Input::Key(k.into())
}

fn pad(b: &str) -> Input {
    Input::Pad(b.into())
}

fn held(names: &[&str]) -> GamepadState {
    GamepadState { pressed: names.iter().map(|s| s.to_string()).collect(), ..Default::default() }
}

fn keys(names: &[&str]) -> KeySet {
    let mut k = KeySet::default();
    for n in names {
        k.press(n);
    }
    k
}

#[test]
fn defaults_match_milestone_2() {
    let c = Controls::default();
    let old_keys = [
        ("ArrowUp", buttons::D_UP),
        ("KeyW", buttons::D_UP),
        ("ArrowDown", buttons::D_DOWN),
        ("KeyS", buttons::D_DOWN),
        ("ArrowLeft", buttons::D_LEFT),
        ("KeyA", buttons::D_LEFT),
        ("ArrowRight", buttons::D_RIGHT),
        ("KeyD", buttons::D_RIGHT),
        ("KeyK", buttons::A),
        ("KeyJ", buttons::B),
        ("Space", buttons::Z),
        ("Enter", buttons::START),
        ("KeyQ", buttons::L),
        ("KeyE", buttons::R),
        ("KeyI", buttons::C_UP),
        ("KeyL", buttons::C_DOWN),
        ("KeyU", buttons::C_LEFT),
        ("KeyO", buttons::C_RIGHT),
    ];
    for (k, bit) in old_keys {
        let (p, present) = pads(&c, &keys(&[k]), &[]);
        assert_eq!(p[0].buttons, bit, "key {k}");
        assert_eq!(present, [true, false, false, false]);
    }
    let (p, _) = pads(&c, &keys(&["ArrowRight", "ArrowUp"]), &[]);
    assert_eq!((p[0].x, p[0].y), (80, 80), "direction keys push the stick");
    let old_pad = [
        ("South", buttons::A),
        ("West", buttons::B),
        ("North", buttons::C_LEFT),
        ("East", buttons::C_DOWN),
        ("LeftTrigger2", buttons::Z),
        ("RightTrigger2", buttons::Z),
        ("LeftTrigger", buttons::L),
        ("RightTrigger", buttons::R),
        ("Start", buttons::START),
        ("DPadUp", buttons::D_UP),
        ("DPadDown", buttons::D_DOWN),
        ("DPadLeft", buttons::D_LEFT),
        ("DPadRight", buttons::D_RIGHT),
    ];
    for (b, bit) in old_pad {
        let (p, _) = pads(&c, &KeySet::default(), &[(0, held(&[b]))]);
        assert_eq!(p[0].buttons, bit, "pad 1 button {b}");
        let (p, present) = pads(&c, &KeySet::default(), &[(0, held(&[])), (1, held(&[b]))]);
        assert_eq!(p[1].buttons, bit, "pad 2 button {b}");
        assert_eq!(present, [true, true, false, false]);
    }
    // The right stick is the C buttons, the left stick the analog stick.
    let g = GamepadState { right: (1.0, 0.0), left: (-1.0, 1.0), ..Default::default() };
    let (p, _) = pads(&c, &KeySet::default(), &[(0, g)]);
    assert_eq!(p[0].buttons, buttons::C_RIGHT);
    assert_eq!((p[0].x, p[0].y), (-80, 80));
}

#[test]
fn keyboard_and_first_pad_share_player_1() {
    let c = Controls::default();
    let mut g = held(&["East"]);
    g.left = (-0.5, 0.0);
    let (p, _) = pads(&c, &keys(&["KeyJ"]), &[(0, g)]);
    assert_eq!(p[0].buttons, buttons::B | buttons::C_DOWN);
    assert!(p[0].x < 0);
}

#[test]
fn releasing_a_key_releases_the_button() {
    let c = Controls::default();
    let mut k = keys(&["Enter"]);
    k.release("Enter");
    assert_eq!(pads(&c, &k, &[]).0[0].buttons, 0);
    let mut k = keys(&["Enter", "KeyK"]);
    k.clear();
    assert_eq!(pads(&c, &k, &[]).0[0].buttons, 0);
}

#[test]
fn binding_replaces_and_says_so() {
    let mut c = Controls::default();
    // K is player 1's A; binding it to player 2's B moves it there.
    c.players[1].keyboard = true;
    let notice = c.bind(1, Control::B, key("KeyK")).expect("a notice");
    assert!(notice.contains("K was player 1 A"), "{notice}");
    let (p, _) = pads(&c, &keys(&["KeyK"]), &[]);
    assert_eq!(p[0].buttons, 0, "no longer player 1's A");
    assert_eq!(p[1].buttons, buttons::B);
    // J was player 2's B through nothing; player 2's old B key (none) is fine.
    // Rebinding a control replaces that control's key, keeping its pad button.
    assert_eq!(c.bind(0, Control::A, key("KeyM")), None);
    assert_eq!(pads(&c, &keys(&["KeyM"]), &[]).0[0].buttons, buttons::A);
    assert_eq!(pads(&c, &KeySet::default(), &[(0, held(&["South"]))]).0[0].buttons, buttons::A);
}

/// Each player's gamepad is their own: the same button name on two
/// gamepads is two buttons, so binding one leaves the other player alone.
#[test]
fn a_pad_button_conflicts_only_on_the_same_gamepad() {
    let mut c = Controls::default();
    let notice = c.bind(1, Control::Z, pad("South")).expect("a notice");
    assert_eq!(notice, "Pad South was player 2 A; now player 2 Z");
    let two = [(0, held(&["South"])), (1, held(&["South"]))];
    let (p, _) = pads(&c, &KeySet::default(), &two);
    assert_eq!(p[0].buttons, buttons::A, "player 1 keeps South");
    assert_eq!(p[1].buttons, buttons::Z);
}

#[test]
fn escape_cannot_be_bound() {
    let mut c = Controls::default();
    let before = c.clone();
    let notice = c.bind(0, Control::Start, key("Escape"));
    assert_eq!(notice.as_deref(), Some("Esc always opens the menu"));
    assert_eq!(c, before);
}

#[test]
fn two_players_from_two_pads() {
    let c = Controls::default();
    let (p, present) = pads(&c, &KeySet::default(), &[(0, held(&["South"])), (1, held(&["Start"]))]);
    assert_eq!(p[0].buttons, buttons::A);
    assert_eq!(p[1].buttons, buttons::START);
    assert_eq!(present, [true, true, false, false]);
}

#[test]
fn deadzone_zeroes_small_stick() {
    let c = Controls::default();
    assert_eq!(c.deadzone, 20);
    let stick = |x: f32| pads(&c, &KeySet::default(), &[(0, GamepadState { left: (x, 0.0), ..Default::default() })]).0[0].x;
    assert_eq!(stick(0.15), 0);
    assert_eq!(stick(-0.15), 0);
    assert_eq!(stick(0.5), 30, "(50 - 20) / 80 of full");
    assert_eq!(stick(-1.0), -80);
    assert_eq!(stick(1.0), 80);
}

#[test]
fn unplug_mid_fight_goes_neutral_then_resumes() {
    let c = Controls::default();
    let p1 = (0, held(&[]));
    let (p, present) = pads(&c, &KeySet::default(), &[p1.clone(), (1, held(&["South"]))]);
    assert_eq!(p[1].buttons, buttons::A);
    assert!(present[1]);
    let (p, present) = pads(&c, &KeySet::default(), &[p1.clone()]);
    assert_eq!(p[1], Default::default(), "neutral");
    assert!(!present[1], "port 2 unplugged");
    assert!(present[0]);
    let (p, present) = pads(&c, &KeySet::default(), &[p1, (1, held(&["South"]))]);
    assert_eq!(p[1].buttons, buttons::A, "back in port 2");
    assert!(present[1]);
}

#[test]
fn a_pad_in_another_slot_does_not_take_over_player_2() {
    // Only gamepad id 3 is connected: it belongs to nobody by default.
    let c = Controls::default();
    let (p, present) = pads(&c, &KeySet::default(), &[(3, held(&["South"]))]);
    assert_eq!(p[0].buttons, 0);
    assert_eq!(present, [true, false, false, false]);
}

#[test]
fn player_2_on_the_keyboard_is_plugged_in() {
    let mut c = Controls::default();
    c.players[1].keyboard = true;
    c.bind(1, Control::A, key("Numpad1"));
    let (p, present) = pads(&c, &keys(&["Numpad1"]), &[]);
    assert_eq!(p[1].buttons, buttons::A);
    assert_eq!(present, [true, true, false, false]);
}

#[test]
fn player_1_keyboard_off_ignores_keys() {
    let mut c = Controls::default();
    c.players[0].keyboard = false;
    assert_eq!(pads(&c, &keys(&["KeyK"]), &[]).0[0].buttons, 0);
}

/// A pad that comes back under a new id (another USB port, Bluetooth) is
/// taken by the player whose pad is missing, when no one else has it.
#[test]
fn a_returning_pad_with_a_new_id_is_adopted() {
    let mut c = Controls::default();
    // Only one gamepad, id 0: player 1 has it, player 2 waits; nothing to adopt.
    assert_eq!(c.adopt(&[0]), None);
    // Player 2's pad (id 1) comes back as id 5.
    let notice = c.adopt(&[0, 5]).expect("a notice");
    assert_eq!(c.players[1].pad, Some(5));
    assert!(notice.contains("player 2"), "{notice}");
    assert_eq!(c.adopt(&[0, 5]), None, "settled");
    // Two unclaimed pads at once: which is whose is not guessed.
    let mut c = Controls::default();
    assert_eq!(c.adopt(&[7, 8]), None);
    assert_eq!((c.players[0].pad, c.players[1].pad), (Some(0), Some(1)));
    // A player set to no gamepad never adopts one.
    let mut c = Controls::default();
    c.players[1].pad = None;
    assert_eq!(c.adopt(&[0, 5]), None);
}

/// The controls page shows what each player's controller sends the game
/// and where it came from, so input nobody is pressing can be traced to
/// its source (a key held, a stick off centre, a gamepad button).
#[test]
fn the_live_readout_names_what_the_game_receives_and_its_source() {
    let c = Controls::default();
    let mut g = held(&["South"]);
    g.left = (0.0, -0.6);
    let text = live_input(&c, &keys(&["KeyD"]), &[(0, g)], 0);
    assert!(text.contains("A"), "the A button from the gamepad: {text}");
    assert!(text.contains("KeyD"), "the key held: {text}");
    assert!(text.contains("South"), "the gamepad button held: {text}");
    assert!(text.contains("-0.60"), "the gamepad stick: {text}");
    let idle = live_input(&c, &KeySet::default(), &[(0, GamepadState::default())], 0);
    assert!(idle.contains("stick 0, 0") && idle.contains("nothing held"), "{idle}");
}

/// A device can report a stick pinned at full deflection with nobody
/// touching it (a second, raw view of a controller): a stick counts only
/// once it has been seen at rest, inside the dead zone.
#[test]
fn a_stick_counts_only_after_it_has_been_seen_at_rest() {
    let mut rest = StickRest::default();
    let pinned = || GamepadState { left: (1.0, 1.0), right: (1.0, 1.0), ..Default::default() };
    for _ in 0..3 {
        let mut g = pinned();
        rest.filter(0, &mut g, 20);
        assert_eq!((g.left, g.right), ((0.0, 0.0), (0.0, 0.0)), "pinned from the start: ignored");
    }
    let mut g = GamepadState { left: (0.05, -0.1), right: (0.0, 0.0), ..Default::default() };
    rest.filter(0, &mut g, 20);
    let mut g = GamepadState { left: (0.0, 0.7), right: (1.0, 1.0), ..Default::default() };
    rest.filter(0, &mut g, 20);
    assert_eq!(g.left, (0.0, 0.7), "after resting, the stick moves");
    assert_eq!(g.right, (1.0, 1.0), "the right stick rested too");
    let mut other = pinned();
    rest.filter(1, &mut other, 20);
    assert_eq!(other.left, (0.0, 0.0), "each gamepad rests on its own");
    rest.forget_missing(&[1]);
    let mut g = pinned();
    rest.filter(0, &mut g, 20);
    assert_eq!(g.left, (0.0, 0.0), "unplugged and back: rests again");
}

/// With one gamepad plugged in, player 1 plays with it, even when an
/// earlier run handed it to player 2 (ids change from run to run).
#[test]
fn the_only_gamepad_goes_to_player_1() {
    let mut c = Controls::default();
    c.players[1].pad = Some(3);
    let notice = c.adopt(&[3]).expect("a notice");
    assert_eq!((c.players[0].pad, c.players[1].pad), (Some(3), Some(0)));
    assert!(notice.contains("player 1"), "{notice}");
    assert_eq!(c.adopt(&[3]), None, "settled");
    // Both connected: each keeps their own.
    let mut c = Controls::default();
    c.players[1].pad = Some(3);
    assert_eq!(c.adopt(&[0, 3]), None);
    // Player 1 set to no gamepad keeps none.
    let mut c = Controls::default();
    c.players[0].pad = None;
    c.players[1].pad = Some(3);
    assert_eq!(c.adopt(&[3]), None);
}

/// Every connected gamepad is used, layout known or not (an unknown one
/// plays by button number), except an unknown device that is a raw copy of
/// a known one with the same vendor and product (the GameSir's twin).
#[test]
fn gamepads_without_a_known_layout_are_used() {
    let pad = |id, vid, pid, mapped| PadInfo { id, vid, pid, mapped };
    // A lone generic pad: used.
    assert_eq!(usable_pads(&[pad(0, Some(0x0079), Some(0x0006), false)]), vec![0]);
    // A known pad and its unknown twin: only the known one.
    assert_eq!(usable_pads(&[pad(0, Some(0x3537), Some(0x1093), true), pad(1, Some(0x3537), Some(0x1093), false)]), vec![0]);
    // A known pad and an unrelated unknown one: both.
    assert_eq!(usable_pads(&[pad(0, Some(0x045e), Some(0x028e), true), pad(3, Some(0x0810), Some(0x0001), false)]), vec![0, 3]);
    // Unknown ids: no twin judged, used.
    assert_eq!(usable_pads(&[pad(0, None, None, true), pad(1, None, None, false)]), vec![0, 1]);
}

/// A button gilrs cannot name is bound and shown by its number.
#[test]
fn raw_buttons_are_named_by_number() {
    assert_eq!(Input::Pad("Raw7".into()).label(), "Pad button 7");
    let mut g = held(&["Raw7"]);
    g.left = (0.0, 0.0);
    let mut c = Controls::default();
    c.bind(0, Control::A, Input::Pad("Raw7".into()));
    assert_eq!(pads(&c, &KeySet::default(), &[(0, g)]).0[0].buttons & buttons::A, buttons::A);
}

/// The menu answers a controller: Back (View / Select) or the guide button
/// opens and closes it, the d-pad moves, A chooses, B goes back.
#[test]
fn a_controller_drives_the_menu() {
    use MenuKey::*;
    let keys = |names: &[&str]| menu_keys(&names.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(keys(&["Select"]), vec![Toggle]);
    assert_eq!(keys(&["Mode"]), vec![Toggle]);
    assert_eq!(keys(&["DPadDown", "DPadUp", "DPadLeft", "DPadRight"]), vec![Down, Up, Left, Right]);
    assert_eq!(keys(&["South", "East"]), vec![Choose, Back]);
    assert_eq!(keys(&["West", "Raw3"]), Vec::<MenuKey>::new());
}
