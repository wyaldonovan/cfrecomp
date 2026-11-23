//! Random register reads and writes, DMA requests and RSP task starts
//! through the bus, as the game (steered by whatever state it is in) can
//! make them: aligned 8/16/32/64-bit accesses, as the CPU issues them, to
//! every device and to RAM, with random RAM and random task structures.
//! Nothing may panic (run in debug, so arithmetic overflow panics too).
//! (A one-off run of 200,000 steps and 10,173 tasks took 474 s in debug.)

use cfinterp::Bus;
use n64rom::Rom;
use n64rt::bus::*;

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

fn rom() -> Rom {
    let mut b = vec![0u8; 0x10_0000];
    b[0..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (i, x) in b.iter_mut().enumerate().skip(0x1000) {
        *x = (i * 7) as u8;
    }
    Rom::from_bytes(b).unwrap()
}

/// Device register blocks: (base, size in bytes).
const DEVICES: [(u32, u32); 14] = [
    (0x03F0_0000, 0x100),   // RDRAM registers
    (0x0400_0000, 0x1000),  // DMEM
    (0x0400_1000, 0x1000),  // IMEM
    (0x0404_0000, 0x20),    // SP
    (0x0408_0000, 0x8),     // SP PC
    (0x0410_0000, 0x20),    // DP
    (0x0430_0000, 0x10),    // MI
    (0x0440_0000, 0x38),    // VI
    (0x0450_0000, 0x18),    // AI
    (0x0460_0000, 0x40),    // PI (and past its last register)
    (0x0470_0000, 0x20),    // RI
    (0x0480_0000, 0x20),    // SI
    (0x1FC0_07C0, 0x40),    // PIF RAM
    (0x1000_0000, 0x20_0000), // cartridge
];

/// An address the CPU could issue: aligned to `align`, in a device, in RAM
/// (visible or the hidden half), or anywhere.
fn address(rng: &mut Rng, align: u32) -> u32 {
    let a = match rng.below(10) {
        0..=5 => {
            let (base, size) = DEVICES[rng.below(DEVICES.len() as u64) as usize];
            base + rng.below(size as u64) as u32
        }
        6 | 7 => rng.u32() & 0x7F_FFFF,
        _ => rng.u32(),
    };
    a & !(align - 1)
}

/// A value for a write: random, or a small length (so DMA stays quick
/// enough to do many), or a register's "start" bits.
fn value(rng: &mut Rng) -> u32 {
    match rng.below(4) {
        0 => rng.u32() & 0xFFF,
        1 => rng.u32() & 0x00FF_0FFF,
        _ => rng.u32(),
    }
}

/// Puts a random task structure in DMEM, with a list somewhere in RAM,
/// and starts the RSP (clear HALT).
fn start_task(b: &mut N64Bus, rng: &mut Rng) {
    for i in 0..16 {
        let mut v = rng.u32();
        match i {
            0 => v = [1, 2, v][rng.below(3) as usize],
            6 if rng.below(2) == 0 => v = 0x10_0000, // ucode data where the ID text may be
            12 if rng.below(2) == 0 => v &= 0x3F_FFF8,
            13 => v &= 0x3F8,
            _ => {}
        }
        b.write32(0x0400_0FC0 + i * 4, v);
    }
    if rng.below(2) == 0 {
        let at = 0x10_0000 + rng.below(0x800) as usize;
        let id = b"RSP Gfx ucode F3DEX.NoN     1.21";
        b.rdram[at..at + id.len()].copy_from_slice(id);
    }
    // Most tasks run a short list (rsp_gfx and rsp_audio have their own
    // fuzzing of long ones): a few random commands, then ENDDL.
    if rng.below(4) != 0 {
        let at = (u32::from_be_bytes(b.dmem[0xFF0..0xFF4].try_into().unwrap()) & 0x7F_FFF8) as usize;
        let n = rng.below(16) as usize;
        for i in 0..=n {
            let w = if i == n { [0xB8, 0, 0, 0, 0, 0, 0, 0] } else { (rng.next()).to_be_bytes() };
            let p = (at + i * 8) & 0x7F_FFF8;
            b.rdram[p..p + 8].copy_from_slice(&w);
        }
    }
    b.write32(SP_STATUS, 0x5); // clear HALT and BROKE
    b.write32(SP_STATUS, 0x2); // set HALT again for the next one
}

#[test]
fn random_device_traffic_never_panics() {
    let mut rng = Rng(0x0B05_0000_5EED_0004);
    let mut b = N64Bus::new(rom());
    for x in b.rdram.iter_mut() {
        *x = rng.next() as u8;
    }
    let mut tasks = 0;
    for step in 0..8_000u32 {
        b.now += rng.below(5000);
        match rng.below(100) {
            0..=29 => {
                let a = address(&mut rng, 4);
                let v = value(&mut rng);
                // A large PI copy costs up to 16 MB: keep most small.
                let v = if a & 0xFFFF_FFF0 == PI_RD_LEN & 0xFFFF_FFF0 && rng.below(20) != 0 { v & 0xFFFF } else { v };
                // A random SP_STATUS write that starts the RSP runs whatever
                // task DMEM holds, often a list millions of commands long:
                // let one in eight through (start_task makes the rest).
                let v = if a == SP_STATUS && rng.below(8) != 0 { v & !1 } else { v };
                b.write32(a, v);
            }
            30..=49 => {
                let _ = b.read32(address(&mut rng, 4));
            }
            50..=56 => {
                let a = address(&mut rng, 1);
                b.write8(a, rng.next() as u8);
                let _ = b.read8(a);
            }
            57..=63 => {
                let a = address(&mut rng, 2);
                b.write16(a, rng.next() as u16);
                let _ = b.read16(a);
            }
            64..=69 => {
                let a = address(&mut rng, 8);
                b.write64(a, rng.next());
                let _ = b.read64(a);
            }
            70..=74 => {
                // DMA requests, with addresses anywhere.
                let (addr_reg, len_reg) = [
                    (SP_DRAM_ADDR, SP_RD_LEN),
                    (SP_DRAM_ADDR, SP_WR_LEN),
                    (PI_DRAM_ADDR, PI_WR_LEN),
                    (PI_DRAM_ADDR, PI_RD_LEN),
                    (SI_DRAM_ADDR, SI_PIF_ADDR_RD64B),
                    (SI_DRAM_ADDR, SI_PIF_ADDR_WR64B),
                    (AI_DRAM_ADDR, AI_LEN),
                ][rng.below(7) as usize];
                b.write32(SP_MEM_ADDR, rng.u32());
                b.write32(PI_CART_ADDR, if rng.below(2) == 0 { 0x1000_0000 + rng.below(0x30_0000) as u32 } else { rng.u32() });
                b.write32(addr_reg, rng.u32());
                let len = if len_reg == PI_WR_LEN && rng.below(10) != 0 { rng.u32() & 0xFFFF } else { rng.u32() };
                b.write32(len_reg, len);
            }
            75 => {
                start_task(&mut b, &mut rng);
                tasks += 1;
            }
            76..=84 => {
                // A PIF command block of random bytes through SI.
                for i in 0..16 {
                    b.write32(0x1FC0_07C0 + i * 4, rng.u32());
                }
                b.write32(SI_DRAM_ADDR, rng.u32() & 0x7F_FFF8);
                b.write32(SI_PIF_ADDR_RD64B, 0);
            }
            _ => b.run_events(),
        }
        if step % 1000 == 0 {
            let _ = b.ai.take_samples();
            b.rsp.draws.clear();
            let _ = b.state_bytes();
        }
    }
    println!("{tasks} RSP tasks started");
}
