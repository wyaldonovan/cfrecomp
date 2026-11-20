//! RSP tasks: which microcode a task runs, and handing it to the Rust
//! replacement. We ship the microcode ID texts we look for, never its code.

use n64types::{OsTask, Ucode};

const KNOWN: [(&[u8], Ucode); 4] = [
    (b"F3DEX.NoN     1.21", Ucode::F3dex121),
    (b"F3DLX.NoN     1.21", Ucode::F3dlx121Non),
    (b"F3DLX.Rej     1.21", Ucode::F3dlx121Rej),
    (b"F3DLP.Rej     1.21", Ucode::F3dlp121Rej),
];

const ID_PREFIX: &[u8] = b"RSP Gfx ucode ";

/// Identifies a task's microcode: audio by task kind, graphics by the ID
/// text inside its ucode data.
pub fn identify(rdram: &[u8], task: &OsTask) -> Ucode {
    if task.kind == 2 {
        return Ucode::Audio;
    }
    let start = (task.ucode_data & 0x7F_FFFF) as usize;
    let len = (task.ucode_data_size as usize).clamp(0, 0x1000);
    let end = (start + len).min(rdram.len());
    let data = &rdram[start.min(end)..end];
    let Some(at) = data.windows(ID_PREFIX.len()).position(|w| w == ID_PREFIX) else {
        return Ucode::Unknown([0; 32]);
    };
    let rest = &data[at + ID_PREFIX.len()..];
    for (text, u) in KNOWN {
        if rest.starts_with(text) {
            return u;
        }
    }
    let mut id = [0u8; 32];
    let n = rest.len().min(32);
    id[..n].copy_from_slice(&rest[..n]);
    Ucode::Unknown(id)
}
