mod common;
use cfinterp::Bus;
use common::*;
use n64rt::Executor;

/// Loads and stores of every width (rt = t0..t3, base = r16).
const MEM_OPS: [(u32, &str); 11] = [
    (0x20, "lb"),
    (0x24, "lbu"),
    (0x21, "lh"),
    (0x25, "lhu"),
    (0x23, "lw"),
    (0x27, "lwu"),
    (0x37, "ld"),
    (0x28, "sb"),
    (0x29, "sh"),
    (0x2B, "sw"),
    (0x3F, "sd"),
];

/// Bases that exercise every path: kseg0 and kseg1 RAM, the end of RDRAM,
/// past RDRAM, a device register, and a TLB-mapped address.
const BASES: [u64; 7] = [
    0xFFFF_FFFF_8001_0000,
    0xFFFF_FFFF_A001_0000,
    0xFFFF_FFFF_803F_FFF0,
    0xFFFF_FFFF_8050_0000,
    0xFFFF_FFFF_A404_0010, // SP_STATUS
    0x0000_0000_0000_1000, // kuseg: TLB refill
    0x1234_5678_8001_0100, // upper bits set: 32-bit addressing ignores them
];

#[test]
fn loads_and_stores_match_the_interpreter() {
    let mut r = Rng(0x10AD_5708_E000_0001);
    let mut jit = cfjit::Jit::new();
    for (op, name) in MEM_OPS {
        for case in 0..300 {
            let rt = 8 + (r.next() % 4) as u32;
            let off = (r.next() % 16) as u32; // includes misaligned offsets
            let word = (op << 26) | (16 << 21) | (rt << 16) | off;
            if !matches!(name, "lwu" | "ld" | "sd") {
                assert!(cfjit::emits_natively(word), "{name} is not emitted natively");
            }
            let mut prog = vec![word, 0x2508_0001 /* addiu t0,t0,1 after it */];
            prog.extend(std::iter::repeat_n(0, 70));
            let mut regs = r.regs();
            regs[16] = BASES[(r.next() % BASES.len() as u64) as usize];
            jit.forget_blocks();
            let (mut ci, mut bi) = machine(&prog, &regs);
            let (mut cj, mut bj) = machine(&prog, &regs);
            ci.gpr[16] = regs[16];
            cj.gpr[16] = regs[16];
            for a in (0x1_0000..0x1_0200).step_by(4) {
                let v = (r.next() as u32) | 1;
                bi.write32(a, v);
                bj.write32(a, v);
            }
            for k in 0..2 {
                run_interp(&mut ci, &mut bi);
                jit.run_block(&mut cj, &mut bj, u64::MAX).insns;
                let what = format!("{name} case {case} block {k} base {:016X} off {off}", regs[16]);
                assert_eq!(ci.state_bytes(), cj.state_bytes(), "{what}: cpu");
                assert_eq!(bi.state_bytes(), bj.state_bytes(), "{what}: devices");
                assert!(bi.rdram == bj.rdram, "{what}: RAM");
            }
        }
    }
}

#[test]
fn store_into_compiled_code_recompiles_it() {
    // Block A at PROG: addiu t0,t0,1 ; j PROG+0x40 ; nop.
    // At PROG+0x40: sw t1,0(t2) (overwrites A's first instruction with t1 =
    // addiu t0,t0,5) ; j PROG ; nop. Then A runs again: it must add 5.
    let a = [0x2508_0001, 0x0800_0000 | (((PROG + 0x40) & 0x0FFF_FFFF) >> 2), 0];
    let mut prog = vec![0; 0x60];
    prog[..3].copy_from_slice(&a);
    prog[0x10] = 0xAD49_0000; // sw t1,0(t2)
    prog[0x11] = 0x0800_0000 | ((PROG & 0x0FFF_FFFF) >> 2);
    let mut regs = [0u64; 32];
    regs[9] = 0x2508_0005;
    regs[10] = PROG as i32 as i64 as u64;
    same_in_both(&prog, &regs, 6, "self-modifying store");
}

#[test]
fn dma_over_compiled_code_recompiles_it() {
    let prog = [0x2508_0001, 0, 0];
    let (mut cpu, mut bus) = machine(&prog, &[0; 32]);
    let mut jit = cfjit::Jit::new();
    jit.run_block(&mut cpu, &mut bus, u64::MAX).insns;
    assert_eq!(cpu.gpr[8], 1);
    // The cartridge (zeros at 0x1000 in the test ROM) copies over the code:
    // the first instruction becomes a nop.
    bus.write32(n64rt::bus::PI_DRAM_ADDR, PROG & 0x1FFF_FFFF);
    bus.write32(n64rt::bus::PI_CART_ADDR, 0x1000_1000);
    bus.write32(n64rt::bus::PI_WR_LEN, 7);
    cpu.set_pc(PROG as i32 as i64 as u64);
    jit.run_block(&mut cpu, &mut bus, u64::MAX).insns;
    assert_eq!(cpu.gpr[8], 1, "the new code (a nop) ran, not the old addiu");
}

#[test]
fn data_writes_near_code_do_not_recompile_it() {
    // A store into a different 256-byte line than the code leaves it alone.
    let mut prog = vec![0x2508_0001, 0xAD49_0000 /* sw t1,0(t2) */, 0x0800_0000 | ((PROG & 0x0FFF_FFFF) >> 2), 0];
    prog.extend(std::iter::repeat_n(0, 0x80));
    let mut regs = [0u64; 32];
    regs[10] = (PROG + 0x100) as i32 as i64 as u64;
    let (mut cpu, mut bus) = machine(&prog, &regs);
    let mut jit = cfjit::Jit::new();
    for _ in 0..4 {
        jit.run_block(&mut cpu, &mut bus, u64::MAX).insns;
    }
    assert_eq!(jit.compiled_blocks(), 1, "one block, compiled once");
    assert_eq!(cpu.gpr[8], 4);
}
