//! The move lists shown in the side bars during a fight.

use cfgame::controls::{Control, Controls, Input};
use cfgame::moves::*;

/// Every fighter number the game uses has a list, and only those.
#[test]
fn every_fighter_has_a_list() {
    for id in (0..=16u8).filter(|i| *i != 7) {
        let f = fighter(id).unwrap_or_else(|| panic!("fighter {id} has no list"));
        assert!(!f.special.is_empty(), "{} has no special moves", f.name);
    }
    for id in [7u8, 17, 255] {
        assert!(fighter(id).is_none(), "fighter {id} should have no list");
    }
    assert_eq!(fighter(0).unwrap().name, "Bad Mr. Frosty");
    assert_eq!(fighter(13).unwrap().name, "Sumo Santa");
    assert_eq!(fighter(16).unwrap().name, "Zappa Yow Yow Boyz");
}

/// Every input in the data is in the notation the bars can draw.
#[test]
fn every_input_in_the_data_reads() {
    let b = Buttons::n64();
    for id in 0..=16u8 {
        let Some(f) = fighter(id) else { continue };
        for (_, moves) in f.sections() {
            for m in moves {
                render(&m.input, &b).unwrap_or_else(|e| panic!("{}: {} '{}': {e}", f.name, m.name, m.input));
            }
        }
    }
}

#[test]
fn inputs_read_as_arrows_and_buttons() {
    let b = Buttons::n64();
    assert_eq!(render("D DF F P", &b).unwrap(), "↓↘→ P");
    assert_eq!(render("hold-B, F+P", &b).unwrap(), "hold ←, →+P");
    assert_eq!(render("D DF F, D DF F K", &b).unwrap(), "↓↘→, ↓↘→ K");
    assert_eq!(render("B/F+FP/BP", &b).unwrap(), "←/→+C◀/C▲");
    assert_eq!(render("D D D WP, WK", &b).unwrap(), "↓↓↓ B, A");
    assert_eq!(render("Z", &b).unwrap(), "Z");
    assert!(render("D Q P", &b).is_err(), "an unknown step is refused");
}

/// The specific buttons show what this player presses: their gamepad's
/// buttons when one is connected, else their keys. The right stick plays
/// the C buttons when no gamepad button is bound to them.
#[test]
fn buttons_are_the_players_own() {
    let c = Controls::default();
    let pad = Buttons::for_player(&c, 0, true);
    assert_eq!(render("B D B WP", &pad).unwrap(), "←↓← X");
    assert_eq!(render("F+BP", &pad).unwrap(), "→+RS↑");
    assert_eq!(render("D+FK", &pad).unwrap(), "↓+B");
    assert_eq!(pad.key_line(), "Punch X Y RS↑   Kick A B RS→");
    let keys = Buttons::for_player(&c, 0, false);
    assert_eq!(render("B D B WP", &keys).unwrap(), "←↓← J");
    assert_eq!(keys.key_line(), "Punch J U I   Kick K L O");
    let mut c = Controls::default();
    c.bind(0, Control::CUp, Input::Pad("RightTrigger".into()));
    assert_eq!(render("BP", &Buttons::for_player(&c, 0, true)).unwrap(), "RB");
}

fn measure(s: &str, size: f32) -> f32 {
    s.chars().count() as f32 * size * 0.55
}

fn check_inside(lines: &[Line], size: f32, w: f32, h: f32) {
    let tall: f32 = lines.iter().map(|l| l.height(size)).sum();
    assert!(tall <= h, "{tall} tall in a {h} bar");
    for l in lines {
        assert!(measure(&l.text, l.size(size)) <= w, "'{}' is wider than {w}", l.text);
    }
}

/// A tall bar shows every section at a readable size.
#[test]
fn a_tall_bar_shows_everything() {
    let b = Buttons::n64();
    let f = fighter(0).unwrap();
    let (size, lines) = fit(f, &b, 300.0, 1080.0, measure).expect("fits");
    assert!(size >= 12.0, "size {size}");
    for name in ["Snowball", "Frozen Frenzy", "Top Hat Smash", "Foot Stomp"] {
        assert!(lines.iter().any(|l| l.text == name), "{name} missing");
    }
    check_inside(&lines, size, 300.0, 1080.0);
}

