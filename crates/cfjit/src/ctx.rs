//! What native code is handed: raw pointers to the machine, valid for the
//! duration of one block. Native code never holds a Rust reference; helpers
//! turn these back into `&mut` for the length of one call.

use cfinterp::Cpu;
use n64rt::N64Bus;

#[repr(C)]
pub struct JitCtx {
    pub cpu: *mut Cpu,
    pub bus: *mut N64Bus,
    /// The bus's RDRAM bytes (big-endian), for native loads and stores.
    pub rdram: *mut u8,
    /// The bus's code-line table: stores into a marked line take the slow path.
    pub code_lines: *const u8,
    /// Where execution goes after a branch's delay slot.
    pub branch_target: u64,
    /// Set by a helper when code changed under the running block: the
    /// interpreter finishes the block (it fetches every instruction afresh).
    pub interp_rest: u32,
    /// Set by a helper when the frame loop must look at the next boundary
    /// (a device was touched, COP0 written, an exception taken).
    pub stop: u32,
    /// Instructions this block ran through the interpreter's helper.
    pub helper_insns: u64,
}

impl JitCtx {
    /// The machine this block runs on. The references point at the machine,
    /// not at the context, so the context's own fields stay usable.
    ///
    /// # Safety
    /// `self.cpu` and `self.bus` point at live, distinct objects, nothing
    /// else borrows them, and the references do not outlive the helper call.
    pub unsafe fn parts<'a>(&self) -> (&'a mut Cpu, &'a mut N64Bus) {
        unsafe { (&mut *self.cpu, &mut *self.bus) }
    }
}
