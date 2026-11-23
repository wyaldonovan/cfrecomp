//! Join codes: the host's addresses and the session key, typed or pasted by
//! the joiner.
//!
//! A code is 17 bytes: public IPv4 (4) and port (2), LAN IPv4 (4) and port
//! (2), session key (4), and a CRC-8 check (1), all big-endian. The bytes are
//! written in Crockford base32 (28 characters, upper case) in groups of four
//! joined by `-`, for example `ABCD-EFGH-...`.

use std::fmt;
use std::net::{Ipv4Addr, SocketAddrV4};

/// Everything the joiner needs to reach the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JoinCode {
    /// The host's address as the internet sees it (from STUN or UPnP).
    pub public: SocketAddrV4,
    /// The host's address on its own network, for players on the same LAN.
    pub lan: SocketAddrV4,
    /// A random number that proves the joiner was given this code.
    pub key: u32,
}

/// Why a typed code could not be read. `Display` gives a sentence for the
/// player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeError {
    /// Fewer characters than a code has.
    Incomplete,
    /// More characters than a code has.
    TooLong,
    /// A character that never appears in a code.
    BadCharacter(char),
    /// The right length, but the check does not match.
    Typo,
}

impl fmt::Display for CodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodeError::Incomplete => f.write_str("That code is not complete"),
            CodeError::TooLong => f.write_str("That code is too long"),
            CodeError::BadCharacter(c) => {
                write!(f, "That code has a character codes never use: {c}")
            }
            CodeError::Typo => f.write_str("That code has a typo"),
        }
    }
}

impl std::error::Error for CodeError {}

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const BYTES: usize = 17;
/// 17 bytes = 136 bits, written as 28 five-bit symbols (140 bits, the last
/// four bits zero).
const SYMBOLS: usize = 28;

