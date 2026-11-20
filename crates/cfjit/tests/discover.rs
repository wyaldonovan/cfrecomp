use cfjit::discover;

const BASE: u32 = 0x8010_0000;
const NOP: u32 = 0;

/// RDRAM with `words` at BASE.
fn ram(words: &[(u32, u32)]) -> Vec<u8> {
    let mut r = vec![0u8; 0x40_0000];
    for (a, w) in words {
        let pa = (a & 0x1FFF_FFFF) as usize;
        r[pa..pa + 4].copy_from_slice(&w.to_be_bytes());
    }
    r
}

fn jal(t: u32) -> u32 {
    0x0C00_0000 | ((t & 0x0FFF_FFFF) >> 2)
}
const JR_RA: u32 = 0x03E0_0008;
const SEG: (u32, u32) = (BASE, BASE + 0x1_0000);

#[test]
fn discovery_follows_calls_and_returns() {
    // BASE: jal F ; nop ; addiu t0,t0,1 ; jr ra ; nop        F: addiu t1,t1,1 ; jr ra ; nop
    let f = BASE + 0x100;
    let r = ram(&[
        (BASE, jal(f)),
        (BASE + 4, NOP),
        (BASE + 8, 0x2508_0001),
        (BASE + 12, JR_RA),
        (BASE + 16, NOP),
        (f, 0x2529_0001),
        (f + 4, JR_RA),
        (f + 8, NOP),
    ]);
    let starts = discover(&r, &[BASE], SEG);
    for want in [BASE, f, BASE + 8] {
        assert!(starts.contains(&want), "{want:08X} missing from {starts:08X?}");
    }
}

#[test]
fn discovery_follows_both_sides_of_a_branch() {
    // beq t0,t1,+3 ; nop ; addiu ; addiu ; target: jr ra ; nop
    let r = ram(&[(BASE, 0x1109_0003), (BASE + 4, NOP), (BASE + 8, 0x2508_0001), (BASE + 12, 0x2508_0001), (BASE + 16, JR_RA)]);
    let starts = discover(&r, &[BASE], SEG);
    assert!(starts.contains(&(BASE + 8)), "fall-through");
    assert!(starts.contains(&(BASE + 16)), "target");
}

#[test]
fn discovery_reads_a_jump_table() {
    // lui at,hi(T) ; addu at,at,t6 ; lw t6,lo(T)(at) ; jr t6 ; nop
    let t = BASE + 0x800;
    let (hi, lo) = ((t.wrapping_add(0x8000) >> 16) as u16, t as u16);
    let cases = [BASE + 0x40, BASE + 0x60, BASE + 0x80];
    let mut words = vec![
        (BASE, 0x3C01_0000 | hi as u32),
        (BASE + 4, 0x002E_0821),
        (BASE + 8, 0x8C2E_0000 | lo as u32),
        (BASE + 12, 0x01C0_0008),
        (BASE + 16, NOP),
        (t, cases[0]),
        (t + 4, cases[1]),
        (t + 8, cases[2]),
        (t + 12, 0), // not a code address: the table ends
    ];
    for c in cases {
        words.push((c, JR_RA));
    }
    let starts = discover(&ram(&words), &[BASE], SEG);
    for c in cases {
        assert!(starts.contains(&c), "case {c:08X} missing");
    }
}

#[test]
fn discovery_finds_functions_by_pointer() {
    // A data word holds a pointer to a function that starts addiu sp,sp,-24.
    let f = BASE + 0x200;
    let r = ram(&[(BASE, JR_RA), (BASE + 4, NOP), (BASE + 0x900, f), (f, 0x27BD_FFE8), (f + 4, JR_RA), (f + 8, NOP)]);
    let starts = discover(&r, &[BASE], SEG);
    assert!(starts.contains(&f), "function behind a pointer");
}

#[test]
fn discovery_stops_at_data() {
    // addiu ; then an invalid word: nothing after it is followed.
    let r = ram(&[(BASE, 0x2508_0001), (BASE + 4, 0x7C00_0000), (BASE + 8, 0x2508_0001)]);
    let starts = discover(&r, &[BASE], SEG);
    assert_eq!(starts, vec![BASE]);
}
