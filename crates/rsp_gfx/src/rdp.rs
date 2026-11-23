//! RDP commands passed through the display list: modes, colors, images,
//! tiles, texture loads and rectangles.

use crate::f3dex::{push, Rsp};
use crate::{DrawCmd, DrawList, GfxState, Image, Tile};

impl Rsp {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn texrect(
        &mut self,
        st: &mut GfxState,
        out: &mut DrawList,
        w0: u32,
        w1: u32,
        h1: u32,
        h2: u32,
        flip: bool,
        _rdram: &[u8],
    ) {
        let tile = ((w1 >> 24) & 7) as u8;
        let state = self.render_state(st, Some(tile));
        push(st, out, DrawCmd::TexRect {
            x0: ((w1 >> 12) & 0xFFF) as f32 / 4.0,
            y0: (w1 & 0xFFF) as f32 / 4.0,
            x1: ((w0 >> 12) & 0xFFF) as f32 / 4.0,
            y1: (w0 & 0xFFF) as f32 / 4.0,
            s: (h1 >> 16) as i16 as f32 / 32.0,
            t: h1 as i16 as f32 / 32.0,
            dsdx: (h2 >> 16) as i16 as f32 / 1024.0,
            dtdy: h2 as i16 as f32 / 1024.0,
            flip,
            state,
        });
    }

    /// Takes `cost` from the task's TMEM work; false (and the load is
    /// skipped) when too little is left.
    fn pay(&mut self, st: &mut GfxState, cost: u64) -> bool {
        if cost > self.tmem_work {
            st.log_once(0xF3, "loaded more texels than one task may: the rest of its loads are skipped");
            return false;
        }
        self.tmem_work -= cost;
        true
    }

    fn image(&self, w0: u32, w1: u32) -> Image {
        Image {
            addr: self.seg(w1),
            format: ((w0 >> 21) & 7) as u8,
            size: ((w0 >> 19) & 3) as u8,
            width: (w0 & 0xFFF) + 1,
        }
    }

    pub(crate) fn rdp_cmd(&mut self, rdram: &[u8], st: &mut GfxState, out: &mut DrawList, cmd: u8, w0: u32, w1: u32) {
        match cmd {
            0xE6..=0xE8 => {}
            0xE9 => out.full_sync = true,
            0xEA..=0xEC => {}
            0xED => {
                st.rdp.scissor = [((w0 >> 12) & 0xFFF) >> 2, (w0 & 0xFFF) >> 2, ((w1 >> 12) & 0xFFF) >> 2, (w1 & 0xFFF) >> 2];
            }
            0xEE => st.rdp.prim_depth = w1,
            0xEF => {
                st.rdp.other_h = w0 & 0x00FF_FFFF;
                st.rdp.other_l = w1;
            }
            0xF0 => {
                let tile = ((w1 >> 24) & 7) as usize;
                let count = ((w1 >> 14) & 0x3FF).saturating_sub((w0 >> 14) & 0x3FF) + 1;
                if self.pay(st, crate::RdpState::tlut_cost(count)) {
                    st.rdp.load_tlut(rdram, tile, (w0 >> 14) & 0x3FF, count);
                }
            }
            0xF2 => {
                let t = &mut st.rdp.tiles[((w1 >> 24) & 7) as usize];
                t.uls = (w0 >> 12) & 0xFFF;
                t.ult = w0 & 0xFFF;
                t.lrs = (w1 >> 12) & 0xFFF;
                t.lrt = w1 & 0xFFF;
            }
            0xF3 => {
                let tile = ((w1 >> 24) & 7) as usize;
                let cost = st.rdp.block_cost((w0 >> 12) & 0xFFF, (w1 >> 12) & 0xFFF);
                if self.pay(st, cost) {
                    st.rdp.load_block(rdram, tile, (w0 >> 12) & 0xFFF, w0 & 0xFFF, (w1 >> 12) & 0xFFF, w1 & 0xFFF);
                }
            }
            0xF4 => {
                let tile = ((w1 >> 24) & 7) as usize;
                let cost = st.rdp.tile_cost((w0 >> 12) & 0xFFF, w0 & 0xFFF, (w1 >> 12) & 0xFFF, w1 & 0xFFF);
                if self.pay(st, cost) {
                    st.rdp.load_tile(rdram, tile, (w0 >> 12) & 0xFFF, w0 & 0xFFF, (w1 >> 12) & 0xFFF, w1 & 0xFFF);
                }
            }
            0xF5 => {
                let t = &mut st.rdp.tiles[((w1 >> 24) & 7) as usize];
                *t = Tile {
                    format: ((w0 >> 21) & 7) as u8,
                    size: ((w0 >> 19) & 3) as u8,
                    line: (w0 >> 9) & 0x1FF,
                    tmem: w0 & 0x1FF,
                    palette: ((w1 >> 20) & 0xF) as u8,
                    clamp_t: w1 & (1 << 19) != 0,
                    mirror_t: w1 & (1 << 18) != 0,
                    mask_t: ((w1 >> 14) & 0xF) as u8,
                    shift_t: ((w1 >> 10) & 0xF) as u8,
                    clamp_s: w1 & (1 << 9) != 0,
                    mirror_s: w1 & (1 << 8) != 0,
                    mask_s: ((w1 >> 4) & 0xF) as u8,
                    shift_s: (w1 & 0xF) as u8,
                    ..*t
                };
            }
            0xF6 => {
                let state = self.render_state(st, None);
                push(st, out, DrawCmd::FillRect {
                    x0: ((w1 >> 12) & 0xFFF) >> 2,
                    y0: (w1 & 0xFFF) >> 2,
                    x1: ((w0 >> 12) & 0xFFF) >> 2,
                    y1: (w0 & 0xFFF) >> 2,
                    color: st.rdp.fill,
                    state,
                });
            }
            0xF7 => st.rdp.fill = w1,
            0xF8 => st.rdp.fog = w1,
            0xF9 => st.rdp.blend = w1,
            0xFA => st.rdp.prim = w1,
            0xFB => st.rdp.env = w1,
            0xFC => st.rdp.combine = (((w0 & 0x00FF_FFFF) as u64) << 32) | w1 as u64,
            0xFD => st.rdp.tex_image = self.image(w0, w1),
            0xFE => st.rdp.z_image = self.seg(w1),
            0xFF => {
                let img = self.image(w0, w1);
                st.rdp.color_image = img;
                push(st, out, DrawCmd::SetColorImage { addr: img.addr, width: img.width, format: img.format, size: img.size });
            }
            _ => st.log_once(cmd, "is not handled: skipped"),
        }
    }
}
