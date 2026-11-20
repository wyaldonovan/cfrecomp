//! COP1, the floating-point unit.

use crate::{Bus, Cpu};
use vr4300::Op;

#[derive(Debug, Clone, Default)]
pub struct Fpu {
    pub fgr: [u64; 32],
    pub fcr31: u32,
}

impl Cpu {
    pub(crate) fn exec_cop1(&mut self, _op: Op, word: u32, _bus: &mut impl Bus) {
        self.unimplemented_op(word);
    }
}
