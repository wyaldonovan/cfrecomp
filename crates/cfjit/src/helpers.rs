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
/// The caller has settled time with `helper_sync` first.
///
/// # Safety
/// `ctx` is the live context of the running block.
pub unsafe extern "C" fn helper_exec(ctx: *mut JitCtx, pc: u64, word: u32, in_delay: u32) -> u32 {
    let ctx = unsafe { &mut *ctx };
    ctx.helper_insns += 1;
    let (cpu, bus) = unsafe { ctx.parts() };
    bus.io_sync(cpu.cycles);
    bus.io_touched = false;
    let out = cpu.exec_one(bus, pc, word, in_delay != 0);
    // Anything that can change what the frame loop does between blocks
    // (interrupt state, event times) ends a chain of blocks.
    let cop0_write = word >> 26 == 0x10 && ((word >> 21) & 0x1F == 4 || (word >> 21) & 0x1F == 5 || (word >> 21) & 0x10 != 0);
    if bus.io_touched || cop0_write || out == ExecOutcome::Exception {
        ctx.stop = 1;
    }
    // Code changed: the rest of this block may be stale. A delay slot is the
    // block's last instruction, so only other instructions need the hand-over.
    if !bus.dirty_lines.is_empty() && in_delay == 0 && out == ExecOutcome::Next {
        ctx.interp_rest = 1;
        return LEAVE;
    }
    match out {
        ExecOutcome::Next => NEXT,
        ExecOutcome::Branch { likely_skip: true, .. } => LEAVE,
        ExecOutcome::Branch { target, .. } => {
            ctx.branch_target = target;
            BRANCH
        }
        ExecOutcome::Exception => LEAVE,
    }
}

/// Verify builds only: records the old bytes a native store is about to
/// overwrite.
///
/// # Safety
/// `ctx` is the live context of the running block.
pub unsafe extern "C" fn helper_journal(ctx: *mut JitCtx, pa: u64, size: u32) {
    let ctx = unsafe { &mut *ctx };
    let (_, bus) = unsafe { ctx.parts() };
    bus.journal_write(pa as usize, size as usize);
}

/// After a native write of Status: if that made an interrupt due, the frame
/// loop must see the next boundary.
///
/// # Safety
/// `ctx` is the live context of the running block.
pub unsafe extern "C" fn helper_status_written(ctx: *mut JitCtx) {
    let ctx = unsafe { &mut *ctx };
    let (cpu, bus) = unsafe { ctx.parts() };
    let st = cpu.cop0.status;
    let ip2 = if cfinterp::Bus::interrupt_pending(bus) { 1 << 10 } else { 0 };
    if st & 1 != 0 && st & 6 == 0 && (cpu.cop0.cause | ip2) & st & 0xFF00 != 0 {
        ctx.stop = 1;
    }
}

/// Settles `n` natively run instructions' time and records the position in
/// the block of the instruction about to run through a helper.
///
/// # Safety
/// `ctx` is the live context of the running block.
pub unsafe extern "C" fn helper_sync(ctx: *mut JitCtx, n: u32, pos: u64) {
    let ctx = unsafe { &mut *ctx };
    let (cpu, _) = unsafe { ctx.parts() };
    cpu.advance(n as u64);
    cpu.block_pos = pos as u32;
}

/// Ends the block at `pc` after settling `n` instructions' time.
///
/// # Safety
/// `ctx` is the live context of the running block.
pub unsafe extern "C" fn helper_finish(ctx: *mut JitCtx, n: u32, pc: u64) {
    let ctx = unsafe { &mut *ctx };
    let (cpu, _) = unsafe { ctx.parts() };
    cpu.advance(n as u64);
    cpu.end_block(pc);
}

/// After the delay slot of a branch the interpreter decided: settle time and
/// continue at its target.
///
/// # Safety
/// `ctx` is the live context of the running block.
pub unsafe extern "C" fn helper_finish_branch(ctx: *mut JitCtx, n: u32) {
    let ctx = unsafe { &mut *ctx };
    let target = ctx.branch_target;
    let (cpu, _) = unsafe { ctx.parts() };
    cpu.advance(n as u64);
    cpu.end_block(target);
}
