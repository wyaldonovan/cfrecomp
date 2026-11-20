//! Replaces the RSP audio microcode (libultra ABI) at command level.

mod abi;

use n64types::OsTask;

/// The microcode's DMEM working state that lasts between commands.
#[derive(Debug, Clone)]
pub struct AudioState {
    pub(crate) dmem: Vec<u8>,
    pub(crate) segments: [u32; 16],
    pub(crate) input: usize,
    pub(crate) output: usize,
    pub(crate) count: usize,
    pub(crate) dry_right: usize,
    pub(crate) wet_left: usize,
    pub(crate) wet_right: usize,
    pub(crate) vol: [i16; 2],
    pub(crate) target: [i16; 2],
    pub(crate) rate: [i32; 2],
    pub(crate) dry: i16,
    pub(crate) wet: i16,
    pub(crate) loop_addr: usize,
    pub(crate) book: [i16; 128],
    pub(crate) logged: Vec<u8>,
}

impl Default for AudioState {
    fn default() -> Self {
        AudioState {
            dmem: vec![0; 0x1000],
            segments: [0; 16],
            input: 0,
            output: 0,
            count: 0,
            dry_right: 0,
            wet_left: 0,
            wet_right: 0,
            vol: [0; 2],
            target: [0; 2],
            rate: [0; 2],
            dry: 0,
            wet: 0,
            loop_addr: 0,
            book: [0; 128],
            logged: Vec::new(),
        }
    }
}

/// Runs one audio task's command list; results land in RDRAM.
pub fn run_task(rdram: &mut [u8], task: &OsTask, state: &mut AudioState) {
    let start = (task.data_ptr & 0x7F_FFFF) as usize;
    let n = (task.data_size as usize / 8).min(0x2000);
    for i in 0..n {
        let a = start + i * 8;
        if a + 8 > rdram.len() {
            break;
        }
        let w0 = u32::from_be_bytes(rdram[a..a + 4].try_into().unwrap());
        let w1 = u32::from_be_bytes(rdram[a + 4..a + 8].try_into().unwrap());
        state.command(rdram, w0, w1);
    }
}