/// CRC-8, polynomial 0x07, initial value 0.
fn crc8(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn symbol_value(c: char) -> Option<u8> {
    let c = c.to_ascii_uppercase();
    let c = match c {
        'I' | 'L' => '1',
        'O' => '0',
        _ => c,
    };
    ALPHABET
        .iter()
        .position(|&a| a as char == c)
        .map(|p| p as u8)
}

impl JoinCode {
    /// The code as the player sees it: 28 characters in groups of four.
    pub fn encode(&self) -> String {
        let mut bytes = [0u8; BYTES];
        bytes[0..4].copy_from_slice(&self.public.ip().octets());
        bytes[4..6].copy_from_slice(&self.public.port().to_be_bytes());
        bytes[6..10].copy_from_slice(&self.lan.ip().octets());
        bytes[10..12].copy_from_slice(&self.lan.port().to_be_bytes());
        bytes[12..16].copy_from_slice(&self.key.to_be_bytes());
        bytes[16] = crc8(&bytes[..16]);

        let mut symbols = Vec::with_capacity(SYMBOLS);
        let mut acc: u32 = 0;
        let mut bits = 0;
        for &b in &bytes {
            acc = (acc << 8) | b as u32;
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                symbols.push(ALPHABET[((acc >> bits) & 31) as usize]);
            }
        }
        if bits > 0 {
            symbols.push(ALPHABET[((acc << (5 - bits)) & 31) as usize]);
        }
        debug_assert_eq!(symbols.len(), SYMBOLS);

        let mut out = String::with_capacity(SYMBOLS + SYMBOLS / 4);
        for (i, s) in symbols.iter().enumerate() {
            if i > 0 && i % 4 == 0 {
                out.push('-');
            }
            out.push(*s as char);
        }
        out
    }

    /// Reads a code typed or pasted by the player. Spaces, dashes and case
    /// do not matter; I and L read as 1, O as 0.
    pub fn decode(s: &str) -> Result<JoinCode, CodeError> {
        let mut values = Vec::with_capacity(SYMBOLS);
        for c in s.chars() {
            if c == '-' || c.is_whitespace() {
                continue;
            }
            let v = symbol_value(c).ok_or(CodeError::BadCharacter(c))?;
            values.push(v);
        }
        if values.len() < SYMBOLS {
            return Err(CodeError::Incomplete);
        }
        if values.len() > SYMBOLS {
            return Err(CodeError::TooLong);
        }

        let mut bytes = [0u8; BYTES];
        let mut n = 0;
        let mut acc: u32 = 0;
        let mut bits = 0;
        for &v in &values {
            acc = (acc << 5) | v as u32;
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                bytes[n] = (acc >> bits) as u8;
                n += 1;
            }
        }
        // The four leftover bits are padding and must be zero.
        if n != BYTES || acc & ((1 << bits) - 1) != 0 {
            return Err(CodeError::Typo);
        }
        if crc8(&bytes[..16]) != bytes[16] {
            return Err(CodeError::Typo);
        }

        let ip = |o: usize| Ipv4Addr::new(bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]);
        let port = |o: usize| u16::from_be_bytes([bytes[o], bytes[o + 1]]);
        Ok(JoinCode {
            public: SocketAddrV4::new(ip(0), port(4)),
            lan: SocketAddrV4::new(ip(6), port(10)),
            key: u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> JoinCode {
        JoinCode {
            public: "203.0.113.7:50123".parse().unwrap(),
            lan: "192.168.1.20:50123".parse().unwrap(),
            key: 0xDEAD_BEEF,
        }
    }

    #[test]
    fn round_trip() {
        let code = sample();
        let s = code.encode();
        assert_eq!(s.len(), 28 + 6, "{s}");
        assert!(s.chars().all(|c| c == '-' || ALPHABET.contains(&(c as u8))));
        assert_eq!(JoinCode::decode(&s), Ok(code));
    }

    #[test]
    fn round_trip_edges() {
        for key in [0, 1, u32::MAX, 0x8000_0001] {
            let code = JoinCode {
                public: SocketAddrV4::new(Ipv4Addr::new(255, 255, 255, 255), 65535),
                lan: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0),
                key,
            };
            assert_eq!(JoinCode::decode(&code.encode()), Ok(code));
        }
    }

    #[test]
    fn tolerant_input() {
        let code = sample();
        let s = code.encode();
        let messy: String = s
            .replace('-', " ")
            .to_lowercase()
            .replace('1', "l")
            .replace('0', "o");
        assert_eq!(JoinCode::decode(&format!("  {messy}\n")), Ok(code));
        let no_dashes: String = s.chars().filter(|&c| c != '-').collect();
        assert_eq!(JoinCode::decode(&no_dashes), Ok(code));
    }

    #[test]
    fn every_one_character_typo_is_rejected() {
        let s: Vec<char> = sample().encode().chars().filter(|&c| c != '-').collect();
        let mut tried = 0;
        for i in 0..s.len() {
            for &alt in ALPHABET.iter() {
                let alt = alt as char;
                if alt == s[i] {
                    continue;
                }
                let mut t = s.clone();
                t[i] = alt;
                let t: String = t.into_iter().collect();
                assert_eq!(
                    JoinCode::decode(&t),
                    Err(CodeError::Typo),
                    "pos {i} -> {alt}"
                );
                tried += 1;
            }
        }
        assert_eq!(tried, 28 * 31);
    }

    /// Random text and mutated codes, pasted by a stranger: decoding never
    /// panics, and whatever decodes encodes back to the same code.
    #[test]
    fn fuzz_pasted_codes() {
        let mut x = 0x0123_4567_89AB_CDEFu64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let good: Vec<char> = sample().encode().chars().collect();
        let odd = ['é', '中', '\u{0}', '\u{FFFF}', '-', ' ', '\n', 'O', 'l', 'U', '😀'];
        let mut decoded = 0;
        for _ in 0..100_000 {
            let s: String = match next() % 3 {
                0 => (0..next() % 60)
                    .map(|_| match next() % 3 {
                        0 => ALPHABET[(next() % 32) as usize] as char,
                        1 => odd[(next() % odd.len() as u64) as usize],
                        _ => char::from_u32((next() % 0x11_0000) as u32).unwrap_or('?'),
                    })
                    .collect(),
                1 => {
                    let mut c = good.clone();
                    for _ in 0..next() % 4 {
                        let at = (next() % c.len() as u64) as usize;
                        c[at] = ALPHABET[(next() % 32) as usize] as char;
                    }
                    c.into_iter().collect()
                }
                _ => String::from_utf8_lossy(&(0..next() % 80).map(|_| next() as u8).collect::<Vec<u8>>()).into_owned(),
            };
            if let Ok(code) = JoinCode::decode(&s) {
                decoded += 1;
                assert_eq!(JoinCode::decode(&code.encode()), Ok(code));
            }
        }
        assert!(decoded > 0);
    }

    #[test]
    fn wrong_length_and_bad_characters() {
        let s = sample().encode();
        assert_eq!(
            JoinCode::decode(&s[..s.len() - 1]),
            Err(CodeError::Incomplete)
        );
        assert_eq!(JoinCode::decode(""), Err(CodeError::Incomplete));
        assert_eq!(JoinCode::decode(&format!("{s}0")), Err(CodeError::TooLong));
        assert_eq!(
            JoinCode::decode(&s.replacen('-', "U", 1)),
            Err(CodeError::BadCharacter('U'))
        );
        assert_eq!(
            CodeError::Incomplete.to_string(),
            "That code is not complete"
        );
        assert_eq!(CodeError::Typo.to_string(), "That code has a typo");
    }
}
