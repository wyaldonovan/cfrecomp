//! Results are a function of the machine's state, never of what the
//! recompiler happened to compile before.

mod common;
use common::*;
use n64rt::{Executor, Interp};

const KSEG0: u64 = 0xFFFF_FFFF_8010_0000;
const KSEG1: u64 = 0xFFFF_FFFF_A010_0000;

/// One block at `pc` in each engine from identical machines, compared.
fn one_block(jit: &mut cfjit::Jit, prog: &[u32], pc: u64, what: &str) {
    let (mut ci, mut bi) = machine(prog, &[0; 32]);
    let (mut cj, mut bj) = machine(prog, &[0; 32]);
    ci.set_pc(pc);
    cj.set_pc(pc);
    Interp.run_block(&mut ci, &mut bi, u64::MAX);
    jit.run_block(&mut cj, &mut bj, u64::MAX);
    assert_eq!(ci.state_bytes(), cj.state_bytes(), "{what}");
}

#[test]
fn kseg0_and_kseg1_aliases_run_their_own_code() {
    // bgezal zero,+2 ; nop : the link and the target carry the segment.
    let mut prog = vec![0x0411_0002, 0];
    prog.extend(std::iter::repeat_n(0, 70));
    for order in [[KSEG1, KSEG0], [KSEG0, KSEG1]] {
        let mut jit = cfjit::Jit::new();
        for round in 0..2 {
            for pc in order {
                one_block(&mut jit, &prog, pc, &format!("order {:08X} first, round {round}, pc {:08X}", order[0] as u32, pc as u32));
            }
        }
    }
}

#[test]
fn verify_keeps_verifying_after_a_data_write_beside_code() {
    // addiu t0,t0,1 ; j PROG+0x40 ; nop | +0x40: sw t1,0(t2) ; j PROG ; nop
    let mut prog = vec![0u32; 0x60 / 4];
    prog[0] = 0x2508_0001;
    prog[1] = 0x0800_0000 | ((PROG + 0x40) & 0x0FFF_FFFF) >> 2;
    prog[0x40 / 4] = 0xAD49_0000;
    prog[0x44 / 4] = 0x0800_0000 | (PROG & 0x0FFF_FFFF) >> 2;
    let (mut cpu, mut bus) = machine(&prog, &[0; 32]);
    cpu.gpr[9] = 0x1234;
    cpu.gpr[10] = 0xFFFF_FFFF_8010_0080; // a data word in the code's 256-byte line
    let mut v = cfjit::Verify::new();
    for _ in 0..40 {
        v.run_block(&mut cpu, &mut bus, u64::MAX);
    }
    // The storing block cannot be replayed; the other one can, every time.
    assert_eq!(v.mismatches, 0);
    assert!(v.verified >= 19, "verified {}, unverifiable {}", v.verified, v.unverifiable);
}
