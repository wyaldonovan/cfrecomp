use cfinterp::Bus;
use n64rom::Rom;
use n64rt::bus::*;
use n64types::PadState;

fn rom() -> Rom {
    let mut b = vec![0u8; 0x4000];
    b[0..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (i, x) in b.iter_mut().enumerate().skip(0x1000) {
        *x = (i * 7) as u8;
    }
    Rom::from_bytes(b).unwrap()
}

fn bus() -> N64Bus {
    N64Bus::new(rom())
}

#[test]
fn rdram_roundtrip_32_and_8() {
    let mut b = bus();
    b.write32(0x100, 0xDEAD_BEEF);
    assert_eq!(b.read32(0x100), 0xDEAD_BEEF);
    assert_eq!(b.read8(0x101), 0xAD);
    b.write8(0x103, 0x01);
    assert_eq!(b.read32(0x100), 0xDEAD_BE01);
    assert_eq!(b.read16(0x102), 0xBE01);
    b.write64(0x200, 0x0102_0304_0506_0708);
    assert_eq!(b.read32(0x204), 0x0506_0708);
}

#[test]
fn rom_reads_through_cart_window() {
    let mut b = bus();
    let r = rom();
    let want = u32::from_be_bytes(r.bytes()[0x1004..0x1008].try_into().unwrap());
    assert_eq!(b.read32(0x1000_1004), want);
}

#[test]
fn pi_dma_copies_rom_and_raises_pi_after_fixed_cycles() {
    let mut b = bus();
    b.now = 1000;
    b.write32(PI_DRAM_ADDR, 0x1000);
    b.write32(PI_CART_ADDR, 0x1000_1000);
    b.write32(PI_WR_LEN, 0xFF); // 0x100 bytes
    assert_eq!(&b.rdram[0x1000..0x1100], &rom().bytes()[0x1000..0x1100]);
    assert!(b.read32(PI_STATUS) & 1 != 0, "busy");
    b.now = 1000 + 0x100 / 2 + 99;
    b.run_events();
    assert_eq!(b.mi.intr & MI_INTR_PI, 0);
    b.now += 1;
    b.run_events();
    assert_ne!(b.mi.intr & MI_INTR_PI, 0);
    assert!(b.read32(PI_STATUS) & 1 == 0, "no longer busy");
    b.write32(PI_STATUS, 2); // clear interrupt
    assert_eq!(b.mi.intr & MI_INTR_PI, 0);
}

#[test]
fn mi_mask_gates_interrupt() {
    let mut b = bus();
    b.raise(MI_INTR_VI);
    assert!(!b.interrupt_pending());
    b.write32(MI_MASK, 1 << 7); // set VI mask
    assert!(b.interrupt_pending());
    b.write32(VI_V_CURRENT, 0); // acknowledges VI
    assert!(!b.interrupt_pending());
}

#[test]
fn subword_write_to_register_reaches_it() {
    let mut b = bus();
    b.write8(MI_MASK + 3, 0x80); // the low byte of the 32-bit register
    assert_eq!(b.mi.mask & MI_INTR_VI, MI_INTR_VI);
}

/// Writes a PIF command block through SI, then reads the result back.
fn joybus(b: &mut N64Bus, block: &[u8]) -> Vec<u8> {
    let mut ram = [0u8; 64];
    ram[..block.len()].copy_from_slice(block);
    ram[63] = 0x01;
    b.rdram[0x2000..0x2040].copy_from_slice(&ram);
    b.write32(SI_DRAM_ADDR, 0x2000);
    b.write32(SI_PIF_ADDR_WR64B, 0x1FC0_07C0);
    b.write32(SI_DRAM_ADDR, 0x3000);
    b.write32(SI_PIF_ADDR_RD64B, 0x1FC0_07C0);
    b.rdram[0x3000..0x3040].to_vec()
}

#[test]
fn si_controller_status_reports_pad1_present_only() {
    let mut b = bus();
    let mut block = Vec::new();
    for _ in 0..4 {
        block.extend_from_slice(&[0x01, 0x03, 0x00, 0xFF, 0xFF, 0xFF]);
    }
    block.push(0xFE);
    let out = joybus(&mut b, &block);
    assert_eq!(&out[3..6], &[0x05, 0x00, 0x02], "pad 1 present, no pak");
    assert_eq!(out[1] & 0xC0, 0, "pad 1 answered");
    assert_ne!(out[7] & 0x80, 0, "pad 2 reports no device");
}

#[test]
fn si_read_buttons_returns_pad_state() {
    let mut b = bus();
    b.pif.pads[0] = PadState { buttons: 0x9000, x: 5, y: -3 };
    let out = joybus(&mut b, &[0x01, 0x04, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE]);
    assert_eq!(&out[3..7], &[0x90, 0x00, 0x05, 0xFD]);
}

#[test]
fn si_raises_its_interrupt_after_fixed_cycles() {
    let mut b = bus();
    b.now = 0;
    joybus(&mut b, &[0xFE]);
    b.now = SI_DMA_CYCLES - 1;
    b.run_events();
    assert_eq!(b.mi.intr & MI_INTR_SI, 0);
    b.now = SI_DMA_CYCLES;
    b.run_events();
    assert_ne!(b.mi.intr & MI_INTR_SI, 0);
}

#[test]
fn unmapped_read_is_zero_and_counted() {
    let mut b = bus();
    assert_eq!(b.read32(0x0800_0000), 0);
    assert_eq!(b.unmapped, 1);
}

#[test]
fn sp_status_set_clear_bits() {
    let mut b = bus();
    b.write32(SP_STATUS, 1 << 14); // set signal 2
    assert_ne!(b.read32(SP_STATUS) & (1 << 9), 0);
    b.write32(SP_STATUS, 1 << 13); // clear signal 2
    assert_eq!(b.read32(SP_STATUS) & (1 << 9), 0);
}

#[test]
fn sp_starts_halted_and_clearing_halt_requests_a_task() {
    let mut b = bus();
    assert_ne!(b.read32(SP_STATUS) & 1, 0, "halted at power-on");
    b.write32(SP_STATUS, 1); // clear halt: the task runs at once
    assert_eq!(b.rsp.other_tasks, 1, "an empty task header is an unknown ucode");
    assert!(!b.sp.start_requested);
}

#[test]
fn finished_task_sets_task_done_and_interrupts() {
    let mut b = bus();
    b.write32(SP_STATUS, (1 << 8) | (1 << 13)); // interrupt on break, clear signal 2
    b.write32(SP_STATUS, 1); // start
    b.schedule(200, Event::SpDone);
    b.now = 200;
    b.run_events();
    let s = b.read32(SP_STATUS);
    assert_eq!(s & 3, 3, "halted and broke");
    assert_ne!(s & (SP_STATUS_SIG0 << 2), 0, "signal 2: task done");
    assert_ne!(b.mi.intr & MI_INTR_SP, 0);
}

#[test]
fn ostask_parses_from_dmem() {
    let mut dmem = [0u8; 0x1000];
    for i in 0..16u32 {
        dmem[0xFC0 + i as usize * 4..0xFC4 + i as usize * 4].copy_from_slice(&(0x100 * i + 1).to_be_bytes());
    }
    let t = n64types::OsTask::from_dmem(&dmem);
    assert_eq!(t.kind, 1);
    assert_eq!(t.ucode, 0x401);
    assert_eq!(t.ucode_data, 0x601);
    assert_eq!(t.ucode_data_size, 0x701);
    assert_eq!(t.data_ptr, 0xC01);
    assert_eq!(t.yield_data_size, 0xF01);
}

fn task_with_data(rdram: &mut [u8], text: &[u8], at: usize) -> n64types::OsTask {
    rdram[0x10000 + at..0x10000 + at + text.len()].copy_from_slice(text);
    n64types::OsTask { kind: 1, ucode_data: 0x8001_0000, ucode_data_size: 0x800, ..Default::default() }
}

#[test]
fn identifies_f3dex_variants_by_string() {
    use n64types::Ucode;
    let cases: [(&[u8], Ucode); 4] = [
        (b"RSP Gfx ucode F3DEX.NoN     1.21 Yoshitaka Yasumoto Nintendo.", Ucode::F3dex121),
        (b"RSP Gfx ucode F3DLX.NoN     1.21 Yoshitaka Yasumoto Nintendo.", Ucode::F3dlx121Non),
        (b"RSP Gfx ucode F3DLX.Rej     1.21 Yoshitaka Yasumoto Nintendo.", Ucode::F3dlx121Rej),
        (b"RSP Gfx ucode F3DLP.Rej     1.21 Yoshitaka Yasumoto Nintendo.", Ucode::F3dlp121Rej),
    ];
    for (text, want) in cases {
        let mut rdram = vec![0u8; 0x40_0000];
        let t = task_with_data(&mut rdram, text, 0x130);
        assert_eq!(n64rt::rsp::identify(&rdram, &t), want);
    }
}

#[test]
fn unknown_gfx_ucode_is_unknown() {
    let mut rdram = vec![0u8; 0x40_0000];
    let t = task_with_data(&mut rdram, b"RSP Gfx ucode S2DEX  fifo 1.05 Yoshitaka Yasumoto", 0x10);
    assert!(matches!(n64rt::rsp::identify(&rdram, &t), n64types::Ucode::Unknown(_)));
}

#[test]
fn audio_task_is_audio() {
    let rdram = vec![0u8; 0x40_0000];
    let t = n64types::OsTask { kind: 2, ..Default::default() };
    assert_eq!(n64rt::rsp::identify(&rdram, &t), n64types::Ucode::Audio);
}

#[test]
fn sp_dma_copies_rdram_to_dmem() {
    let mut b = bus();
    b.write32(0x4000, 0x1122_3344);
    b.write32(SP_MEM_ADDR, 0x0000_0FC0);
    b.write32(SP_DRAM_ADDR, 0x4000);
    b.write32(SP_RD_LEN, 7); // 8 bytes
    assert_eq!(&b.dmem[0xFC0..0xFC4], &[0x11, 0x22, 0x33, 0x44]);
}

#[test]
fn ai_buffer_queue_and_samples() {
    let mut b = bus();
    for i in 0..8u32 {
        b.write32(0x5000 + i * 4, (i << 16) | (i + 100)); // L = i, R = i + 100
    }
    b.write32(AI_DACRATE, 48_681_812 / 32_000 - 1);
    b.write32(AI_DRAM_ADDR, 0x5000);
    b.write32(AI_LEN, 32);
    assert_ne!(b.mi.intr & MI_INTR_AI, 0, "first buffer starts at once");
    let s = b.ai.take_samples();
    assert_eq!(s.len(), 16);
    assert_eq!((s[0], s[1], s[14], s[15]), (0, 100, 7, 107));
    assert_eq!(b.ai.sample_rate(), 48_681_812 / (48_681_812 / 32_000));
}

#[test]
fn si_dma_wraps_at_the_end_of_rdram() {
    let mut b = bus();
    for addr in [0x7F_FFE0, 0xFF_FFE0] {
        b.write32(SI_DRAM_ADDR, addr);
        b.write32(SI_PIF_ADDR_WR64B, 0x1FC0_07C0);
        b.write32(SI_DRAM_ADDR, addr);
        b.write32(SI_PIF_ADDR_RD64B, 0x1FC0_07C0);
    }
}

#[test]
fn vi_interrupt_is_an_event() {
    let mut b = bus();
    b.now = 100;
    b.schedule(50, Event::Vi);
    b.now = 149;
    b.run_events();
    assert_eq!(b.mi.intr & MI_INTR_VI, 0);
    b.now = 150;
    b.run_events();
    assert_ne!(b.mi.intr & MI_INTR_VI, 0);
}

#[test]
fn a_late_handled_event_schedules_its_successor_from_its_due_time() {
    // Two queued audio buffers: when the first ends, the second's end is due
    // one duration later, however late the first end is processed.
    let mut b = bus();
    b.write32(AI_DACRATE, 48_681_812 / 32_000 - 1);
    b.now = 0;
    b.write32(AI_DRAM_ADDR, 0x5000);
    b.write32(AI_LEN, 64);
    b.write32(AI_DRAM_ADDR, 0x6000);
    b.write32(AI_LEN, 64);
    let first = b.next_event().unwrap();
    let d = b.ai.duration(64);
    assert_eq!(first, d);
    b.now = first + 50; // processed late, as recompiled code may
    b.run_events();
    assert_eq!(b.next_event(), Some(first + d));
}

/// The game writes its command block once and then only reads it back:
/// every read must answer with the pads as they are now.
#[test]
fn a_command_block_written_once_is_answered_on_every_read() {
    let mut b = bus();
    b.pif.pads[0] = PadState { buttons: 0x8000, x: 0, y: 0 };
    let out = joybus(&mut b, &[0x01, 0x04, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE]);
    assert_eq!(&out[3..5], &[0x80, 0x00], "A held");
    b.pif.pads[0] = PadState { buttons: 0x1000, x: 0, y: 0 };
    b.write32(SI_DRAM_ADDR, 0x3000);
    b.write32(SI_PIF_ADDR_RD64B, 0x1FC0_07C0);
    assert_eq!(&b.rdram[0x3003..0x3005], &[0x10, 0x00], "Start held, read again without a write");
}

/// A controller unplugged and plugged back in answers again on the next
/// read, without the game rewriting its block.
#[test]
fn a_controller_plugged_back_in_answers_again() {
    let mut b = bus();
    b.pif.pads[0] = PadState { buttons: 0x8000, x: 0, y: 0 };
    b.pif.present[0] = false;
    let out = joybus(&mut b, &[0x01, 0x04, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE]);
    assert_ne!(out[1] & 0x80, 0, "unplugged: no device");
    b.pif.present[0] = true;
    b.write32(SI_DRAM_ADDR, 0x3000);
    b.write32(SI_PIF_ADDR_RD64B, 0x1FC0_07C0);
    assert_eq!(b.rdram[0x3001] & 0xC0, 0, "plugged in: answered");
    assert_eq!(&b.rdram[0x3003..0x3005], &[0x80, 0x00]);
}

/// AI_LEN counts down as the buffer plays: libultra reads it to decide how
/// much sound to make next, and a length that never fell made the game
/// make 0.5% too little (the speakers slowly ran dry).
#[test]
fn ai_len_counts_down_as_the_buffer_plays() {
    let mut b = bus();
    b.write32(AI_DACRATE, 48_681_812 / 32_000 - 1);
    b.now = 0;
    b.write32(AI_DRAM_ADDR, 0x5000);
    b.write32(AI_LEN, 0x1000);
    b.write32(AI_DRAM_ADDR, 0x6000);
    b.write32(AI_LEN, 0x800);
    assert_eq!(b.read32(AI_LEN), 0x1000, "nothing played yet");
    let d = b.ai.duration(0x1000);
    b.now = d / 2;
    let half = b.read32(AI_LEN) as i64;
    assert!((half - 0x800).abs() <= 8, "half way: {half:#x}");
    assert_eq!(half % 8, 0, "whole 8-byte steps");
    // The first buffer ends; the second starts counting from its full length.
    b.now = d;
    b.run_events();
    assert_eq!(b.read32(AI_LEN), 0x800);
    b.now = d + b.ai.duration(0x800) / 4;
    let quarter = b.read32(AI_LEN) as i64;
    assert!((quarter - 0x600).abs() <= 8, "a quarter into the second: {quarter:#x}");
}
