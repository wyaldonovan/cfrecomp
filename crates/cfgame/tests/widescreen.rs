//! The 16:9 picture changes nothing but the picture. Needs CF_ROM:
//! `CF_ROM=<path> cargo test --release -p cfgame --test widescreen -- --ignored`.

use cfgame::online::{checksum, step, NetPad};
use cfgame::script::Script;
use n64rt::Machine;

fn rom() -> n64rom::Rom {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    n64rom::Rom::open(path.as_ref()).unwrap()
}

fn vs_match() -> Script {
    Script::parse(include_str!("scripts/vs_match.txt")).unwrap()
}

fn boot() -> (Machine, cfjit::Jit) {
    let mut m = Machine::boot(rom()).unwrap();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut m.bus, m.entry);
    (m, jit)
}

/// FNV-1a over the pixels.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// The 4:3 picture at the vs_match checkpoints (scale 2, the game's own
/// letters), as the renderer drew it before 16:9 existed: hashes of the
/// pixels, taken from that build's screenshots. Pixel-exact output belongs
/// to one GPU and driver, so the file names the GPU it was taken on and the
/// test only compares there (`CF_GOLDEN_WRITE=1` takes new hashes on this
/// GPU, from a renderer known to be right).
#[test]
#[ignore]
fn the_4_3_picture_is_unchanged() {
    let path = format!("{}/tests/golden/vs_match_4x3.txt", env!("CARGO_MANIFEST_DIR"));
    let golden = std::fs::read_to_string(&path).unwrap();
    let mut lines = golden.lines().filter(|l| !l.starts_with('#'));
    let adapter = lines.next().and_then(|l| l.strip_prefix("adapter ")).unwrap().to_string();
    let want: Vec<(String, String)> =
        lines.filter_map(|l| l.split_once(' ')).map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let s = vs_match();
    let (mut m, mut jit) = boot();
    m.bus.pif.present = s.ports();
    let mut g = render::Headless::with_aspect(2, render::Aspect::Native).expect("a GPU");
    let write = std::env::var("CF_GOLDEN_WRITE").is_ok();
    if g.adapter != adapter && !write {
        eprintln!("golden hashes are for {adapter:?}, this GPU is {:?}: not compared", g.adapter);
        return;
    }
    let mut got = Vec::new();
    for f in 0..s.length() {
        let out = m.run_frame_with(s.pads(f), &mut jit);
        g.frame(&out.draws, &out.vi, &out.fb);
        for (_, name) in s.checkpoints().iter().filter(|c| c.0 == f + 1) {
            let (w, h, rgba) = g.capture();
            assert_eq!((w, h), (640, 480));
            got.push((name.clone(), format!("{:016x}", fnv(&rgba))));
        }
    }
    if write {
        let mut text = String::from("# vs_match checkpoints, 4:3 at scale 2: FNV-1a of the RGBA pixels\n");
        text.push_str(&format!("adapter {}\n", g.adapter));
        for (n, h) in &got {
            text.push_str(&format!("{n} {h}\n"));
        }
        std::fs::write(&path, text).unwrap();
        return;
    }
    assert_eq!(got, want, "the 4:3 picture changed");
}

/// Online, one player 16:9 (HUD at the edges) and the other 4:3: both
/// machines stay identical. The renderer only reads what a frame drew
/// (`draw_frame` takes the draw lists and VI by shared reference) and
/// `online::step` never sees it, so it cannot feed back; this plays a whole
/// VS match through `step` on two machines, each drawn its own way, and
/// compares their checksums every frame.
#[test]
#[ignore]
fn a_16_9_player_and_a_4_3_player_stay_in_sync() {
    let s = vs_match();
    let (mut a, mut ja) = boot();
    let (mut b, mut jb) = boot();
    let mut ga = render::Headless::with_aspect(1, render::Aspect::Native).expect("a GPU");
    let mut gb = render::Headless::with_aspect(1, render::Aspect::Wide).expect("a GPU");
    gb.renderer.set_hud(render::Hud::Edges);
    gb.renderer.set_text_replacement(true);
    let mut pictures_differ = false;
    for f in 0..s.length() {
        let p = s.pads(f);
        let pads: [NetPad; 2] = [p[0].into(), p[1].into()];
        let oa = step(&mut a, &mut ja, pads);
        let ob = step(&mut b, &mut jb, pads);
        ga.frame(&oa.draws, &oa.vi, &oa.fb);
        gb.frame(&ob.draws, &ob.vi, &ob.fb);
        assert_eq!(checksum(&a), checksum(&b), "the machines differ at frame {}", f + 1);
        if (f + 1) % 600 == 0 {
            let (wa, _, _) = ga.capture();
            let (wb, _, _) = gb.capture();
            pictures_differ |= wa != wb;
        }
    }
    assert!(pictures_differ, "the two players saw different pictures (4:3 and 16:9)");
}
