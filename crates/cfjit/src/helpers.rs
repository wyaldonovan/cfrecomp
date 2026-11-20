//! Rust functions native code calls. They run the interpreter's own code, so
//! anything not emitted natively behaves exactly as in the interpreter.

use crate::ctx::JitCtx;
use cfinterp::ExecOutcome;

/// `helper_exec` results.
pub const NEXT: u32 = 0;
/// A branch: the delay slot runs next, then `branch_target`.
pub const BRANCH: u32 = 1;
/// Leave the block now: an exception was taken, `eret` returned, or a
/// branch-likely skipped its slot (`pc` is already right).
pub const LEAVE: u32 = 2;

/// Runs one instruction through the interpreter, after bringing the devices
/// up to the current time (as the interpreter does after every instruction).
///
/// # Safety
/// `ctx` is the live context of the running block.
pub unsafe extern "C" fn helper_exec(ctx: *mut JitCtx, pc: u64, word: u32, in_delay: u32) -> u32 {
    let ctx = unsafe { &mut *ctx };
    let (cpu, bus) = unsafe { ctx.parts() };
    bus.io_sync(cpu.cycles);
    match cpu.exec_one(bus, pc, word, in_delay != 0) {
        ExecOutcome::Next => NEXT,
        ExecOutcome::Branch { likely_skip: true, .. } => LEAVE,
        ExecOutcome::Branch { target, .. } => {
            ctx.branch_target = target;
            BRANCH
        }
        ExecOutcome::Exception => LEAVE,
    }
}

/// After a delay slot: continue at the branch target.
///
/// # Safety
/// `ctx` is the live context of the running block.
pub unsafe extern "C" fn helper_end_branch(ctx: *mut JitCtx) {
    let ctx = unsafe { &mut *ctx };
    let target = ctx.branch_target;
    let (cpu, _) = unsafe { ctx.parts() };
    cpu.set_pc(target);
}
