//! Code memory: one fixed arena per compiler, counted, so the recompiler can
//! tell when it is filling up and start a fresh one with only the live
//! blocks (cranelift-jit's default provider never returns memory on Windows).

use cranelift_jit::{ArenaMemoryProvider, BranchProtection, JITMemoryProvider};
use cranelift_module::ModuleResult;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const PAGE: usize = 4096;

fn align_up(x: usize, a: usize) -> usize {
    x.div_ceil(a) * a
}

/// An arena that counts what it hands out. After each finalize the arena
/// starts a new page-aligned segment, so the count rounds up there too.
pub(crate) struct CountedArena {
    inner: ArenaMemoryProvider,
    /// Bytes per protection since the last finalize: exec, read-write, read-only.
    pending: [usize; 3],
    used: Arc<AtomicUsize>,
}

impl CountedArena {
    pub(crate) fn new(size: usize, used: Arc<AtomicUsize>) -> CountedArena {
        let inner = ArenaMemoryProvider::new_with_size(size).expect("reserve code memory");
        CountedArena { inner, pending: [0; 3], used }
    }

    fn note(&mut self, kind: usize, size: usize, align: u64) {
        self.pending[kind] = align_up(self.pending[kind], (align as usize).max(1)) + size;
    }
}

impl JITMemoryProvider for CountedArena {
    fn allocate_readexec(&mut self, size: usize, align: u64) -> io::Result<*mut u8> {
        self.note(0, size, align);
        self.inner.allocate_readexec(size, align)
    }

    fn allocate_readwrite(&mut self, size: usize, align: u64) -> io::Result<*mut u8> {
        self.note(1, size, align);
        self.inner.allocate_readwrite(size, align)
    }

    fn allocate_readonly(&mut self, size: usize, align: u64) -> io::Result<*mut u8> {
        self.note(2, size, align);
        self.inner.allocate_readonly(size, align)
    }

    unsafe fn free_memory(&mut self) {
        // SAFETY: the caller guarantees no code from this arena runs again.
        unsafe { self.inner.free_memory() };
    }

    fn finalize(&mut self, branch_protection: BranchProtection) -> ModuleResult<()> {
        let bytes: usize = self.pending.iter().map(|&p| align_up(p, PAGE)).sum();
        self.used.fetch_add(bytes, Ordering::Relaxed);
        self.pending = [0; 3];
        self.inner.finalize(branch_protection)
    }
}
