//! TMEM: the RDP's 4 KB texture memory, its loads, and texel decoding.

use crate::{RdpState, TextureRef};

#[derive(Debug, Clone)]
pub struct Tmem(pub Vec<u8>);

impl Default for Tmem {
    fn default() -> Self {
        Tmem(vec![0; 4096])
    }
}

impl RdpState {
    pub(crate) fn load_tlut(&mut self, _rdram: &[u8], _tile: usize, _start: u32, _count: u32) {}

    pub(crate) fn load_block(&mut self, _rdram: &[u8], _tile: usize, _uls: u32, _ult: u32, _texels: u32, _dxt: u32) {}

    pub(crate) fn load_tile(&mut self, _rdram: &[u8], _tile: usize, _uls: u32, _ult: u32, _lrs: u32, _lrt: u32) {}

    /// The texture a tile describes, decoded.
    pub(crate) fn texture(&mut self, _tile: u8) -> Option<TextureRef> {
        None
    }
}
