//! Boot: leaves the machine as the CIC-6102 boot code (IPL3) leaves it,
//! without running Nintendo's boot code.

use crate::bus::N64Bus;
use cfinterp::Cpu;
use n64rom::{Cic, Rom};
use std::fmt;

#[derive(Debug)]
pub enum BootError {
    UnsupportedCic(u32),
    /// The header's entry point is not where the boot code could copy the game.
    BadEntry(u32),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BootError::UnsupportedCic(crc) => write!(
                f,
                "this ROM's boot code (CRC {crc:08X}) is not the CIC-6102 one of Clay Fighter: Sculptor's Cut (USA), code NC2E: a different game or a bad dump"
            ),
            BootError::BadEntry(e) => write!(
                f,
                "this ROM's entry point ({e:08X}) is invalid, a bad dump? Expected Clay Fighter: Sculptor's Cut (USA), code NC2E"
            ),
        }
    }
}

impl std::error::Error for BootError {}

fn sext(v: u32) -> u64 {
    v as i32 as i64 as u64
}

/// Sets up `cpu` and `bus` as IPL3 leaves them, ready to run at the entry point.
pub fn boot(rom: &Rom, cpu: &mut Cpu, bus: &mut N64Bus) -> Result<(), BootError> {
    if let Cic::Other(crc) = rom.cic() {
        return Err(BootError::UnsupportedCic(crc));
    }
    let bytes = rom.bytes();
    let entry = rom.header().entry;

    // IPL3 copies 1 MB of the game from ROM 0x1000 to its entry point.
    let dst = (entry & 0x1FFF_FFFF) as usize;
    if !(0x8000_0000..0xC000_0000).contains(&entry) || dst + 0x10_0000 > crate::bus::RDRAM_SIZE {
        return Err(BootError::BadEntry(entry));
    }
    let end = bytes.len().min(0x10_1000);
    bus.rdram[dst..dst + (end - 0x1000)].copy_from_slice(&bytes[0x1000..end]);
    // The ROM header and boot code stay in DMEM.
    bus.dmem.copy_from_slice(&bytes[0..0x1000]);

    let put = |bus: &mut N64Bus, a: usize, v: u32| bus.rdram[a..a + 4].copy_from_slice(&v.to_be_bytes());
    put(bus, 0x300, 1); // osTvType: NTSC
    put(bus, 0x304, 0); // osRomType: cartridge
    put(bus, 0x308, 0xB000_0000); // osRomBase
    put(bus, 0x30C, 0); // osResetType: cold
    put(bus, 0x310, 0x0000_003F); // osCicId seed (6102)
    put(bus, 0x314, 0); // osVersion
    put(bus, 0x318, 0x0040_0000); // osMemSize: 4 MB

    cpu.gpr[11] = sext(0xA400_0040); // t3
    cpu.gpr[19] = 0; // s3: cartridge
    cpu.gpr[20] = 1; // s4: NTSC
    cpu.gpr[21] = 0; // s5: cold reset
    cpu.gpr[22] = 0x3F; // s6: 6102 seed
    cpu.gpr[23] = 0; // s7
    cpu.gpr[29] = sext(0xA400_1FF0); // sp
    cpu.gpr[31] = sext(0xA400_1550); // ra, back into IPL3
    cpu.cop0.status = 0x3400_0000;
    cpu.cop0.config = 0x0006_E463;
    cpu.set_pc(sext(entry));
    Ok(())
}
