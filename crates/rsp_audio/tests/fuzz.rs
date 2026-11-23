//! Audio tasks built from anything the game's RAM can hold: random task
//! structures, random command lists, random state blocks, in RDRAM sized
//! as the runtime sizes it (8 MB). Nothing may panic (run in debug, so
//! arithmetic overflow panics too), and the worst list a task can name
//! must finish in bounded time.

use n64types::OsTask;
use rsp_audio::{run_task, AudioState};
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

fn put(ram: &mut [u8], at: usize, w0: u32, w1: u32) {
    let at = at & (RDRAM - 8);
    ram[at..at + 4].copy_from_slice(&w0.to_be_bytes());
    ram[at + 4..at + 8].copy_from_slice(&w1.to_be_bytes());
}

/// A command word pair: an opcode 0..=16 (or any byte) with random fields,
/// sometimes with small counts and addresses so later commands use them.
fn command(rng: &mut Rng) -> (u32, u32) {
    let op = if rng.below(8) == 0 { rng.below(256) } else { rng.below(17) } as u32;
    // Large counts and addresses one time in 32 (a large count makes each
    // later mixing command cost up to 64 KB of work); small ones
    // otherwise, so the fuzz runs many lists.
    let small = rng.below(32) != 0;
    let mut w0 = (op << 24) | (rng.u32() & 0x00FF_FFFF);
    let mut w1 = rng.u32();
    if small {
        w0 = (w0 & 0xFFFF_0000) | (rng.u32() & 0x0FFF);
        w1 = (w1 & 0xFF00_0000) | (rng.u32() & 0x0FFF_0FFF);
    }
    (w0, w1)
}

#[test]
fn random_tasks_never_panic() {
    let mut rng = Rng(0xA0D1_0000_5EED_0001);
    let mut ram: Vec<u8> = (0..RDRAM).map(|_| rng.next() as u8).collect();
    let mut st = AudioState::default();
    let start = Instant::now();
    let mut commands = 0u64;
    for round in 0..300 {
        let mut dmem = [0u8; 0x1000];
        for b in dmem.iter_mut() {
            *b = rng.next() as u8;
        }
        let mut task = OsTask::from_dmem(&dmem);
        task.kind = 2;
        // Mostly short lists (a real frame's are), sometimes longer, and
        // once one of whatever length the task structure says.
        let any = round == 150;
        if !any && rng.below(10) != 0 {
            task.data_size = rng.below(64 * 8) as u32;
        } else if !any {
            task.data_size = rng.below(512 * 8) as u32;
        }
        if rng.below(3) != 0 {
            let at = (task.data_ptr & 0x7F_FFFF) as usize;
            for i in 0..(task.data_size as usize / 8).min(512) {
                let (w0, w1) = command(&mut rng);
                put(&mut ram, at + i * 8, w0, w1);
            }
        }
        // Start with a sane count so the fuzz gets through many lists.
        if !any {
            let at = (task.data_ptr & 0x7F_FFFF) as usize;
            put(&mut ram, at, 0x0800_0000 | (rng.u32() & 0xFFF), (rng.u32() & 0x0FFF_0000) | (rng.u32() & 0x3FF));
        }
        commands += (task.data_size as u64 / 8).min(0x2000);
        run_task(&mut ram, &task, &mut st);
        if round % 50 == 0 {
            st = AudioState::default();
        }
    }
    println!("{commands} commands in {:.2} s", start.elapsed().as_secs_f32());
}

/// The heaviest list a task can name: `commands` mixing commands, each
/// over the largest count (64 KB, wrapping DMEM as the microcode's
/// addresses do). Returns how long it took.
fn heaviest(commands: usize) -> Duration {
    let mut ram = vec![0u8; RDRAM];
    let mut rng = Rng(0x5EED_A0D1_0000_0002);
    for b in ram[0x10_0000..0x20_0000].iter_mut() {
        *b = rng.next() as u8;
    }
    let heavy = [
        (0x0300_0000 | 0x08 << 16, 0x0010_0000), // ENVMIXER, aux
        (0x0500_FFFF, 0x0010_1000),              // RESAMPLE, max pitch
        (0x0100_0000, 0x0010_2000),              // ADPCM
        (0x0E00_7FFF, 0x0010_3000),              // POLEF
        (0x0C00_7FFF, 0x0000_0800),              // MIXER
        (0x0D00_0000, 0x0000_0800),              // INTERLEAVE
    ];
    let mut at = 0x1000;
    put(&mut ram, at, 0x0800_0000, 0x0000_FFFF); // SETBUFF count 0xFFFF
    at += 8;
    put(&mut ram, at, 0x0808_0000, 0x0100_0200); // SETBUFF aux outs
    at += 8;
    for i in 0..commands - 2 {
        let (w0, w1) = heavy[i % heavy.len()];
        put(&mut ram, at, w0, w1);
        at += 8;
    }
    let task = OsTask { kind: 2, data_ptr: 0x1000, data_size: commands as u32 * 8, ..Default::default() };
    let start = Instant::now();
    run_task(&mut ram, &task, &mut AudioState::default());
    start.elapsed()
}

/// A slice of the heaviest list (the whole one is 0x2000 commands): it
/// finishes, in time proportional to its length.
#[test]
fn a_heavy_task_finishes() {
    let t = heaviest(40);
    println!("40 heaviest audio commands: {:.2} s", t.as_secs_f32());
    assert!(t < Duration::from_secs(30), "{t:?}");
}

/// The whole heaviest list (0x2000 commands): 1.8 s in release, 75 s in
/// debug, on the machine this was written on. Bounded, but long.
#[test]
#[ignore = "slow in debug; run with --release -- --ignored"]
fn the_heaviest_task_finishes() {
    let t = heaviest(0x2000);
    println!("heaviest audio task: {:.2} s", t.as_secs_f32());
    assert!(t < Duration::from_secs(120), "{t:?}");
}
