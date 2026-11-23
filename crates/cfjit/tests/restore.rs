//! Rollback puts older RAM back under the recompiler: code compiled from
//! what the restore replaced must not run.

mod common;

use common::*;
use cfinterp::Bus;
use n64rt::Executor;

/// `addiu r8, r0, n` then a jump back to the start.
fn program(n: u16) -> Vec<u32> {
    vec![0x2408_0000 | n as u32, 0x0800_0000 | ((PROG & 0x0FFF_FFFF) >> 2), 0]
}

#[test]
fn restoring_older_code_drops_code_compiled_from_newer() {
    let (cpu0, mut bus) = machine(&program(1), &[0; 32]);
    let mut jit = cfjit::Jit::new();
    let snap = bus.snapshot();
    let mut cpu = cpu0.clone();
    jit.run_block(&mut cpu, &mut bus, u64::MAX);
    assert_eq!(cpu.gpr[8], 1, "the old code");
    // New code over the old, written as a store or DMA would.
    bus.write32(PROG & 0x1FFF_FFFF, program(2)[0]);
    let mut cpu = cpu0.clone();
    jit.run_block(&mut cpu, &mut bus, u64::MAX);
    assert_eq!(cpu.gpr[8], 2, "the new code, compiled");
    bus.restore_from(&snap);
    let mut cpu = cpu0.clone();
    jit.run_block(&mut cpu, &mut bus, u64::MAX);
    assert_eq!(cpu.gpr[8], 1, "restored: the old code runs again");
}
