mod common;
use common::*;

/// Integer instructions the plan requires to be emitted natively, as
/// encoders from random fields.
fn native_templates() -> Vec<(&'static str, fn(&mut Rng) -> u32)> {
    fn reg(r: &mut Rng) -> u32 {
        (r.next() % 32) as u32
    }
    fn sa(r: &mut Rng) -> u32 {
        (r.next() % 32) as u32
    }
    fn imm(r: &mut Rng) -> u32 {
        r.next() as u16 as u32
    }
    fn special(f: u32) -> impl Fn(&mut Rng) -> u32 {
        move |r| (reg(r) << 21) | (reg(r) << 16) | (reg(r) << 11) | (sa(r) << 6) | f
    }
    macro_rules! sp {
        ($name:expr, $f:expr) => {
            ($name, |r: &mut Rng| special($f)(r))
        };
    }
    macro_rules! it {
        ($name:expr, $op:expr) => {
            ($name, |r: &mut Rng| ($op << 26) | (reg(r) << 21) | (reg(r) << 16) | imm(r))
        };
    }
    vec![
        sp!("sll", 0x00),
        sp!("srl", 0x02),
        sp!("sra", 0x03),
        sp!("sllv", 0x04),
        sp!("srlv", 0x06),
        sp!("srav", 0x07),
        sp!("mfhi", 0x10),
        sp!("mthi", 0x11),
        sp!("mflo", 0x12),
        sp!("mtlo", 0x13),
        sp!("dsllv", 0x14),
        sp!("dsrlv", 0x16),
        sp!("dsrav", 0x17),
        sp!("addu", 0x21),
        sp!("subu", 0x23),
        sp!("and", 0x24),
        sp!("or", 0x25),
        sp!("xor", 0x26),
        sp!("nor", 0x27),
        sp!("slt", 0x2A),
        sp!("sltu", 0x2B),
        sp!("daddu", 0x2D),
        sp!("dsubu", 0x2F),
        sp!("dsll", 0x38),
        sp!("dsrl", 0x3A),
        sp!("dsra", 0x3B),
        sp!("dsll32", 0x3C),
        sp!("dsrl32", 0x3E),
        sp!("dsra32", 0x3F),
        it!("addiu", 0x09),
        it!("slti", 0x0A),
        it!("sltiu", 0x0B),
        it!("andi", 0x0C),
        it!("ori", 0x0D),
        it!("xori", 0x0E),
        it!("lui", 0x0F),
        it!("daddiu", 0x19),
    ]
}

/// Branches and jumps (with a small forward/backward offset into the nops).
fn branch_templates() -> Vec<(&'static str, fn(&mut Rng) -> u32)> {
    fn reg(r: &mut Rng) -> u32 {
        (r.next() % 32) as u32
    }
    fn off(r: &mut Rng) -> u32 {
        ((r.next() % 24) as i16 - 4) as u16 as u32
    }
    macro_rules! br {
        ($name:expr, $op:expr) => {
            ($name, |r: &mut Rng| ($op << 26) | (reg(r) << 21) | (reg(r) << 16) | off(r))
        };
    }
    macro_rules! rb {
        ($name:expr, $rt:expr) => {
            ($name, |r: &mut Rng| (1 << 26) | (reg(r) << 21) | ($rt << 16) | off(r))
        };
    }
    vec![
        br!("beq", 0x04),
        br!("bne", 0x05),
        br!("blez", 0x06),
        br!("bgtz", 0x07),
        br!("beql", 0x14),
        br!("bnel", 0x15),
        br!("blezl", 0x16),
        br!("bgtzl", 0x17),
        rb!("bltz", 0x00),
        rb!("bgez", 0x01),
        rb!("bltzl", 0x02),
        rb!("bgezl", 0x03),
        rb!("bltzal", 0x10),
        rb!("bgezal", 0x11),
        rb!("bltzall", 0x12),
        rb!("bgezall", 0x13),
        ("j", |r: &mut Rng| (0x02 << 26) | (((PROG & 0x0FFF_FFFF) >> 2) + (r.next() % 20) as u32)),
        ("jal", |r: &mut Rng| (0x03 << 26) | (((PROG & 0x0FFF_FFFF) >> 2) + (r.next() % 20) as u32)),
        // jr/jalr through r25, which the test points into the program.
        ("jr", |_: &mut Rng| (25 << 21) | 0x08),
        ("jalr", |r: &mut Rng| (25 << 21) | ((1 + (r.next() % 30) as u32) << 11) | 0x09),
    ]
}

#[test]
fn each_integer_op_matches_the_interpreter() {
    let mut r = Rng(0xC0FF_EE00_1234_5678);
    let mut jit = cfjit::Jit::new();
    for (name, enc) in native_templates() {
        for case in 0..400 {
            let word = enc(&mut r);
            assert!(cfjit::emits_natively(word), "{name} ({word:08X}) is not emitted natively");
            let mut prog = vec![word];
            prog.extend(std::iter::repeat_n(0, 70));
            let regs = r.regs();
            same_in_both_with(&mut jit, &prog, &regs, 2, &format!("{name} case {case}"));
        }
    }
}