/// A short bar leaves out whole sections from the end, never a cut line,
/// and never spills past the bar.
#[test]
fn a_short_bar_drops_whole_sections_from_the_end() {
    let b = Buttons::n64();
    let f = fighter(0).unwrap();
    let (size, lines) = fit(f, &b, 240.0, 330.0, measure).expect("fits");
    check_inside(&lines, size, 240.0, 330.0);
    assert!(lines.iter().any(|l| l.text == "Snowball"), "specials come first");
    assert!(!lines.iter().any(|l| l.text == "Foot Stomp"), "the last section goes first");
    let headings: Vec<&str> = lines.iter().filter(|l| l.kind == LineKind::Heading).map(|l| l.text.as_str()).collect();
    let all = fit(f, &b, 240.0, 1080.0, measure).unwrap().1;
    let moves_under = |ls: &[Line], h: &str| {
        ls.iter().skip_while(|l| l.text != h).skip(1).take_while(|l| l.kind != LineKind::Heading).filter(|l| l.kind == LineKind::Name).count()
    };
    assert!(!headings.is_empty());
    for h in &headings {
        assert_eq!(moves_under(&lines, h), moves_under(&all, h), "section {h} is whole");
    }
}

/// A long input wraps at its commas to fit a narrow bar.
#[test]
fn a_long_input_wraps_at_its_commas() {
    let b = Buttons::n64();
    let f = fighter(15).unwrap(); // T-Hoppy's Carrot: three half circles
    let (size, lines) = fit(f, &b, 160.0, 4000.0, measure).expect("fits");
    check_inside(&lines, size, 160.0, 4000.0);
    let at = lines.iter().position(|l| l.text == "Carrot").expect("Carrot shown");
    assert!(lines[at + 1].text.ends_with(','), "the input continues on the next line: {:?}", &lines[at + 1..at + 4]);
}

/// No room even for the name and button key: nothing is drawn.
#[test]
fn a_sliver_shows_nothing() {
    assert!(fit(fighter(0).unwrap(), &Buttons::n64(), 20.0, 40.0, measure).is_none());
}

/// The bars' font has every arrow the inputs use.
#[test]
fn the_font_has_the_arrows() {
    let ctx = egui::Context::default();
    install_fonts(&ctx);
    // New fonts take effect at the start of the next frame.
    let _ = ctx.run(egui::RawInput::default(), |_| {});
    let _ = ctx.run(egui::RawInput::default(), |_| {});
    let arrows = "A↑↗→↘↓↙←↖◀▲▼▶";
    ctx.fonts(|f| {
        for c in arrows.chars() {
            assert!(f.has_glyph(&egui::FontId::proportional(14.0), c), "no glyph for {c}");
        }
    });
}

/// The bars are what the 4:3 picture leaves free left and right; none in
/// a 4:3 or narrower window, a sliver of a bar, or the Stretch aspect.
#[test]
fn the_bars_are_beside_the_picture() {
    assert_eq!(bars((1920, 1080), false), Some([(0, 0, 240, 1080), (1680, 0, 240, 1080)]));
    assert_eq!(bars((2560, 1080), false), Some([(0, 0, 560, 1080), (2000, 0, 560, 1080)]));
    assert_eq!(bars((1440, 1080), false), None, "4:3: no bars");
    assert_eq!(bars((1024, 1080), false), None, "taller than 4:3: bars above and below, not beside");
    assert_eq!(bars((1500, 1080), false), None, "30 pixel slivers");
    assert_eq!(bars((1920, 1080), true), None, "stretched: no bars");
    // 16:9: panels over the picture's extra sides, as wide as the 4:3 bars.
    assert_eq!(wide_panels((1920, 1080)), Some([(0, 0, 240, 1080), (1680, 0, 240, 1080)]));
    assert_eq!(wide_panels((2560, 1080)), Some([(0, 0, 560, 1080), (2000, 0, 560, 1080)]), "ultrawide: the bars too");
    assert_eq!(wide_panels((960, 540)), Some([(0, 0, 120, 540), (840, 0, 120, 540)]));
    assert_eq!(wide_panels((480, 270)), None, "60 pixel slivers");
}

/// Who plays a side heads its list, above the fighter's name.
#[test]
fn who_heads_the_list() {
    let b = Buttons::n64();
    let (_, lines) = fit_who(fighter(0).unwrap(), &b, "P1 Alice (you)", 300.0, 1080.0, measure).expect("fits");
    assert_eq!(lines[0].kind, LineKind::Who);
    assert_eq!(lines[0].text, "P1 Alice (you)");
    assert_eq!(lines[1].kind, LineKind::Title);
}
