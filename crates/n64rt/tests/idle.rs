use n64rt::idle::{analyze, IdleCache};

const NOP: u32 = 0;
// A synthetic wait of the same shape as the game's frame wait (our own
// registers and offsets; nothing copied from the game):
//   lw t1,0(a3); bne t2,t1,out; nop; lw t3,0x40(t4); lw t1,4(a3); beq t3,t1,top; nop
const WAIT: [u32; 7] = [0x8CE9_0000, 0x1549_0005, NOP, 0x8D8B_0040, 0x8CE9_0004, 0x1169_FFFA, NOP];

#[test]
fn a_frame_wait_is_idle() {
    let l = analyze(0x8001_0000, &WAIT).expect("idle");
    assert_eq!(l.len, 7);
    assert_eq!(l.loads.len(), 3);
}

#[test]
fn jump_to_self_is_idle() {
    let l = analyze(0x8000_0670, &[0x0800_019C, NOP]).expect("idle");
    assert_eq!(l.len, 2);
    assert!(l.loads.is_empty());
}

#[test]
fn not_a_loop_when_the_last_branch_goes_elsewhere() {
    // The same words seen from a different top: the beq does not come back
    // here, so this is not a loop (a jr ra into a caller looks like this).
    assert!(analyze(0x8001_0004, &WAIT[1..]).is_none());
    assert!(analyze(0x8000_0670, &[0x0800_01A0, NOP]).is_none());
}

#[test]
fn not_a_loop_when_the_word_before_the_slot_is_not_a_branch() {
    // lw v0,0(a1) ; nop  (we got here some other way, e.g. a return)
    assert!(analyze(0x8000_1000, &[0x8CA2_0000, NOP]).is_none());
}

#[test]
fn branch_into_the_body_is_not_idle() {
    // lw v0,0(a1) ; beq v0,zero,+1 (lands inside) ; nop ; lw v1,0(a1) ; beq v1,zero,top ; nop
    let words = [0x8CA2_0000, 0x1040_0001, NOP, 0x8CA3_0000, 0x1060_FFFB, NOP];
    assert!(analyze(0x8000_2000, &words).is_none());
}

#[test]
fn countdown_delay_loop_is_not_idle() {
    // addiu t0,t0,-1 ; bnez t0,top ; nop  — its state changes every pass.
    assert!(analyze(0x8000_3000, &[0x2508_FFFF, 0x1500_FFFE, NOP]).is_none());
}

#[test]
fn loop_that_stores_is_not_idle() {
    // sw zero,0(a0) ; lw v0,0(a1) ; beq v0,zero,top ; nop
    assert!(analyze(0x8000_4000, &[0xAC80_0000, 0x8CA2_0000, 0x1040_FFFD, NOP]).is_none());
}

#[test]
fn loop_whose_load_base_changes_is_not_idle() {
    // lw a1,0(a1) ; bnez a1,top ; nop  — walks a list.
    assert!(analyze(0x8000_5000, &[0x8CA5_0000, 0x14A0_FFFE, NOP]).is_none());
}

#[test]
fn branch_likely_is_not_idle() {
    // lw v0,0(a1) ; beql v0,zero,top ; nop
    assert!(analyze(0x8000_6000, &[0x8CA2_0000, 0x5040_FFFE, NOP]).is_none());
}

#[test]
fn cache_reanalyses_when_the_code_at_an_address_changes() {
    let mut c = IdleCache::default();
    // lw t0,8(a2) ; beq t0,zero,top ; nop  - idle
    assert!(c.get(0x8000_1000, 0x8000_1008, &[0x8CC8_0008, 0x1100_FFFE, NOP]).is_some());
    // Same place, new code (an overlay): addiu t0,t0,-1 ; bnez t0,top ; nop
    assert!(c.get(0x8000_1000, 0x8000_1008, &[0x2508_FFFF, 0x1500_FFFE, NOP]).is_none());
    // And back.
    assert!(c.get(0x8000_1000, 0x8000_1008, &[0x8CC8_0008, 0x1100_FFFE, NOP]).is_some());
}

/// A loop at the very top of the address space (TLB-mapped kseg3): the
/// loop's end address wrapped past 2^32, which panicked in a debug build.
/// The analysis must say what it says anywhere else.
#[test]
fn loop_at_the_top_of_the_address_space() {
    let words = [0x8CC8_0008, 0x1100_FFFE, NOP];
    let low = analyze(0x8000_1000, &words);
    assert!(low.is_some());
    for top in [0xFFFF_FFF4, 0xFFFF_FFF8, 0xFFFF_FFFC] {
        assert_eq!(analyze(top, &words), low, "{top:08X}");
    }
}
