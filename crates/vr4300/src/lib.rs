//! NEC VR4300 (the N64's CPU, MIPS III) instruction decoding and disassembly.

mod disasm;
mod op;

pub use disasm::disasm;
pub use op::{decode, FpFmt, FpOp, Op};
