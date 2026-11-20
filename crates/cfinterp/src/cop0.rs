//! COP0: system control registers, exceptions and the TLB.

pub const EXC_INT: u32 = 0;
pub const EXC_MOD: u32 = 1;
pub const EXC_TLBL: u32 = 2;
pub const EXC_TLBS: u32 = 3;
pub const EXC_ADEL: u32 = 4;
pub const EXC_ADES: u32 = 5;
pub const EXC_SYS: u32 = 8;
pub const EXC_BP: u32 = 9;
pub const EXC_RI: u32 = 10;
pub const EXC_CPU: u32 = 11;
pub const EXC_OV: u32 = 12;
pub const EXC_TR: u32 = 13;
pub const EXC_FPE: u32 = 15;

pub const STATUS_IE: u32 = 1 << 0;
pub const STATUS_EXL: u32 = 1 << 1;
pub const STATUS_ERL: u32 = 1 << 2;
pub const STATUS_FR: u32 = 1 << 26;
pub const STATUS_CU1: u32 = 1 << 29;
pub const STATUS_BEV: u32 = 1 << 22;
pub const CAUSE_BD: u32 = 1 << 31;
pub const CAUSE_IP2: u32 = 1 << 10;
pub const CAUSE_IP7: u32 = 1 << 15;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TlbEntry {
    pub page_mask: u32,
    /// VPN2 and ASID; the G bit lives in `global`.
    pub entry_hi: u64,
    pub lo0: u64,
    pub lo1: u64,
    pub global: bool,
}

/// Why a memory access failed, before it becomes an exception.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fault {
    pub code: u32,
    /// No TLB entry matched: use the refill vector when EXL is clear.
    pub refill: bool,
    pub bad_vaddr: u64,
}

#[derive(Debug, Clone)]
pub struct Cop0 {
    pub index: u32,
    pub random: u32,
    pub entry_lo0: u64,
    pub entry_lo1: u64,
    pub context: u64,
    pub page_mask: u32,
    pub wired: u32,
    pub bad_vaddr: u64,
    pub count: u32,
    pub entry_hi: u64,
    pub compare: u32,
    pub status: u32,
    pub cause: u32,
    pub epc: u64,
    pub prid: u32,
    pub config: u32,
    pub lladdr: u32,
    pub watch_lo: u32,
    pub watch_hi: u32,
    pub xcontext: u64,
    pub tag_lo: u32,
    pub tag_hi: u32,
    pub error_epc: u64,
    /// Last value written to any COP0 register: reads of the unused ones return it.
    pub latch: u64,
    pub tlb: [TlbEntry; 32],
}

impl Default for Cop0 {
    fn default() -> Self {
        Cop0 {
            index: 0,
            random: 31,
            entry_lo0: 0,
            entry_lo1: 0,
            context: 0,
            page_mask: 0,
            wired: 0,
            bad_vaddr: 0,
            count: 0,
            entry_hi: 0,
            compare: 0,
            status: 0x3400_0000,
            cause: 0,
            epc: 0,
            prid: 0x0B22,
            config: 0x0006_E463,
            lladdr: 0,
            watch_lo: 0,
            watch_hi: 0,
            xcontext: 0,
            tag_lo: 0,
            tag_hi: 0,
            error_epc: 0,
            latch: 0,
            // Power-on TLB contents are undefined; give each entry a distinct
            // kseg0 address (never translated) so none matches until written,
            // as libultra's osUnmapTLBAll leaves it.
            tlb: std::array::from_fn(|i| TlbEntry {
                entry_hi: 0xFFFF_FFFF_8000_0000 + (i as u64) * 0x2000,
                ..TlbEntry::default()
            }),
        }
    }
}

impl Cop0 {
    pub fn exc_code(&self) -> u32 {
        (self.cause >> 2) & 31
    }

    pub fn read(&self, n: u8) -> u64 {
        match n {
            0 => self.index as u64,
            1 => self.random as u64,
            2 => self.entry_lo0,
            3 => self.entry_lo1,
            4 => self.context,
            5 => self.page_mask as u64,
            6 => self.wired as u64,
            8 => self.bad_vaddr,
            9 => self.count as u64,
            10 => self.entry_hi,
            11 => self.compare as u64,
            12 => self.status as u64,
            13 => self.cause as u64,
            14 => self.epc,
            15 => self.prid as u64,
            16 => self.config as u64,
            17 => self.lladdr as u64,
            18 => self.watch_lo as u64,
            19 => self.watch_hi as u64,
            20 => self.xcontext,
            28 => self.tag_lo as u64,
            29 => self.tag_hi as u64,
            30 => self.error_epc,
            _ => self.latch,
        }
    }

