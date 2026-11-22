//! Changes to the game itself, made the way a cheat device makes them: by
//! writing values into its memory before each frame. They change the game's
//! state, so (for online play) both machines must agree on them.

/// The "have" flag of each secret fighter, in the game's own unlock table:
/// High Five, Earthworm Jim, Sumo Santa and Boogerman. Set, they are picked
/// at character select by putting the cursor on a "?" box and pressing R.
pub const UNLOCK_ALL: [(u32, u16); 4] = [(0x0AA0BE, 1), (0x0AA0E2, 1), (0x0AA106, 1), (0x0AA12A, 1)];

/// Writes each (RDRAM address, big-endian 16-bit value).
pub fn apply(rdram: &mut [u8], pokes: &[(u32, u16)]) {
    for &(a, v) in pokes {
        let a = a as usize;
        if a + 1 < rdram.len() {
            rdram[a..a + 2].copy_from_slice(&v.to_be_bytes());
        }
    }
}
