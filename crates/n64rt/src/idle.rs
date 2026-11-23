//! Idle loops: tight loops that only read RAM and compare, waiting for an
//! interrupt to change what they read. Until the next interrupt or event
//! nothing they read can change, so the machine moves time straight on to
//! it: exactly what stepping the loop would have done, minus the work.

use std::collections::HashMap;
use vr4300::{decode, Op};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdleLoop {
    /// Instructions per pass, delay slot included.
    pub len: u64,
    /// (base register, offset) of each load; bases never change in the loop.
    pub loads: Vec<(u8, i16)>,
}

/// The registers an op reads and the one it writes, if it may appear in an
/// idle loop at all.
fn regs(op: Op) -> Option<(Vec<u8>, Option<u8>, Option<(u8, i16)>)> {
    use Op::*;
    Some(match op {
        Lw { rs, rt, imm } | Lh { rs, rt, imm } | Lhu { rs, rt, imm } | Lb { rs, rt, imm } | Lbu { rs, rt, imm }
        | Lwu { rs, rt, imm } => (vec![rs], Some(rt), Some((rs, imm))),
        Lui { rt, .. } => (vec![], Some(rt), None),
        Addiu { rs, rt, .. } | Andi { rs, rt, .. } | Ori { rs, rt, .. } | Xori { rs, rt, .. } | Slti { rs, rt, .. }
        | Sltiu { rs, rt, .. } => (vec![rs], Some(rt), None),
        Addu { rs, rt, rd } | Subu { rs, rt, rd } | And { rs, rt, rd } | Or { rs, rt, rd } | Xor { rs, rt, rd }
        | Nor { rs, rt, rd } | Slt { rs, rt, rd } | Sltu { rs, rt, rd } => (vec![rs, rt], Some(rd), None),
        Sll { rt, rd, .. } | Srl { rt, rd, .. } | Sra { rt, rd, .. } => (vec![rt], Some(rd), None),
        Beq { rs, rt, .. } | Bne { rs, rt, .. } => (vec![rs, rt], None, None),
        Blez { rs, .. } | Bgtz { rs, .. } | Bltz { rs, .. } | Bgez { rs, .. } => (vec![rs], None, None),
        J { .. } => (vec![], None, None),
        _ => return None,
    })
}

/// Where a branch or jump at `pc` goes, if its target is fixed.
fn target(pc: u32, op: Op) -> Option<u32> {
    use Op::*;
    let rel = |imm: i16| pc.wrapping_add(4).wrapping_add(((imm as i32) << 2) as u32);
    match op {
        Beq { imm, .. } | Bne { imm, .. } | Blez { imm, .. } | Bgtz { imm, .. } | Bltz { imm, .. } | Bgez { imm, .. } => {
            Some(rel(imm))
        }
        J { target } => Some((pc.wrapping_add(4) & 0xF000_0000) | target),
        _ => None,
    }
}

/// Decides whether `words`, starting at address `top`, is an idle loop: its
/// second-last instruction branches back to `top` (the last is that
/// branch's delay slot), it holds only loads, arithmetic and non-likely,
/// non-linking branches, no branch lands inside it, and no state carries
/// from one pass to the next.
pub fn analyze(top: u32, words: &[u32]) -> Option<IdleLoop> {
    if words.len() < 2 || words.len() > 16 {
        return None;
    }
    // Offsets from `top`, wrapping like the CPU's addresses.
    let len_bytes = 4 * words.len() as u32;
    for (i, &w) in words.iter().enumerate() {
        let pc = top.wrapping_add(4 * i as u32);
        let op = decode(w);
        if let Some(t) = target(pc, op) {
            let last_branch = i == words.len() - 2;
            if last_branch && t != top {
                return None;
            }
            if !last_branch && t.wrapping_sub(top) < len_bytes {
                return None;
            }
        } else if i == words.len() - 2 {
            return None;
        }
    }
    let ops: Vec<_> = words.iter().map(|&w| regs(decode(w))).collect::<Option<_>>()?;
    let written_anywhere: Vec<u8> = ops.iter().filter_map(|(_, w, _)| *w).filter(|&r| r != 0).collect();
    let mut written = [false; 32];
    let mut loads = Vec::new();
    for (reads, write, load) in ops {
        for r in reads {
            if r != 0 && written_anywhere.contains(&r) && !written[r as usize] {
                return None; // read before this pass wrote it: carried state
            }
        }
        if let Some((base, imm)) = load {
            if written_anywhere.contains(&base) {
                return None;
            }
            loads.push((base, imm));
        }
        if let Some(w) = write {
            written[w as usize] = true;
        }
    }
    Some(IdleLoop { len: words.len() as u64, loads })
}

/// Idle-loop analyses by (top, delay slot), each kept with the code words it
/// was made from. Code can be overwritten (overlays), so every lookup
/// compares the words and analyses again when they changed.
#[derive(Debug, Clone, Default)]
pub struct IdleCache {
    map: HashMap<(u32, u32), (Vec<u32>, Option<IdleLoop>)>,
}

impl IdleCache {
    pub fn get(&mut self, top: u32, slot: u32, words: &[u32]) -> Option<&IdleLoop> {
        let key = (top, slot);
        let stale = self.map.get(&key).is_none_or(|(w, _)| w.as_slice() != words);
        if stale {
            self.map.insert(key, (words.to_vec(), analyze(top, words)));
        }
        self.map[&key].1.as_ref()
    }
}