    pub fn write(&mut self, n: u8, v: u64) {
        self.latch = v;
        match n {
            0 => self.index = (v as u32) & 0x8000_003F,
            2 => self.entry_lo0 = v & 0x3FFF_FFFF,
            3 => self.entry_lo1 = v & 0x3FFF_FFFF,
            4 => self.context = (self.context & 0x007F_FFF0) | (v & !0x007F_FFF0),
            5 => self.page_mask = (v as u32) & 0x01FF_E000,
            6 => {
                self.wired = (v as u32) & 63;
                self.random = 31;
            }
            9 => self.count = v as u32,
            10 => self.entry_hi = v & 0xC000_00FF_FFFF_E0FF,
            11 => {
                self.compare = v as u32;
                self.cause &= !CAUSE_IP7;
            }
            12 => self.status = v as u32,
            13 => self.cause = (self.cause & !0x300) | (v as u32 & 0x300),
            14 => self.epc = v,
            16 => self.config = (self.config & !0xF) | (v as u32 & 0xF),
            17 => self.lladdr = v as u32,
            18 => self.watch_lo = v as u32,
            19 => self.watch_hi = v as u32,
            20 => self.xcontext = (self.xcontext & 0x1_FFFF_FFF0) | (v & !0x1_FFFF_FFF0),
            28 => self.tag_lo = v as u32,
            29 => self.tag_hi = v as u32,
            30 => self.error_epc = v,
            _ => {}
        }
    }

    /// One instruction passed: Random walks down from 31 to Wired.
    pub fn tick_random(&mut self) {
        self.random = if self.random <= self.wired { 31 } else { self.random - 1 };
    }

    /// `n` instructions' worth of `tick_random`, in constant time.
    pub fn advance_random(&mut self, n: u64) {
        if n == 0 {
            return;
        }
        if self.wired >= 31 {
            self.random = 31;
            return;
        }
        let mut n = n;
        if self.random > 31 || self.random < self.wired {
            self.tick_random();
            n -= 1;
        }
        // Random walks 31, 30, ..., wired, then back to 31.
        let len = (32 - self.wired) as u64;
        let idx = (31 - self.random) as u64;
        self.random = 31 - ((idx + n) % len) as u32;
    }

    /// Translates a virtual address (32-bit addressing, as the N64 uses).
    pub fn translate(&self, va: u64, write: bool) -> Result<u32, Fault> {
        let v = va as u32;
        match v {
            0x8000_0000..=0x9FFF_FFFF => Ok(v - 0x8000_0000),
            0xA000_0000..=0xBFFF_FFFF => Ok(v - 0xA000_0000),
            _ => self.tlb_lookup(va, write),
        }
    }

    fn tlb_lookup(&self, va: u64, write: bool) -> Result<u32, Fault> {
        let v = va as u32;
        let asid = (self.entry_hi & 0xFF) as u8;
        let miss = if write { EXC_TLBS } else { EXC_TLBL };
        for e in &self.tlb {
            let mask = e.page_mask | 0x1FFF;
            if v & !mask != (e.entry_hi as u32) & !mask {
                continue;
            }
            if !e.global && (e.entry_hi & 0xFF) as u8 != asid {
                continue;
            }
            let half = mask >> 1;
            let lo = if v & (half + 1) != 0 { e.lo1 } else { e.lo0 };
            if lo & 2 == 0 {
                return Err(Fault { code: miss, refill: false, bad_vaddr: va });
            }
            if write && lo & 4 == 0 {
                return Err(Fault { code: EXC_MOD, refill: false, bad_vaddr: va });
            }
            let pfn = ((lo >> 6) & 0xF_FFFF) as u32;
            return Ok(((pfn << 12) & !half) | (v & half));
        }
        Err(Fault { code: miss, refill: true, bad_vaddr: va })
    }

    /// Context, XContext and EntryHi after a TLB fault at `va`.
    pub fn record_tlb_fault(&mut self, va: u64) {
        let vpn2 = (va >> 13) & 0x7_FFFF;
        self.context = (self.context & !0x007F_FFF0) | (vpn2 << 4);
        self.xcontext = (self.xcontext & !0x1_FFFF_FFF0) | (((va >> 13) & 0x7FF_FFFF) << 4);
        self.entry_hi = (va & 0xFFFF_FFFF_FFFF_E000) | (self.entry_hi & 0xFF);
    }

    pub fn tlb_read(&mut self) {
        let e = self.tlb[(self.index & 31) as usize];
        let g = e.global as u64;
        self.page_mask = e.page_mask;
        self.entry_hi = e.entry_hi;
        self.entry_lo0 = e.lo0 | g;
        self.entry_lo1 = e.lo1 | g;
    }

    pub fn tlb_write(&mut self, slot: u32) {
        self.tlb[(slot & 31) as usize] = TlbEntry {
            page_mask: self.page_mask,
            entry_hi: self.entry_hi & !(self.page_mask as u64),
            lo0: self.entry_lo0 & !1,
            lo1: self.entry_lo1 & !1,
            global: self.entry_lo0 & self.entry_lo1 & 1 != 0,
        };
    }

    pub fn tlb_probe(&mut self) {
        let hi = self.entry_hi;
        self.index = 0x8000_0000;
        for (i, e) in self.tlb.iter().enumerate() {
            let mask = (e.page_mask | 0x1FFF) as u64;
            if hi & !mask & 0xFFFF_FFFF == e.entry_hi & !mask & 0xFFFF_FFFF
                && (e.global || hi & 0xFF == e.entry_hi & 0xFF)
            {
                self.index = i as u32;
                return;
            }
        }
    }
}
