//! The PIF: answers joybus commands for the controllers.

use n64types::PadState;

#[derive(Debug, Clone)]
pub struct Pif {
    pub ram: [u8; 64],
    pub pads: [PadState; 4],
    /// Which ports have a controller plugged in.
    pub present: [bool; 4],
}

impl Default for Pif {
    fn default() -> Self {
        Pif {
            ram: [0; 64],
            pads: [PadState::default(); 4],
            present: [true, false, false, false],
        }
    }
}

impl Pif {
    /// Runs the command block in PIF RAM, writing each answer in place.
    pub fn run(&mut self) {
        let mut i = 0usize;
        let mut channel = 0usize;
        while i < 63 {
            let b = self.ram[i];
            match b {
                0x00 => {
                    channel += 1;
                    i += 1;
                    continue;
                }
                0xFF | 0xFD => {
                    i += 1;
                    continue;
                }
                0xFE => break,
                _ => {}
            }
            let tx = (b & 0x3F) as usize;
            let rx_at = i + 1;
            let rx = (self.ram[rx_at] & 0x3F) as usize;
            let cmd_at = i + 2;
            let resp_at = cmd_at + tx;
            if resp_at + rx > 63 {
                break;
            }
            self.answer(channel, cmd_at, tx, rx_at, resp_at, rx);
            i = resp_at + rx;
            channel += 1;
        }
        self.ram[63] &= !1;
    }

    fn answer(&mut self, channel: usize, cmd_at: usize, tx: usize, rx_at: usize, resp_at: usize, rx: usize) {
        // Each run reports afresh: a controller plugged back in answers again.
        self.ram[rx_at] &= 0x3F;
        if channel >= 4 || !self.present[channel] || tx == 0 {
            self.ram[rx_at] |= 0x80; // no device
            return;
        }
        let cmd = self.ram[cmd_at];
        let resp: Vec<u8> = match cmd {
            0x00 | 0xFF => vec![0x05, 0x00, 0x02],
            0x01 => {
                let p = self.pads[channel];
                vec![(p.buttons >> 8) as u8, p.buttons as u8, p.x as u8, p.y as u8]
            }
            _ => {
                // Controller Pak and other accessories: nothing plugged in.
                self.ram[rx_at] |= 0x80;
                return;
            }
        };
        for (k, v) in resp.into_iter().take(rx).enumerate() {
            self.ram[resp_at + k] = v;
        }
    }
}
