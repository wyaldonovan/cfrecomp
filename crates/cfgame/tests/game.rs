//! Changes to the game itself, made through its own memory.

use cfgame::game::{apply, UNLOCK_ALL};
use cfgame::settings::Settings;

#[test]
fn unlocking_writes_the_four_have_flags() {
    let mut rdram = vec![0u8; 0x80_0000];
    apply(&mut rdram, &UNLOCK_ALL);
    for a in [0x0AA0BEusize, 0x0AA0E2, 0x0AA106, 0x0AA12A] {
        assert_eq!(&rdram[a..a + 2], &[0, 1], "flag at {a:06X}");
    }
    assert_eq!(rdram.iter().map(|&b| b as u32).sum::<u32>(), 4, "nothing else written");
}

#[test]
fn all_characters_is_on_by_default_and_saved() {
    assert!(Settings::default().game.unlock_all);
    let dir = std::env::temp_dir().join(format!("cfgame-game-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("cfgame.toml");
    let mut s = Settings::default();
    s.game.unlock_all = false;
    s.save(&p).unwrap();
    let (back, notices) = Settings::load(&p);
    assert!(notices.is_empty(), "{notices:?}");
    assert!(!back.game.unlock_all);
}

#[test]
fn move_lists_are_on_by_default_and_saved() {
    assert!(Settings::default().game.move_lists);
    let dir = std::env::temp_dir().join(format!("cfgame-moves-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("cfgame.toml");
    let mut s = Settings::default();
    s.game.move_lists = false;
    s.save(&p).unwrap();
    let (back, notices) = Settings::load(&p);
    assert!(notices.is_empty(), "{notices:?}");
    assert!(!back.game.move_lists);
}

/// With every character unlocked, R on a "?" box at character select picks
/// a secret fighter, which it does not do locked.
#[test]
#[ignore]
fn r_on_a_question_box_picks_a_secret_fighter_when_unlocked() {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    let run = |unlock: bool, press_r: bool| {
        let mut m = n64rt::Machine::boot(n64rom::Rom::open(path.as_ref()).unwrap()).unwrap();
        let mut jit = cfjit::Jit::chained();
        jit.precompile(&mut m.bus, m.entry);
        let mut pads = |f: u64| {
            let mut p = [n64rt::PadState::default(); 4];
            let hold = |b: u16, at: u64| if (at..at + 4).contains(&f) { b } else { 0 };
            p[0].buttons = hold(0x1000, 1000) | hold(0x1000, 1200) | hold(0x0400, 1400) | hold(0x0400, 1460) | if press_r { hold(0x0010, 1520) } else { 0 };
            p
        };
        for f in 0..1650 {
            if unlock {
                apply(&mut m.bus.rdram, &UNLOCK_ALL);
            }
            m.run_frame_with(pads(f), &mut jit);
        }
        m.state_hash()
    };
    assert_ne!(run(true, true), run(true, false), "unlocked: R picks a secret fighter");
    assert_ne!(run(true, true), run(false, true), "R picks differently unlocked than locked");
}

/// The side bars learn the fighters from the game's RAM: nothing before a
/// fight; in one, the fighters picked (Frosty against the CPU's Dr. Kiln;
/// Boogerman, picked with R on a "?" box).
#[test]
#[ignore]
fn the_fighters_in_a_fight_are_read_from_ram() {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    let run = |presses: &[(u64, u16)]| {
        let mut m = n64rt::Machine::boot(n64rom::Rom::open(path.as_ref()).unwrap()).unwrap();
        let mut jit = cfjit::Jit::chained();
        jit.precompile(&mut m.bus, m.entry);
        let mut before = None;
        for f in 0..2600u64 {
            apply(&mut m.bus.rdram, &UNLOCK_ALL);
            let mut p = [n64rt::PadState::default(); 4];
            p[0].buttons = presses.iter().filter(|(at, _)| (*at..at + 4).contains(&f)).map(|(_, b)| b).fold(0, |a, b| a | b);
            m.run_frame_with(p, &mut jit);
            if f == 1300 {
                before = Some(cfgame::moves::fighters_now(&m.bus.rdram));
            }
        }
        (before.unwrap(), cfgame::moves::fighters_now(&m.bus.rdram))
    };
    let start = 0x1000;
    let (before, frosty) = run(&[(1000, start), (1200, start), (1400, start)]);
    assert_eq!(before, [None, None], "no fighters at the menus");
    assert_eq!(frosty, [Some(0), Some(4)], "Frosty against Dr. Kiln");
    let (dd, r) = (0x0400, 0x0010);
    let (_, boogerman) = run(&[(1000, start), (1200, start), (1400, dd), (1440, dd), (1480, r), (1520, start)]);
    assert_eq!(boogerman[0], Some(3), "Boogerman");
    assert!(cfgame::moves::fighter(3).is_some_and(|f| f.name == "Boogerman"));
}

/// In VS mode (the mode online play uses) the side bars name the fighters
/// picked: Bonker (2) for player 1, T-Hoppy (15) for player 2; nothing
/// while the stage is still loading them.
#[test]
#[ignore]
fn vs_mode_fighters_are_read_from_ram() {
    use cfgame::online::{step, NetPad};
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    let mut m = n64rt::Machine::boot(n64rom::Rom::open(path.as_ref()).unwrap()).unwrap();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut m.bus, m.entry);
    let presses: &[(u64, usize, u16)] =
        &[(1000, 0, 0x1000), (1150, 0, 0x0400), (1200, 0, 0x1000), (1400, 0, 0x0100), (1440, 0, 0x0100), (1480, 0, 0x1000), (1520, 1, 0x0400), (1560, 1, 0x1000)];
    let mut seen_loading = false;
    for f in 0..2600u64 {
        let mut p = [NetPad::default(); 2];
        for &(at, who, b) in presses {
            if (at..at + 4).contains(&f) {
                p[who].buttons |= b;
            }
        }
        step(&mut m, &mut jit, p);
        let now = cfgame::moves::fighters_now(&m.bus.rdram);
        if cfgame::moves::in_combat(&m.bus.rdram) && f < 1950 {
            assert!(now == [None, None] || now == [Some(2), Some(15)], "frame {f}: {now:?} while loading");
            seen_loading |= now == [None, None];
        }
    }
    assert!(seen_loading, "the load was seen with no fighters shown");
    assert_eq!(cfgame::moves::fighters_now(&m.bus.rdram), [Some(2), Some(15)]);
}
