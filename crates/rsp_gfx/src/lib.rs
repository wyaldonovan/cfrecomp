//! Replaces the RSP graphics microcode (F3DEX 1.21 family) at command level:
//! a display list in RDRAM becomes draw batches for the renderer.

use n64types::{OsTask, Ucode};

/// Matrix stacks, vertex buffer, tiles, modes: whatever persists between
/// commands (and between tasks, as the microcode keeps it in DMEM).
#[derive(Debug, Clone, Default)]
pub struct GfxState {}

/// What one graphics task drew.
#[derive(Debug, Clone, Default)]
pub struct DrawList {
    /// The color image set when the list began.
    pub color_image: u32,
    pub width: u32,
    pub cmds: Vec<DrawCmd>,
    /// The list ended with gDPFullSync: the RDP raises its interrupt.
    pub full_sync: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DrawCmd {}

/// Runs one graphics task's display list.
pub fn run_task(_rdram: &mut [u8], _task: &OsTask, _ucode: Ucode, _state: &mut GfxState) -> DrawList {
    // Display lists are interpreted in a later step; until then every task
    // ends as if it synced, so the game keeps going.
    DrawList { full_sync: true, ..DrawList::default() }
}
