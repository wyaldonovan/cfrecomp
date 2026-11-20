//! Replaces the RSP audio microcode (libultra ABI) at command level.

use n64types::OsTask;

/// The microcode's DMEM working state that lasts between commands.
#[derive(Debug, Clone, Default)]
pub struct AudioState {}

/// Runs one audio task's command list; results land in RDRAM.
pub fn run_task(_rdram: &mut [u8], _task: &OsTask, _state: &mut AudioState) {}
