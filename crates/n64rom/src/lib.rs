//! N64 ROM loading: byte order, header, boot chip, identity hash.
//!
//! The player supplies their own ROM. Nothing here contains ROM data.

use sha2::{Digest, Sha256};
use std::fmt;
use std::path::Path;

/// A cartridge image, held in big-endian (`.z64`) byte order.
pub struct Rom {
    bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub code: [u8; 4],
    pub entry: u32,
    pub release: u32,
}

/// The boot chip the cartridge was made for, found from its boot code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cic {
    Cic6102,
    /// Anything else: the CRC32 of bytes `0x40..0x1000`.
    Other(u32),
}

#[derive(Debug)]
pub enum RomError {
    Io(std::io::Error),
    TooSmall,
    UnknownByteOrder([u8; 4]),
    WrongGame { code: [u8; 4], name: String },
}

/// SHA-256 of the known good USA dump (big-endian). A hash, not ROM data.
const KNOWN_USA_SHA256: [u8; 32] = [
    0x9c, 0xce, 0xbc, 0x31, 0x7b, 0x7e, 0xe8, 0x92, 0xbe, 0x3b, 0xdc, 0x0d, 0x1c, 0x8a, 0xe4, 0x66, 0x87, 0x99, 0x59,
    0x08, 0xed, 0x51, 0xeb, 0xd5, 0x8d, 0x68, 0x55, 0xe5, 0xe2, 0x5a, 0xbd, 0x7f,
];

const EXPECTED: &str = "Clay Fighter: Sculptor's Cut (USA), code NC2E";
const CIC_6102_CRC: u32 = 0x90BB_6CB5;

impl fmt::Display for RomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RomError::Io(e) => write!(f, "could not read the ROM: {e}"),
            RomError::TooSmall => write!(f, "this file is too small to be an N64 ROM"),
            RomError::UnknownByteOrder(w) => write!(
                f,
                "this file does not look like an N64 ROM (it starts {:02X} {:02X} {:02X} {:02X}); expected {EXPECTED}",
                w[0], w[1], w[2], w[3]
            ),
            RomError::WrongGame { code, name } => write!(
                f,
                "this ROM is \"{}\" (code {}), not {EXPECTED}",
                name.trim(),
                String::from_utf8_lossy(code)
            ),
        }
    }
}

impl std::error::Error for RomError {}

impl From<std::io::Error> for RomError {
    fn from(e: std::io::Error) -> Self {
        RomError::Io(e)
    }
}

impl Rom {
    /// Accepts `.z64` (big-endian), `.v64` (byte-swapped) and `.n64`
    /// (word-swapped) images and stores them big-endian.
    pub fn from_bytes(mut bytes: Vec<u8>) -> Result<Rom, RomError> {
        if bytes.len() < 0x1000 {
            return Err(RomError::TooSmall);
        }
        let first = [bytes[0], bytes[1], bytes[2], bytes[3]];
        match first {
            [0x80, 0x37, 0x12, 0x40] => {}
            [0x37, 0x80, 0x40, 0x12] => {
                for c in bytes.chunks_exact_mut(2) {
                    c.swap(0, 1);
                }
            }
            [0x40, 0x12, 0x37, 0x80] => {
                for c in bytes.chunks_exact_mut(4) {
                    c.reverse();
                }
            }
            _ => return Err(RomError::UnknownByteOrder(first)),
        }
        Ok(Rom { bytes })
    }

    pub fn open(path: &Path) -> Result<Rom, RomError> {
        Rom::from_bytes(std::fs::read(path)?)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    fn be32(&self, at: usize) -> u32 {
        u32::from_be_bytes(self.bytes[at..at + 4].try_into().unwrap())
    }

    pub fn header(&self) -> Header {
        let name = self.bytes[0x20..0x34]
            .iter()
            .map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { ' ' })
            .collect::<String>()
            .trim_end()
            .to_string();
        Header {
            name,
            code: self.bytes[0x3B..0x3F].try_into().unwrap(),
            entry: self.be32(8),
            release: self.be32(12),
        }
    }

    pub fn cic(&self) -> Cic {
        match crc32(&self.bytes[0x40..0x1000]) {
            CIC_6102_CRC => Cic::Cic6102,
            other => Cic::Other(other),
        }
    }

    /// SHA-256 of the big-endian image: the same game in any byte order
    /// has the same identity.
    pub fn identity(&self) -> [u8; 32] {
        Sha256::digest(&self.bytes).into()
    }

    /// Whether this is the known good USA dump, byte for byte.
    pub fn is_known_good(&self) -> bool {
        self.identity() == KNOWN_USA_SHA256
    }

    pub fn check_clay_fighter(&self) -> Result<(), RomError> {
        let h = self.header();
        if &h.code == b"NC2E" {
            Ok(())
        } else {
            Err(RomError::WrongGame { code: h.code, name: h.name })
        }
    }
}

/// CRC-32 (IEEE, reflected), bitwise: only used once per ROM.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}
