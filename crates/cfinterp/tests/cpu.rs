mod common;
use common::*;

#[test]
fn addiu_wraps_at_32_bits() {
    let (c, _) = run(&[lui(T0, 0x8000), addiu(T0, T0, -1)], 2);
    assert_eq!(c.gpr[8], 0x0000_0000_7FFF_FFFF);
}

#[test]
fn lui_sign_extends() {
    let (c, _) = run(&[lui(T0, 0x8000)], 1);
    assert_eq!(c.gpr[8], 0xFFFF_FFFF_8000_0000);
}

#[test]
fn zero_register_stays_zero() {
    let (c, _) = run(&[addiu(0, 0, 5)], 1);
    assert_eq!(c.gpr[0], 0);
}

#[test]
fn delay_slot_runs() {
    // beq $0,$0,+2 ; addiu t1,1 (slot) ; addiu t2,2 (skipped) ; addiu t3,3
    let (c, _) = run(&[i(0x04, 0, 0, 2), addiu(T1, 0, 1), addiu(T2, 0, 2), addiu(T3, 0, 3)], 3);
    assert_eq!((c.gpr[9], c.gpr[10], c.gpr[11]), (1, 0, 3));
}

#[test]
fn likely_not_taken_skips_slot() {
    // addiu at,1 ; beql $0,$at,+2 ; addiu t1,1 (slot, nullified) ; addiu t2,2
    let (c, _) = run(&[addiu(AT, 0, 1), i(0x14, 0, AT, 2), addiu(T1, 0, 1), addiu(T2, 0, 2)], 3);
    assert_eq!((c.gpr[9], c.gpr[10]), (0, 2));
}

#[test]
fn jal_links_past_the_delay_slot() {
    let (c, _) = run(&[0x0C00_0010, NOP], 2);
    assert_eq!(c.gpr[31], 0xFFFF_FFFF_8000_0008);
    assert_eq!(c.pc(), 0xFFFF_FFFF_8000_0040);
}

#[test]
fn dsll32_and_daddu() {
    let (c, _) = run(&[addiu(T0, 0, 1), r(0, T0, T0, 0, 0x3C), r(T0, T0, T1, 0, 0x2D)], 3);
    assert_eq!(c.gpr[9], 0x2_0000_0000);
}

#[test]
fn lwl_lwr_unaligned() {
    let mut words = vec![lui(T1, 0x8000), i(0x22, T1, T0, 0x101), i(0x26, T1, T0, 0x104)];
    words.resize(0x40, 0);
    words.push(0x1122_3344); // pa 0x100
    words.push(0x5566_7788); // pa 0x104
    let (c, _) = run(&words, 3);
    assert_eq!(c.gpr[8], 0x2233_4455);
}

#[test]
fn swl_swr_unaligned() {
    // t0 = 0xAABBCCDD; swl at 0x101, swr at 0x104
    let mut words = vec![
        lui(T1, 0x8000),
        lui(T0, 0xAABB),
        ori(T0, T0, 0xCCDD),
        i(0x2A, T1, T0, 0x101),
        i(0x2E, T1, T0, 0x104),
    ];
    words.resize(0x40, 0);
    words.push(0x1122_3344);
    words.push(0x5566_7788);
    let (_, b) = run(&words, 5);
    assert_eq!(b.word(0x100), 0x11AA_BBCC);
    assert_eq!(b.word(0x104), 0xDD66_7788);
}

#[test]
fn mult_and_div() {
    let (c, _) = run(&[addiu(T0, 0, -6), addiu(T1, 0, 4), r(T0, T1, 0, 0, 0x18)], 3);
    assert_eq!(c.lo as i64, -24);
    assert_eq!(c.hi as i64, -1);
    let (c, _) = run(&[addiu(T0, 0, -6), addiu(T1, 0, 4), r(T0, T1, 0, 0, 0x1A)], 3);
    assert_eq!((c.lo as i64, c.hi as i64), (-1, -2));
}

#[test]
fn div_by_zero_gives_vr4300_results() {
    let (c, _) = run(&[addiu(T0, 0, 7), r(T0, 0, 0, 0, 0x1A)], 2);
    assert_eq!((c.lo as i64, c.hi as i64), (-1, 7));
    let (c, _) = run(&[addiu(T0, 0, -7), r(T0, 0, 0, 0, 0x1A)], 2);
    assert_eq!((c.lo as i64, c.hi as i64), (1, -7));
}

