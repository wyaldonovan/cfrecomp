//! The recompiled game can reach only its own machine: whatever address a
//! load or store computes (and an opponent can steer the game's state
//! through controller input online), compiled code touches nothing outside
//! the emulated RAM. Every kind of load and store, at wild addresses,
//! must behave exactly as the interpreter (safe Rust) does: in RAM it
//! reads or writes the machine's memory, anywhere else it goes to the
//! device bus or raises the N64's own address exception.

mod common;

use cfinterp::Cpu;
use common::*;
use n64rt::{Executor, Interp, N64Bus};

const RAM: u64 = n64rt::bus::RDRAM_SIZE as u64;

/// Base addresses at and around every edge that matters.
fn wild_base(r: &mut Rng) -> u64 {
    let k = r.next() % 24;
    let near = |a: u64, r: &mut Rng| a.wrapping_add(r.next() % 32).wrapping_sub(16);
    let v32 = match r.next() % 12 {
        0 => near(0x8000_0000 + RAM, r),         // just past the end of RAM (kseg0)
        1 => near(0xA000_0000 + RAM, r),         // ... and kseg1
        2 => near(0x8000_0000, r),               // start of RAM
        3 => near(0x8080_0000, r),               // past the 8 MB buffer the RAM lives in
        4 => near(0xA000_0000 - 4, r),           // top of kseg0
        5 => near(0xC000_0000, r),               // kseg2
        6 => near(0x0000_0000, r),               // kuseg
        7 => near(0x8000_0000 + RAM - k * 8, r), // inside, near the end
        8 => 0x8000_0000 | (r.next() & 0x1FFF_FFFF),
        9 => near(0xA400_0000, r), // device registers
        _ => {
            // Any 64-bit value at all, sign-extended or not.
            return if r.next() % 2 == 0 { r.next() } else { r.next() as u32 as i32 as i64 as u64 };
        }
    };
    (v32 as u32) as i32 as i64 as u64
}

/// Every load and store opcode, with base r16 and a full-range offset.
fn wild_access(r: &mut Rng) -> u32 {
    let ops = [
        0x20u32, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, // lb lh lwl lw lbu lhu lwr lwu
        0x28, 0x29, 0x2A, 0x2B, 0x2C, 0x2D, 0x2E, // sb sh swl sw sdl sdr swr
        0x1A, 0x1B, 0x37, 0x3F, // ldl ldr ld sd
        0x30, 0x34, 0x38, 0x3C, // ll lld sc scd
        0x31, 0x35, 0x39, 0x3D, // lwc1 ldc1 swc1 sdc1
        0x2F, // cache
    ];
    let rt = 1 + (r.next() % 15) as u32; // never r16, the base
    (r.pick(&ops) << 26) | (16 << 21) | (rt << 16) | (r.next() as u16 as u32)
}

fn machines(words: &[u32], regs: &[u64; 32]) -> ((Cpu, N64Bus), (Cpu, N64Bus)) {
    let make = || {
        let (mut c, b) = machine(words, regs);
        c.cop0.status |= 1 << 29; // COP1 usable: the FPU loads and stores run natively
        c.gpr[16] = regs[16];
        (c, b)
    };
    (make(), make())
}

#[test]
fn wild_loads_and_stores_stay_inside_the_machine() {
    let mut r = Rng(0x5EED_5A1D_B0C5_0001);
    let mut jit = cfjit::Jit::new();
    for case in 0..1500 {
        let n = 1 + (r.next() % 6) as usize;
        let mut words: Vec<u32> = (0..n).map(|_| wild_access(&mut r)).collect();
        words.extend(std::iter::repeat_n(0, 8));
        let mut regs = r.regs();
        regs[16] = wild_base(&mut r);
        jit.forget_blocks();
        let ((mut ci, mut bi), (mut cj, mut bj)) = machines(&words, &regs);
        for k in 0..3 {
            let ni = Interp.run_block(&mut ci, &mut bi, u64::MAX).insns;
            let nj = jit.run_block(&mut cj, &mut bj, u64::MAX).insns;
            let what = format!("case {case} block {k}: base {:016X} program {:08X?}", regs[16], &words[..n]);
            assert_eq!(ni, nj, "{what}: instruction count");
            assert_eq!(ci.state_bytes(), cj.state_bytes(), "{what}: cpu state");
            assert_eq!(bi.state_bytes(), bj.state_bytes(), "{what}: device state");
            assert!(bi.rdram == bj.rdram, "{what}: RAM");
        }
    }
}