#[test]
fn each_branch_matches_the_interpreter() {
    let mut r = Rng(0xB4A9_C4E5_0000_0001);
    let mut jit = cfjit::Jit::new();
    for (name, enc) in branch_templates() {
        for case in 0..300 {
            let word = enc(&mut r);
            assert!(cfjit::emits_natively(word), "{name} ({word:08X}) is not emitted natively");
            // A random non-branch slot that may overwrite the compared registers.
            let mut slot = random_word(&mut r);
            while vr4300::decode(slot).is_branch() {
                slot = random_word(&mut r);
            }
            let mut prog = vec![0, 0, 0, 0, word, slot];
            prog.extend(std::iter::repeat_n(0, 70));
            let mut regs = r.regs();
            regs[25] = (PROG as i32 as i64 as u64) + 4 * (r.next() % 20);
            if r.next() % 3 == 0 {
                let (a, b) = ((word >> 21) & 31, (word >> 16) & 31);
                regs[b as usize] = regs[a as usize]; // make equality branches go both ways
            }
            same_in_both_with(&mut jit, &prog, &regs, 3, &format!("{name} case {case}"));
        }
    }
}

#[test]
fn delay_slot_sees_old_branch_operands() {
    // t0 = 1, t1 = 1; beq t0,t1,+4 ; slot: addiu t0,t0,1 (changes t0) -> still taken
    let prog = [0x2408_0001, 0x2409_0001, 0x1109_0004, 0x2508_0001, 0, 0, 0, 0, 0x240A_0007, 0];
    let mut jit = cfjit::Jit::new();
    same_in_both_with(&mut jit, &prog, &[0; 32], 3, "slot overwrites operand");
}

#[test]
fn mixed_native_and_helper_instructions_keep_exact_time() {
    // addiu ; mfc0 t1,Count (helper, reads time) ; addiu ; mult (helper) ; addiu
    let prog = [0x2408_0001, 0x4009_4800, 0x2508_0001, 0x0109_0018, 0x2508_0001, 0, 0, 0];
    let mut jit = cfjit::Jit::new();
    same_in_both_with(&mut jit, &prog, &[0; 32], 2, "count read mid-block");
}

#[test]
fn cop0_status_and_epc_moves_match_the_interpreter() {
    let mut r = Rng(0xC0F0_0000_5747_5500);
    let mut jit = cfjit::Jit::new();
    for case in 0..500 {
        let rt = 1 + (r.next() % 31) as u32;
        let word = match case % 3 {
            0 => 0x4000_6000 | (rt << 16), // mfc0 rt, Status
            1 => 0x4000_7000 | (rt << 16), // mfc0 rt, EPC
            _ => 0x4080_6000 | (rt << 16), // mtc0 rt, Status
        };
        assert!(cfjit::emits_natively(word), "{word:08X}");
        let mut prog = vec![word, 0x2508_0001];
        prog.extend(std::iter::repeat_n(0, 70));
        let mut regs = r.regs();
        regs[rt as usize] &= !0x7; // keep EXL/ERL/IE clear: no interrupt mid-test
        same_in_both_with(&mut jit, &prog, &regs, 2, &format!("cop0 case {case}"));
    }
}

#[test]
fn multiply_and_divide_match_the_interpreter() {
    let mut r = Rng(0xD1F1_DE00_0000_0001);
    let mut jit = cfjit::Jit::new();
    for (name, funct) in [("mult", 0x18u32), ("multu", 0x19), ("div", 0x1A), ("divu", 0x1B)] {
        for case in 0..600 {
            let (rs, rt) = (1 + (r.next() % 31) as u32, 1 + (r.next() % 31) as u32);
            let word = (rs << 21) | (rt << 16) | funct;
            assert!(cfjit::emits_natively(word), "{name} is not emitted natively");
            // mflo/mfhi after, so the results land in registers too.
            let mut prog = vec![word, 0x0000_4012, 0x0000_4810];
            prog.extend(std::iter::repeat_n(0, 70));
            let mut regs = r.regs();
            match case % 6 {
                0 => regs[rt as usize] = 0,                                         // divide by zero
                1 => {
                    regs[rs as usize] = 0xFFFF_FFFF_8000_0000;                      // MIN / -1
                    regs[rt as usize] = u64::MAX;
                }
                _ => {}
            }
            same_in_both_with(&mut jit, &prog, &regs, 2, &format!("{name} case {case}"));
        }
    }
}

#[test]
fn cache_is_a_native_no_op() {
    let word = 0xBE08_0010; // cache 8, 16(s0)
    assert!(cfjit::emits_natively(word));
    let mut prog = vec![word, 0x2508_0001];
    prog.extend(std::iter::repeat_n(0, 70));
    same_in_both(&prog, &Rng(7).regs(), 2, "cache");
}