#[test]
fn syscall_vectors_and_sets_epc() {
    let mut w = vec![NOP; 4];
    w.push(SYSCALL); // 0x80000010
    let (c, _) = run(&w, 5);
    assert_eq!(c.pc(), 0xFFFF_FFFF_8000_0180);
    assert_eq!(c.cop0.epc, 0xFFFF_FFFF_8000_0010);
    assert_eq!(c.cop0.exc_code(), 8);
    assert!(c.cop0.status & 2 != 0, "EXL");
}

#[test]
fn exception_in_delay_slot_sets_bd() {
    let (c, _) = run(&[0x0800_0010, SYSCALL], 2);
    assert_eq!(c.cop0.epc, 0xFFFF_FFFF_8000_0000);
    assert!(c.cop0.cause & 0x8000_0000 != 0, "BD");
}

#[test]
fn eret_returns_and_clears_exl() {
    let mut bus = TestBus::new();
    bus.put(0, &[SYSCALL]);
    bus.put(0x180, &[ERET]);
    let mut cpu = cpu_at_reset();
    cpu.step(&mut bus); // syscall
    assert!(cpu.cop0.status & 2 != 0);
    cpu.cop0.epc = 0xFFFF_FFFF_8000_0004;
    cpu.step(&mut bus); // eret
    assert_eq!(cpu.pc(), 0xFFFF_FFFF_8000_0004);
    assert!(cpu.cop0.status & 2 == 0);
}

#[test]
fn count_compare_raises_ip7_interrupt() {
    let mut bus = TestBus::new();
    let mut cpu = cpu_at_reset();
    cpu.cop0.status = 0x8001; // IM7 + IE
    cpu.cop0.compare = 10;
    for _ in 0..20 {
        cpu.step(&mut bus);
    }
    assert_ne!(cpu.pc(), 0xFFFF_FFFF_8000_0180);
    cpu.step(&mut bus);
    assert_eq!(cpu.pc(), 0xFFFF_FFFF_8000_0180);
    assert_eq!(cpu.cop0.exc_code(), 0);
}

#[test]
fn bus_interrupt_is_ip2() {
    let mut bus = TestBus::new();
    bus.irq = true;
    let mut cpu = cpu_at_reset();
    cpu.cop0.status = 0x0401; // IM2 + IE
    cpu.step(&mut bus);
    assert_eq!(cpu.pc(), 0xFFFF_FFFF_8000_0180);
    assert!(cpu.cop0.cause & 0x400 != 0);
}

#[test]
fn unknown_op_is_reserved_instruction() {
    let (c, _) = run(&[0x7C00_0000], 1);
    assert_eq!(c.cop0.exc_code(), 10);
    assert_eq!(c.unimplemented, 1);
}

#[test]
fn misaligned_load_is_address_error() {
    let (c, _) = run(&[lui(T1, 0x8000), i(0x23, T1, T0, 2)], 2);
    assert_eq!(c.cop0.exc_code(), 4);
    assert_eq!(c.cop0.bad_vaddr, 0xFFFF_FFFF_8000_0002);
}

#[test]
fn add_overflow_traps() {
    let (c, _) = run(&[lui(T0, 0x7FFF), ori(T0, T0, 0xFFFF), i(0x08, T0, T1, 1)], 3);
    assert_eq!(c.cop0.exc_code(), 12);
    assert_eq!(c.gpr[9], 0);
}

#[test]
fn tlb_maps_kuseg() {
    let mut bus = TestBus::new();
    // tlbwi ; sw t0, 0($zero)
    bus.put(0, &[0x4200_0002, i(0x2B, 0, T0, 0)]);
    let mut cpu = cpu_at_reset();
    cpu.gpr[8] = 0x1234_5678;
    cpu.cop0.index = 0;
    cpu.cop0.page_mask = 0;
    cpu.cop0.entry_hi = 0;
    cpu.cop0.entry_lo0 = (0x40 << 6) | 0b111; // pfn 0x40, D V G
    cpu.cop0.entry_lo1 = 0b001; // G
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!(bus.word(0x4_0000), 0x1234_5678);
}

