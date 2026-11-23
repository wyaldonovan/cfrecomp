//! Display lists built from anything the game's RAM can hold, in RDRAM
//! sized as the runtime sizes it (8 MB): random task structures, random
//! and structured lists, and the worst lists one task can name. Nothing
//! may panic (run in debug, so arithmetic overflow panics too), and every
//! task must finish in bounded time with a bounded draw list.

use n64types::{OsTask, Ucode};
use rsp_gfx::{run_task, DrawCmd, DrawList, GfxState};
use std::time::{Duration, Instant};

const RDRAM: usize = 8 * 1024 * 1024;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn u32(&mut self) -> u32 {
        self.next() as u32
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn put(ram: &mut [u8], at: u32, w: &[(u32, u32)]) {
    for (i, (a, b)) in w.iter().enumerate() {
        let p = (at as usize + i * 8) & (RDRAM - 8);
        ram[p..p + 4].copy_from_slice(&a.to_be_bytes());
        ram[p + 4..p + 8].copy_from_slice(&b.to_be_bytes());
    }
}

fn run(ram: &mut [u8], at: u32, st: &mut GfxState) -> (DrawList, Duration) {
    let task = OsTask { kind: 1, data_ptr: at, data_size: 0x800, ..Default::default() };
    let start = Instant::now();
    let list = run_task(ram, &task, Ucode::F3dex121, st);
    (list, start.elapsed())
}

fn vertex_count(l: &DrawList) -> usize {
    l.cmds.iter().map(|c| if let DrawCmd::Tris { verts, .. } = c { verts.len() } else { 0 }).sum()
}

/// Three vertices in front of the eye at 0x2000 (identity matrices: w = 1).
fn three_vertices(ram: &mut [u8]) {
    for (i, (x, y)) in [(0i16, 0i16), (1, 0), (0, 1)].iter().enumerate() {
        let p = 0x2000 + i * 16;
        ram[p..p + 2].copy_from_slice(&x.to_be_bytes());
        ram[p + 2..p + 4].copy_from_slice(&y.to_be_bytes());
        ram[p + 12..p + 16].copy_from_slice(&[255; 4]);
    }
}

/// G_DL without push: jump to `at` for ever (until the command budget).
const fn branch(at: u32) -> (u32, u32) {
    (0x0601_0000, at)
}
const VTX3: (u32, u32) = (0x0400_0000 | (3 << 10) | 47, 0x2000);
const TRI2: (u32, u32) = (0xB100_0204, 0x0000_0204);
const TRI1: (u32, u32) = (0xBF00_0000, 0x0000_0204);

/// A list that draws two triangles, then jumps back, for ever: each pass
/// added six vertices, two million passes' worth (hundreds of MB).
#[test]
fn endless_triangles_are_bounded() {
    let mut ram = vec![0u8; RDRAM];
    three_vertices(&mut ram);
    put(&mut ram, 0x1000, &[VTX3, TRI2, branch(0x1008)]);
    let (list, t) = run(&mut ram, 0x1000, &mut GfxState::default());
    let n = vertex_count(&list);
    println!("{n} vertices, {} commands, {:.2} s", list.cmds.len(), t.as_secs_f32());
    assert!(n > 100_000, "it does draw: {n}");
    assert!(n <= 1 << 20, "{n} vertices from one task");
}

/// A fill rectangle, for ever: each pass added a draw command.
#[test]
fn endless_rectangles_are_bounded() {
    let mut ram = vec![0u8; RDRAM];
    put(&mut ram, 0x1000, &[(0xF600_0000 | (8 << 14) | 8, 0), branch(0x1000)]);
    let (list, t) = run(&mut ram, 0x1000, &mut GfxState::default());
    println!("{} commands, {:.2} s", list.cmds.len(), t.as_secs_f32());
    assert!(list.cmds.len() > 10_000);
    assert!(list.cmds.len() <= 1 << 17, "{} commands from one task", list.cmds.len());
}

/// Seventeen 1024x1024 tiles in turn (one more than the texture cache
/// keeps), a triangle with each, for ever: every triangle decoded a
/// million texels (hours of work for one task).
#[test]
fn endless_texture_decodes_finish() {
    let mut ram = vec![0u8; RDRAM];
    three_vertices(&mut ram);
    let mut l = vec![VTX3, (0xBB00_0001, 0x8000_8000), (0xF510_0000, 0)];
    for i in 0..17u32 {
        l.push((0xF200_0000 | (i << 12), 0x00FF_FFFF)); // SETTILESIZE uls = i, lrs = lrt = 1023.75
        l.push(TRI1);
    }
    l.push(branch(0x1018));
    put(&mut ram, 0x1000, &l);
    let (list, t) = run(&mut ram, 0x1000, &mut GfxState::default());
    println!("{} vertices, {:.2} s", vertex_count(&list), t.as_secs_f32());
    assert!(t < Duration::from_secs(20), "{t:?}");
}

/// A 1024x1024 32-bit LOAD_TILE (four million texel writes into 4 KB of
/// TMEM), for ever.
#[test]
fn endless_texture_loads_finish() {
    let mut ram = vec![0u8; RDRAM];
    let l = [
        (0xFD18_03FF, 0x0010_0000), // SETTIMG RGBA32, width 1024
        (0xF518_0000, 0x0700_0000), // SETTILE 7, 32-bit
        (0xF400_0000, 0x07FF_FFFF), // LOADTILE 7, 0..1023.75 both ways
        branch(0x1010),
    ];
    put(&mut ram, 0x1000, &l);
    let (_, t) = run(&mut ram, 0x1000, &mut GfxState::default());
    println!("{:.2} s", t.as_secs_f32());
    assert!(t < Duration::from_secs(20), "{t:?}");
}

/// LOAD_BLOCK and LOAD_TLUT of the largest sizes, for ever.
#[test]
fn endless_block_and_tlut_loads_finish() {
    let mut ram = vec![0u8; RDRAM];
    let l = [
        (0xFD18_03FF, 0x0010_0000),
        (0xF518_0000, 0x0700_0000),
        (0xF300_0000, 0x07FF_F000), // LOADBLOCK 7, 4096 texels
        (0xF000_0000, 0x07FF_C000), // LOADTLUT 7, 1024 entries
        branch(0x1010),
    ];
    put(&mut ram, 0x1000, &l);
    let (_, t) = run(&mut ram, 0x1000, &mut GfxState::default());
    println!("{:.2} s", t.as_secs_f32());
    assert!(t < Duration::from_secs(20), "{t:?}");
}

/// A command word pair, mostly ones the walker handles, with random
/// fields; addresses and counts sometimes kept small so later commands
/// use what earlier ones set up.
fn command(rng: &mut Rng, here: u32) -> (u32, u32) {
    const OPS: [u8; 36] = [
        0x00, 0x01, 0x03, 0x04, 0x06, 0xB0, 0xB1, 0xB2, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xBB, 0xBC, 0xBD,
        0xBF, 0xE4, 0xE5, 0xE9, 0xED, 0xEF, 0xF0, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xFA, 0xFC, 0xFD, 0xFE, 0xFF,
    ];
    let op = if rng.below(10) == 0 { rng.below(256) as u8 } else { OPS[rng.below(OPS.len() as u64) as usize] };
    let mut w0 = ((op as u32) << 24) | (rng.u32() & 0x00FF_FFFF);
    let mut w1 = rng.u32();
    if rng.below(2) == 0 {
        // An address near this list, in segment 0.
        w1 = (here & 0x00FF_0000) | (rng.u32() & 0xFFF8);
    }
    match op {
        0x06 if rng.below(3) != 0 => w0 &= 0xFF00_FFFF, // a call, not a branch
        0xBC if rng.below(2) == 0 => w0 = (w0 & 0xFF00_FF00) | 0x06, // set a segment
        0x04 if rng.below(2) == 0 => w0 = 0x0400_0000 | ((rng.u32() % 32) << 17) | ((1 + rng.u32() % 16) << 10),
        _ => {}
    }
    (w0, w1)
}

#[test]
fn random_display_lists_never_panic() {
    let mut rng = Rng(0x6F3D_E000_5EED_0003);
    let mut ram: Vec<u8> = (0..RDRAM).map(|_| rng.next() as u8).collect();
    let mut st = GfxState::default();
    let start = Instant::now();
    let (mut drew, mut slowest) = (0usize, Duration::ZERO);
    for round in 0..150 {
        let mut dmem = [0u8; 0x1000];
        for b in dmem.iter_mut() {
            *b = rng.next() as u8;
        }
        let mut task = OsTask::from_dmem(&dmem);
        task.kind = 1;
        let at = task.data_ptr & 0x7F_FFF8;
        if rng.below(4) != 0 {
            // A structured list here, ending its top level with ENDDL.
            let n = 1 + rng.below(120) as usize;
            let mut l: Vec<(u32, u32)> = (0..n).map(|_| command(&mut rng, at)).collect();
            l.push((0xB800_0000, 0));
            put(&mut ram, at, &l);
        }
        let ucode = [Ucode::F3dex121, Ucode::F3dlx121Non, Ucode::F3dlx121Rej, Ucode::F3dlp121Rej][rng.below(4) as usize];
        let t = Instant::now();
        let list = run_task(&mut ram, &task, ucode, &mut st);
        slowest = slowest.max(t.elapsed());
        drew += vertex_count(&list);
        assert!(vertex_count(&list) <= 1 << 20 && list.cmds.len() <= 1 << 17);
        if round % 50 == 49 {
            st = GfxState::default();
        }
    }
    println!(
        "150 lists, {drew} vertices drawn, slowest {:.3} s, all {:.2} s",
        slowest.as_secs_f32(),
        start.elapsed().as_secs_f32()
    );
}
