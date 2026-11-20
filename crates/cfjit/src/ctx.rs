//! What native code is handed: raw pointers to the machine, valid for the
//! duration of one block. Native code never holds a Rust reference; helpers
//! turn these back into `&mut` for the length of one call.

use cfinterp::Cpu;
use n64rt::N64Bus;

#[repr(C)]
pub struct JitCtx {
    pub cpu: *mut Cpu,
    pub bus: *mut N64Bus,
    /// Where execution goes after a branch's delay slot.
    pub branch_target: u64,
}

impl JitCtx {
    /// # Safety
    /// `self.cpu` and `self.bus` point at live, distinct objects and nothing
    /// else borrows them during the call.
    pub unsafe fn parts(&mut self) -> (&mut Cpu, &mut N64Bus) {
        unsafe { (&mut *self.cpu, &mut *self.bus) }
    }
}