fn block_cpu() -> cfinterp::Cpu {
    let mut c = cpu_at_reset();
    c.block_irq = true;
    c
}

#[test]
fn interrupt_waits_for_the_block_boundary() {
    // nop, nop, nop, beq $0,$0,+4 (to 0x80000020), slot nop; target: nops.
    let mut bus = TestBus::new();
    bus.put(0, &[NOP, NOP, NOP, i(0x04, 0, 0, 4), NOP]);
    let mut cpu = block_cpu();
    cpu.cop0.status = 0x0401; // IM2 + IE
    cpu.step(&mut bus); // instruction 1
    bus.irq = true; // raised while the block runs
    for _ in 0..4 {
        cpu.step(&mut bus); // instructions 2..4 and the delay slot
        assert_ne!(cpu.pc(), 0xFFFF_FFFF_8000_0180, "no instruction of the block is interrupted");
    }
    assert_eq!(cpu.block_pos, 0, "the delay slot ended the block");
    cpu.step(&mut bus);
    assert_eq!(cpu.pc(), 0xFFFF_FFFF_8000_0180);
    assert_eq!(cpu.cop0.epc, 0xFFFF_FFFF_8000_0020, "EPC is the branch target, a block start");
}

#[test]
fn block_ends_at_64_instructions() {
    let mut bus = TestBus::new();
    let mut cpu = block_cpu();
    for k in 1..64 {
        cpu.step(&mut bus);
        assert_eq!(cpu.block_pos, k);
    }
    cpu.step(&mut bus);
    assert_eq!(cpu.block_pos, 0);
}

#[test]
fn branch_at_the_cap_keeps_its_delay_slot_in_the_block() {
    let mut words = vec![NOP; 63];
    words.push(i(0x04, 0, 0, 4)); // instruction 64 is a branch
    let mut bus = TestBus::new();
    bus.put(0, &words);
    let mut cpu = block_cpu();
    for _ in 0..64 {
        cpu.step(&mut bus);
    }
    assert_ne!(cpu.block_pos, 0, "the slot still belongs to this block");
    cpu.step(&mut bus);
    assert_eq!(cpu.block_pos, 0);
}

#[test]
fn syscall_ends_a_block_and_the_handler_starts_one() {
    let mut bus = TestBus::new();
    bus.put(0, &[NOP, SYSCALL]);
    let mut cpu = block_cpu();
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!(cpu.block_pos, 0);
    assert_eq!(cpu.pc(), 0xFFFF_FFFF_8000_0180);
}

#[test]
fn likely_branch_not_taken_ends_the_block() {
    let mut bus = TestBus::new();
    bus.put(0, &[addiu(AT, 0, 1), i(0x14, 0, AT, 2), NOP, NOP]);
    let mut cpu = block_cpu();
    cpu.step(&mut bus);
    cpu.step(&mut bus); // beql not taken: the slot is skipped
    assert_eq!(cpu.block_pos, 0);
    assert_eq!(cpu.pc(), 0xFFFF_FFFF_8000_000C);
}

/// A small deterministic generator for random instruction tests.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[(self.next() % xs.len() as u64) as usize]
    }
}

/// A random instruction from the integer, load/store, branch and COP1 move
/// families, with random registers (load/store bases point into RAM).
fn random_word(r: &mut Rng) -> u32 {
    let reg = |r: &mut Rng| (r.next() % 32) as u32;
    let imm = |r: &mut Rng| (r.next() as u16) as u32;
    let special = [
        0x00, 0x02, 0x03, 0x04, 0x06, 0x07, 0x10, 0x12, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26,
        0x27, 0x2A, 0x2B, 0x2C, 0x2D, 0x2E, 0x2F, 0x38, 0x3A, 0x3B, 0x3C, 0x3E, 0x3F, 0x14, 0x16, 0x17,
    ];
    match r.next() % 6 {
        0 => (reg(r) << 21) | (reg(r) << 16) | (reg(r) << 11) | (((r.next() % 32) as u32) << 6) | r.pick(&special),
        1 => (r.pick(&[0x08u32, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x18, 0x19]) << 26) | (reg(r) << 21) | (reg(r) << 16) | imm(r),
        2 => {
            (r.pick(&[0x20u32, 0x21, 0x23, 0x24, 0x25, 0x27, 0x37, 0x28, 0x29, 0x2B, 0x3F, 0x22, 0x26, 0x2A, 0x2E]) << 26)
                | (16 << 21)
                | (reg(r) << 16)
                | (imm(r) & 0x0FFF)
        }
        3 => (r.pick(&[0x04u32, 0x05, 0x06, 0x07, 0x14, 0x15]) << 26) | (reg(r) << 21) | (reg(r) << 16) | (imm(r) & 0x00FF),
        4 => (0x01 << 26) | (reg(r) << 21) | (r.pick(&[0u32, 1, 2, 3, 0x10, 0x11]) << 16) | (imm(r) & 0x00FF),
        _ => r.pick(&[0x4400_0000u32, 0x4480_0000]) | (reg(r) << 16) | ((r.next() % 32) as u32) << 11,
    }
}

