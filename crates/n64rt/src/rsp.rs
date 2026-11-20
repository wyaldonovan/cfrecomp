//! RSP tasks: which microcode a task runs, and handing it to the Rust
//! replacement. We ship the microcode ID texts we look for, never its code.

use crate::bus::{Event, N64Bus};
use n64types::{OsTask, Ucode};
use rsp_gfx::DrawList;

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

/// The RSP replacements' state and what they produced this frame.
#[derive(Clone, Default)]
pub struct RspUnit {
    pub gfx: rsp_gfx::GfxState,
    pub audio: rsp_audio::AudioState,
    pub draws: Vec<DrawList>,
    pub gfx_tasks: u64,
    pub audio_tasks: u64,
    pub other_tasks: u64,
    /// Each distinct microcode the game ran, with the frame it first ran in.
    pub ucodes_seen: Vec<(Ucode, u64)>,
    /// The frame being run (for the log and `ucodes_seen`).
    pub frame: u64,
}

impl N64Bus {
    /// The game started the RSP: run the task in Rust at once (it writes
    /// RAM the game may read next), then signal it done.
    pub(crate) fn run_rsp_task(&mut self) {
        let task = OsTask::from_dmem(&self.dmem);
        let ucode = identify(&self.rdram, &task);
        if std::env::var_os("CF_LOG_SP").is_some() {
            eprintln!("sp: frame {} cycle {} {ucode:?} {task:08X?}", self.rsp.frame, self.now);
        }
        if !self.rsp.ucodes_seen.iter().any(|(u, _)| *u == ucode) {
            if let Ucode::Unknown(id) = ucode {
                eprintln!(
                    "n64rt: unknown microcode in a kind {} task: {:?}",
                    task.kind,
                    String::from_utf8_lossy(&id).trim_end_matches('\0')
                );
            }
            let f = self.rsp.frame;
            self.rsp.ucodes_seen.push((ucode, f));
        }
        let mut sync = false;
        match ucode {
            Ucode::Audio => {
                self.rsp.audio_tasks += 1;
                rsp_audio::run_task(&mut self.rdram, &task, &mut self.rsp.audio);
            }
            Ucode::Unknown(_) => self.rsp.other_tasks += 1,
            _ => {
                self.rsp.gfx_tasks += 1;
                let list = rsp_gfx::run_task(&mut self.rdram, &task, ucode, &mut self.rsp.gfx);
                sync = list.full_sync;
                self.rsp.draws.push(list);
            }
        }
        self.schedule(200 + task.data_size as u64 / 8, Event::SpDone);
        if sync {
            self.schedule(400 + task.data_size as u64 / 8, Event::DpDone);
        }
    }
}
