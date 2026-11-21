//! Start-up compiling in slices (so a window can draw between them) does
//! the same work as compiling everything at once.

mod common;
use common::*;
use n64rt::{Executor, Interp};

/// Four blocks chained by jumps: addiu t0,t0,k ; j next ; nop.
fn program() -> Vec<u32> {
    let mut p = vec![0u32; 0x100 / 4];
    for k in 0..4u32 {
        let at = (k * 0x40 / 4) as usize;
        let next = PROG + ((k + 1) % 4) * 0x40;
        p[at] = 0x2508_0000 | (k + 1);
        p[at + 1] = 0x0800_0000 | (next & 0x0FFF_FFFF) >> 2;
    }
    p
}

#[test]
fn precompile_in_slices_compiles_the_same_blocks() {
    let prog = program();
    let (_, mut whole_bus) = machine(&prog, &[0; 32]);
    let mut whole = cfjit::Jit::new();
    let n = whole.precompile(&mut whole_bus, PROG);
    assert_eq!(n, 4, "the four blocks are found");

    let (mut cpu, mut bus) = machine(&prog, &[0; 32]);
    let mut sliced = cfjit::Jit::new();
    let mut job = sliced.precompile_start(&mut bus, PROG);
    assert_eq!(job.total(), 4);
    let mut steps = 0;
    while !sliced.precompile_some(&mut bus, &mut job, 1) {
        steps += 1;
        assert_eq!(job.done(), steps);
    }
    assert_eq!(job.done(), 4);
    assert_eq!(sliced.precompiled, 4);

    // And the sliced recompiler runs the program like the interpreter.
    let (mut ci, mut bi) = machine(&prog, &[0; 32]);
    for _ in 0..12 {
        Interp.run_block(&mut ci, &mut bi, u64::MAX);
        sliced.run_block(&mut cpu, &mut bus, u64::MAX);
    }
    assert_eq!(ci.state_bytes(), cpu.state_bytes());
}