#[test]
fn exec_one_matches_step() {
    let mut r = Rng(0x1234_5678_9ABC_DEF1);
    for case in 0..3000 {
        let word = random_word(&mut r);
        let mut bus = TestBus::new();
        bus.put(0x100, &[word]);
        let mut a = cpu_at_reset();
        a.set_pc(0xFFFF_FFFF_8000_0100);
        for g in 1..32 {
            a.gpr[g] = r.next();
        }
        a.gpr[16] = 0xFFFF_FFFF_8001_0000; // load/store base: RAM
        let mut b = a.clone();
        let mut bus_b = TestBus::new();
        bus_b.put(0x100, &[word]);
        a.step(&mut bus);
        let _ = b.exec_one(&mut bus_b, 0xFFFF_FFFF_8000_0100, word, false);
        assert_eq!(a.state_bytes(), b.state_bytes(), "case {case}: word {word:08X} ({})", vr4300::disasm(0x8000_0100, word));
        assert_eq!(bus.ram, bus_b.ram, "case {case}: memory, word {word:08X}");
    }
}

#[test]
fn advance_matches_stepping_a_self_loop() {
    // A nop, then `j .` (to 0x80000004) with a nop slot: whole iterations of
    // the loop only move time on. Starts are at the loop top, with odd and
    // even cycle counts.
    for (start, n) in [(1u64, 1000u64), (3, 64), (9, 2), (1, 2), (5, 4_000_000)] {
        let mut bus = TestBus::new();
        bus.put(0, &[NOP, 0x0800_0001, NOP]);
        let mut a = cpu_at_reset();
        a.cop0.wired = 5;
        a.cop0.compare = 0xFFFF_0000;
        for _ in 0..start {
            a.step(&mut bus);
        }
        let mut b = a.clone();
        for _ in 0..n {
            a.step(&mut bus);
        }
        b.advance(n);
        assert_eq!(a.cycles, b.cycles, "start {start} n {n}");
        assert_eq!(a.cop0.count, b.cop0.count, "count, start {start} n {n}");
        assert_eq!(a.cop0.random, b.cop0.random, "random, start {start} n {n}");
        assert_eq!(a.pc(), b.pc());
    }
}

#[test]
fn cycles_until_compare_counts_to_the_ip7_tick() {
    let mut bus = TestBus::new();
    bus.put(0, &[0x0800_0000, NOP]);
    for start in [0u64, 1] {
        let mut c = cpu_at_reset();
        c.cop0.compare = 10;
        for _ in 0..start {
            c.step(&mut bus);
        }
        let k = c.cycles_until_compare();
        for _ in 0..k - 1 {
            c.step(&mut bus);
        }
        assert_eq!(c.cop0.cause & (1 << 15), 0, "not yet, start {start}");
        c.step(&mut bus);
        assert_ne!(c.cop0.cause & (1 << 15), 0, "now, start {start}");
    }
}

#[test]
fn tlb_miss_goes_to_refill_vector() {
    let (c, _) = run(&[i(0x23, 0, T0, 0x10)], 1); // lw t0, 0x10($zero): kuseg, no entry
    assert_eq!(c.pc(), 0xFFFF_FFFF_8000_0000);
    assert_eq!(c.cop0.exc_code(), 2);
}
