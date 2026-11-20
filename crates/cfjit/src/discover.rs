//! Start-up discovery: where the game's code is, found by walking it.
//!
//! Recursive descent from the roots over the code segment: branch targets
//! and fall-throughs, call targets and return addresses, and `jr` jump tables
//! (`lui / addu / lw / jr`). Function pointers are invisible to the walk, so
//! any in-segment address that points at a function prologue
//! (`addiu sp, sp, -N`), stored as data or built by a `lui / addiu` pair, is
//! a root too. Whatever this misses is compiled when first reached.

use crate::emit::block_shape;
use std::collections::BTreeSet;
use vr4300::{decode, Op};

fn be(r: &[u8], pa: usize) -> Option<u32> {
    r.get(pa..pa + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()))
}

fn sext(a: u32) -> u64 {
    a as i32 as i64 as u64
}

fn is_prologue(w: Option<u32>) -> bool {
    matches!(w.map(decode), Some(Op::Addiu { rs: 29, rt: 29, imm }) if imm < 0)
}

/// Block start addresses reachable from `roots` inside `seg` (start, end).
pub fn discover(rdram: &[u8], roots: &[u32], seg: (u32, u32)) -> Vec<u32> {
    let in_seg = |a: u32| a >= seg.0 && a < seg.1 && a & 3 == 0;
    let word = |a: u32| if in_seg(a) { be(rdram, (a & 0x1FFF_FFFF) as usize) } else { None };
    let mut work: Vec<u32> = roots.iter().copied().filter(|&a| in_seg(a)).collect();

    // Function pointers: in data, and built by lui/addiu pairs.
    for a in (seg.0..seg.1).step_by(4) {
        let Some(w) = word(a) else { break };
        if in_seg(w) && is_prologue(word(w)) {
            work.push(w);
        }
        if let Op::Lui { rt, imm } = decode(w) {
            for k in 1..=4 {
                if let Some(Op::Addiu { rs, imm: lo, .. }) = word(a + 4 * k).map(decode) {
                    if rs == rt {
                        let p = ((imm as u16 as u32) << 16).wrapping_add(lo as i32 as u32);
                        if in_seg(p) && is_prologue(word(p)) {
                            work.push(p);
                        }
                        break;
                    }
                }
            }
        }
    }

    let mut seen = BTreeSet::new();
    while let Some(a) = work.pop() {
        if !seen.insert(a) {
            continue;
        }
        let insns = block_shape(sext(a), |x| word(x as u32));
        let Some(last) = insns.last() else { continue };
        let branch = insns.iter().position(|i| decode(i.word).is_branch());
        let Some(bi) = branch else {
            match decode(last.word) {
                Op::Unknown(_) | Op::Eret => {}
                // A syscall's handler returns past it; a capped block runs on.
                _ => work.push(last.pc as u32 + 4),
            }
            continue;
        };
        let pc = insns[bi].pc as u32;
        let fall = pc.wrapping_add(8);
        let rel = |imm: i16| pc.wrapping_add(4).wrapping_add(((imm as i32) << 2) as u32);
        let region = pc.wrapping_add(4) & 0xF000_0000;
        use Op::*;
        match decode(insns[bi].word) {
            J { target } => work.push(region | target),
            Jal { target } => work.extend([region | target, fall]),
            Jr { rs: 31 } => {}
            Jr { rs } => work.extend(jump_table(pc, rs, &word, &in_seg)),
            Jalr { .. } => work.push(fall),
            Beq { imm, .. } | Bne { imm, .. } | Blez { imm, .. } | Bgtz { imm, .. } | Beql { imm, .. } | Bnel { imm, .. }
            | Blezl { imm, .. } | Bgtzl { imm, .. } | Bltz { imm, .. } | Bgez { imm, .. } | Bltzl { imm, .. } | Bgezl { imm, .. }
            | Bltzal { imm, .. } | Bgezal { imm, .. } | Bltzall { imm, .. } | Bgezall { imm, .. } | Bc1 { imm, .. } => {
                work.extend([rel(imm), fall])
            }
            _ => {}
        }
    }
    seen.into_iter().collect()
}

/// The targets of a `jr rs` that reads a jump table: `lw rs, lo(base)`
/// shortly before, with `base` coming from `lui reg, hi` (possibly through an
/// `addu base, reg, index`). Entries are read until one is not code.
fn jump_table(pc: u32, rs: u8, word: &impl Fn(u32) -> Option<u32>, in_seg: &impl Fn(u32) -> bool) -> Vec<u32> {
    let back = |k: u32| word(pc.wrapping_sub(4 * k)).map(decode);
    let Some((k_lw, base, lo)) = (1..=16).find_map(|k| match back(k) {
        Some(Op::Lw { rs: b, rt, imm }) if rt == rs => Some((k, b, imm)),
        _ => None,
    }) else {
        return Vec::new();
    };
    let mut regs = vec![base];
    let mut hi = None;
    for k in k_lw + 1..=k_lw + 16 {
        match back(k) {
            Some(Op::Addu { rs: a, rt: b, rd }) if regs.contains(&rd) => regs.extend([a, b]),
            Some(Op::Lui { rt, imm }) if regs.contains(&rt) => {
                hi = Some(imm as u16 as u32);
                break;
            }
            _ => {}
        }
    }
    let Some(hi) = hi else { return Vec::new() };
    let table = (hi << 16).wrapping_add(lo as i32 as u32);
    let mut out = Vec::new();
    for i in 0..1024 {
        match word(table.wrapping_add(4 * i)) {
            Some(t) if in_seg(t) => out.push(t),
            _ => break,
        }
    }
    out
}
