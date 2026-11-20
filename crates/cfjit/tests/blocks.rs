mod common;
use common::*;
use n64rt::bus::{Event, SP_STATUS};
use n64rt::Executor;

#[test]
fn jit_block_equals_interpreter_block() {
    let mut r = Rng(0x0BAD_C0DE_1234_5678);
    for case in 0..500 {
        let prog = random_program(&mut r);
        let regs = r.regs();
        same_in_both(&prog, &regs, 3, &format!("case {case}"));
    }
}

#[test]
fn exception_mid_block_stops_there() {
    // nop, addiu t0,t0,1, syscall, addiu t1,t1,1
    same_in_both(&[0, 0x2508_0001, 0x0000_000C, 0x2529_0001], &[0; 32], 2, "syscall");
}

#[test]
fn branch_and_delay_slot() {
    // addiu t0,zero,5 ; beq t0,t0,+3 ; addiu t1,zero,7 (slot) ; ... ; target: addiu t2,zero,9
    let prog = [0x2408_0005, 0x1108_0003, 0x2409_0007, 0, 0, 0x240A_0009, 0, 0];
    same_in_both(&prog, &[0; 32], 3, "beq");
}

#[test]
fn io_read_mid_block_sees_due_event() {
    // nop ; lui t0,0xA404 ; lw t1,0x10(t0)  -- SP_STATUS at cycle 2
    let prog = [0, 0x3C08_A404, 0x8D09_0010, 0];
    for engine in 0..2 {
        let (mut cpu, mut bus) = machine(&prog, &[0; 32]);
        bus.sp.status = 0; // running
        bus.now = 0;
        bus.schedule(1, Event::SpDone); // due before the lw executes
        let mut jit = cfjit::Jit::new();
        if engine == 0 {
            run_interp(&mut cpu, &mut bus);
        } else {
            jit.run_block(&mut cpu, &mut bus, u64::MAX).insns;
        }
        assert_ne!(cpu.gpr[9] & 1, 0, "engine {engine}: the SP done event halted the RSP before the read");
        let _ = SP_STATUS;
    }
}

#[test]
fn many_blocks_in_a_row() {
    let mut r = Rng(0x5EED);
    let mut prog = Vec::new();
    for _ in 0..40 {
        prog.extend((0..6).map(|_| random_word(&mut r)));
    }
    fix_slots(&mut prog);
    prog.extend(std::iter::repeat_n(0, 100));
    let regs = r.regs();
    same_in_both(&prog, &regs, 30, "long program");
}

