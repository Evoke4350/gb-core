//! gb-core — a from-scratch Game Boy (DMG) emulator core in Rust, compiled to
//! WebAssembly. Raw C-ABI (no wasm-bindgen): JS writes the ROM into linear
//! memory, calls step_frame(), and reads the RGBA framebuffer back out.
#![no_std]

use core::panic::PanicInfo;
use core::ptr::addr_of_mut;

mod apu;
mod cpu;
mod ppu;
mod timer;

use apu::Apu;

const ROM_MAX: usize = 0x0020_0000; // 2 MiB — covers homebrew + most retail carts
const ERAM_MAX: usize = 0x0002_0000; // 128 KiB
pub const SCREEN_W: usize = 160;
pub const SCREEN_H: usize = 144;
const FB_LEN: usize = SCREEN_W * SCREEN_H * 4;
const CYCLES_PER_FRAME: u32 = 70224;

/// Whole machine state. One flat struct so opcode/PPU/timer code can borrow the
/// bus without RefCell gymnastics under no_std.
pub struct Gb {
    // CPU registers
    a: u8, f: u8, b: u8, c: u8, d: u8, e: u8, h: u8, l: u8,
    sp: u16, pc: u16,
    ime: bool, ime_pending: bool, halted: bool,

    // memory
    rom: [u8; ROM_MAX],
    rom_len: usize,
    eram: [u8; ERAM_MAX],
    vram: [u8; 0x2000],
    wram: [u8; 0x2000],
    oam: [u8; 0xA0],
    hram: [u8; 0x7F],

    // MBC
    mbc: u8, // 0 none, 1 mbc1, 3 mbc3, 5 mbc5
    rom_banks: u16,
    ram_banks: u8,
    rom_bank: u16,
    ram_bank: u8,
    ram_enabled: bool,
    banking_mode: u8, // MBC1

    // interrupts
    ie: u8,
    iflag: u8,

    // timer
    div: u16, // internal 16-bit; DIV register is the high byte
    tima: u8, tma: u8, tac: u8,

    // ppu / lcd
    lcdc: u8, stat: u8, scy: u8, scx: u8, ly: u8, lyc: u8,
    bgp: u8, obp0: u8, obp1: u8, wy: u8, wx: u8,
    ppu_mode: u8, ppu_clock: u32, frame_ready: bool,
    fb: [u8; FB_LEN],

    // joypad: bit0..7 = Right,Left,Up,Down,A,B,Select,Start (1 = pressed)
    buttons: u8,
    p1: u8, // selection bits (from writes to 0xFF00)

    // serial (for test-rom output capture)
    sb: u8, sc: u8,
    serial: [u8; 1024],
    serial_len: usize,

    apu: Apu,
}

impl Gb {
    const fn new() -> Gb {
        Gb {
            a: 0, f: 0, b: 0, c: 0, d: 0, e: 0, h: 0, l: 0, sp: 0, pc: 0,
            ime: false, ime_pending: false, halted: false,
            rom: [0; ROM_MAX], rom_len: 0, eram: [0; ERAM_MAX],
            vram: [0; 0x2000], wram: [0; 0x2000], oam: [0; 0xA0], hram: [0; 0x7F],
            mbc: 0, rom_banks: 2, ram_banks: 0, rom_bank: 1, ram_bank: 0,
            ram_enabled: false, banking_mode: 0,
            ie: 0, iflag: 0,
            div: 0, tima: 0, tma: 0, tac: 0,
            lcdc: 0, stat: 0, scy: 0, scx: 0, ly: 0, lyc: 0,
            bgp: 0, obp0: 0, obp1: 0, wy: 0, wx: 0,
            ppu_mode: 2, ppu_clock: 0, frame_ready: false, fb: [0; FB_LEN],
            buttons: 0, p1: 0x30,
            sb: 0, sc: 0, serial: [0; 1024], serial_len: 0,
            apu: Apu::new(),
        }
    }

    /// Post-boot register state (skips the boot ROM), matching a DMG at hand-off.
    fn reset(&mut self) {
        self.a = 0x01; self.f = 0xB0;
        self.b = 0x00; self.c = 0x13;
        self.d = 0x00; self.e = 0xD8;
        self.h = 0x01; self.l = 0x4D;
        self.sp = 0xFFFE; self.pc = 0x0100;
        self.ime = false; self.ime_pending = false; self.halted = false;
        self.rom_bank = 1; self.ram_bank = 0; self.ram_enabled = false; self.banking_mode = 0;
        self.ie = 0; self.iflag = 0xE1;
        self.div = 0xABCC; self.tima = 0; self.tma = 0; self.tac = 0xF8;
        self.lcdc = 0x91; self.stat = 0x85; self.scy = 0; self.scx = 0;
        self.ly = 0; self.lyc = 0; self.bgp = 0xFC; self.obp0 = 0xFF; self.obp1 = 0xFF;
        self.wy = 0; self.wx = 0; self.ppu_mode = 2; self.ppu_clock = 0; self.frame_ready = false;
        self.buttons = 0; self.p1 = 0x30;
        self.sb = 0; self.sc = 0; self.serial_len = 0;
        // zero the writable memory
        self.vram = [0; 0x2000]; self.wram = [0; 0x2000]; self.oam = [0; 0xA0]; self.hram = [0; 0x7F];
        self.fb = [0; FB_LEN];
        self.apu = Apu::new();
    }

    /// Parse the cartridge header to configure the MBC + bank counts.
    fn parse_header(&mut self) {
        let ct = if self.rom_len > 0x147 { self.rom[0x147] } else { 0 };
        self.mbc = match ct {
            0x00 => 0,
            0x01..=0x03 => 1,
            0x0F..=0x13 => 3,
            0x19..=0x1E => 5,
            _ => 1, // default to MBC1
        };
        let rom_size = if self.rom_len > 0x148 { self.rom[0x148] } else { 0 };
        self.rom_banks = 2u16.wrapping_shl(rom_size as u32).max(2);
        let ram_size = if self.rom_len > 0x149 { self.rom[0x149] } else { 0 };
        self.ram_banks = match ram_size { 0x02 => 1, 0x03 => 4, 0x04 => 16, 0x05 => 8, _ => 0 };
        self.rom_bank = 1;
    }

    // ---- memory bus ----
    fn read8(&self, addr: u16) -> u8 {
        let a = addr as usize;
        match addr {
            0x0000..=0x3FFF => {
                // MBC1 advanced banking can map a high bank here; keep it simple (bank 0).
                let idx = a;
                if idx < self.rom_len { self.rom[idx] } else { 0xFF }
            }
            0x4000..=0x7FFF => {
                let bank = self.rom_bank as usize % (self.rom_banks as usize).max(1);
                let idx = bank * 0x4000 + (a - 0x4000);
                if idx < self.rom_len { self.rom[idx] } else { 0xFF }
            }
            0x8000..=0x9FFF => self.vram[a - 0x8000],
            0xA000..=0xBFFF => {
                if !self.ram_enabled || self.ram_banks == 0 { return 0xFF; }
                let idx = (self.ram_bank as usize) * 0x2000 + (a - 0xA000);
                if idx < ERAM_MAX { self.eram[idx] } else { 0xFF }
            }
            0xC000..=0xDFFF => self.wram[a - 0xC000],
            0xE000..=0xFDFF => self.wram[a - 0xE000], // echo
            0xFE00..=0xFE9F => self.oam[a - 0xFE00],
            0xFEA0..=0xFEFF => 0xFF,
            0xFF00 => self.read_joypad(),
            0xFF01 => self.sb,
            0xFF02 => self.sc | 0x7E,
            0xFF04 => (self.div >> 8) as u8,
            0xFF05 => self.tima,
            0xFF06 => self.tma,
            0xFF07 => self.tac | 0xF8,
            0xFF0F => self.iflag | 0xE0,
            0xFF10..=0xFF3F => self.apu.read(addr),
            0xFF40 => self.lcdc,
            0xFF41 => self.stat | 0x80,
            0xFF42 => self.scy,
            0xFF43 => self.scx,
            0xFF44 => self.ly,
            0xFF45 => self.lyc,
            0xFF47 => self.bgp,
            0xFF48 => self.obp0,
            0xFF49 => self.obp1,
            0xFF4A => self.wy,
            0xFF4B => self.wx,
            0xFF80..=0xFFFE => self.hram[a - 0xFF80],
            0xFFFF => self.ie,
            _ => 0xFF,
        }
    }

    fn write8(&mut self, addr: u16, v: u8) {
        let a = addr as usize;
        match addr {
            0x0000..=0x1FFF => { self.ram_enabled = (v & 0x0F) == 0x0A; }
            0x2000..=0x3FFF => match self.mbc {
                1 => {
                    let lo = (v & 0x1F) as u16;
                    let lo = if lo == 0 { 1 } else { lo };
                    self.rom_bank = (self.rom_bank & 0x60) | lo;
                }
                3 => { let b = (v & 0x7F) as u16; self.rom_bank = if b == 0 { 1 } else { b }; }
                5 => {
                    if addr < 0x3000 { self.rom_bank = (self.rom_bank & 0x100) | v as u16; }
                    else { self.rom_bank = (self.rom_bank & 0xFF) | (((v & 1) as u16) << 8); }
                }
                _ => {}
            },
            0x4000..=0x5FFF => match self.mbc {
                1 => {
                    if self.banking_mode == 1 || self.rom_banks > 32 {
                        self.rom_bank = (self.rom_bank & 0x1F) | (((v & 0x03) as u16) << 5);
                    }
                    self.ram_bank = v & 0x03;
                }
                3 => { self.ram_bank = v & 0x0F; }
                5 => { self.ram_bank = v & 0x0F; }
                _ => {}
            },
            0x6000..=0x7FFF => { if self.mbc == 1 { self.banking_mode = v & 1; } }
            0x8000..=0x9FFF => self.vram[a - 0x8000] = v,
            0xA000..=0xBFFF => {
                if self.ram_enabled && self.ram_banks > 0 {
                    let idx = (self.ram_bank as usize) * 0x2000 + (a - 0xA000);
                    if idx < ERAM_MAX { self.eram[idx] = v; }
                }
            }
            0xC000..=0xDFFF => self.wram[a - 0xC000] = v,
            0xE000..=0xFDFF => self.wram[a - 0xE000] = v,
            0xFE00..=0xFE9F => self.oam[a - 0xFE00] = v,
            0xFEA0..=0xFEFF => {}
            0xFF00 => { self.p1 = v & 0x30; }
            0xFF01 => { self.sb = v; }
            0xFF02 => {
                self.sc = v;
                if v & 0x81 == 0x81 {
                    // transfer requested with internal clock: capture the byte
                    if self.serial_len < self.serial.len() { self.serial[self.serial_len] = self.sb; self.serial_len += 1; }
                    self.sc &= 0x7F;
                    self.iflag |= 0x08; // serial interrupt
                }
            }
            0xFF04 => { self.div = 0; }
            0xFF05 => { self.tima = v; }
            0xFF06 => { self.tma = v; }
            0xFF07 => { self.tac = v; }
            0xFF0F => { self.iflag = v; }
            0xFF10..=0xFF3F => { self.apu.write(addr, v); }
            0xFF40 => { self.lcdc = v; if v & 0x80 == 0 { self.ly = 0; self.ppu_clock = 0; self.ppu_mode = 0; } }
            0xFF41 => { self.stat = (self.stat & 0x07) | (v & 0x78); }
            0xFF42 => { self.scy = v; }
            0xFF43 => { self.scx = v; }
            0xFF44 => {}
            0xFF45 => { self.lyc = v; }
            0xFF46 => { self.dma(v); }
            0xFF47 => { self.bgp = v; }
            0xFF48 => { self.obp0 = v; }
            0xFF49 => { self.obp1 = v; }
            0xFF4A => { self.wy = v; }
            0xFF4B => { self.wx = v; }
            0xFF80..=0xFFFE => self.hram[a - 0xFF80] = v,
            0xFFFF => { self.ie = v; }
            _ => {}
        }
    }

    fn dma(&mut self, v: u8) {
        let base = (v as u16) << 8;
        for i in 0..0xA0u16 {
            let b = self.read8(base + i);
            self.oam[i as usize] = b;
        }
    }

    fn read16(&self, addr: u16) -> u16 {
        (self.read8(addr) as u16) | ((self.read8(addr.wrapping_add(1)) as u16) << 8)
    }
    fn write16(&mut self, addr: u16, v: u16) {
        self.write8(addr, (v & 0xFF) as u8);
        self.write8(addr.wrapping_add(1), (v >> 8) as u8);
    }

    fn read_joypad(&self) -> u8 {
        let mut r = self.p1 | 0xC0 | 0x0F;
        if self.p1 & 0x10 == 0 {
            // direction keys (bits 0..3 of buttons)
            if self.buttons & 0x01 != 0 { r &= !0x01; } // right
            if self.buttons & 0x02 != 0 { r &= !0x02; } // left
            if self.buttons & 0x04 != 0 { r &= !0x04; } // up
            if self.buttons & 0x08 != 0 { r &= !0x08; } // down
        }
        if self.p1 & 0x20 == 0 {
            if self.buttons & 0x10 != 0 { r &= !0x01; } // a
            if self.buttons & 0x20 != 0 { r &= !0x02; } // b
            if self.buttons & 0x40 != 0 { r &= !0x04; } // select
            if self.buttons & 0x80 != 0 { r &= !0x08; } // start
        }
        r
    }

    /// Advance PPU + timer by `cycles` T-states and gather interrupts.
    fn tick(&mut self, cycles: u32) {
        self.timer_step(cycles);
        self.ppu_step(cycles);
        self.apu.step(cycles);
    }

    /// Service a pending+enabled interrupt, if IME. Returns cycles consumed.
    fn service_interrupts(&mut self) -> u32 {
        let pend = self.iflag & self.ie & 0x1F;
        if pend == 0 { return 0; }
        // any pending interrupt wakes HALT even if IME is off
        self.halted = false;
        if !self.ime { return 0; }
        let bit = pend.trailing_zeros();
        self.iflag &= !(1 << bit);
        self.ime = false;
        let vector = 0x40 + (bit as u16) * 8;
        let pc = self.pc;
        self.sp = self.sp.wrapping_sub(2);
        self.write16(self.sp, pc);
        self.pc = vector;
        20
    }

    fn step_frame(&mut self) {
        self.frame_ready = false;
        self.apu.reset_output();
        let mut budget: i64 = CYCLES_PER_FRAME as i64;
        // safety cap so a broken ROM can't spin forever in one call
        let mut guard = 2_000_000i64;
        while budget > 0 && guard > 0 && !self.frame_ready {
            let ic = self.service_interrupts();
            let c = if ic > 0 { ic } else { self.step() };
            self.tick(c);
            budget -= c as i64;
            guard -= 1;
        }
    }
}

static mut GB: Gb = Gb::new();

#[inline(always)]
fn gb() -> &'static mut Gb {
    unsafe { &mut *addr_of_mut!(GB) }
}

// ---------- C-ABI exports ----------

#[no_mangle]
pub extern "C" fn rom_buffer() -> *mut u8 {
    gb().rom.as_mut_ptr()
}

#[no_mangle]
pub extern "C" fn load_rom(len: u32) {
    let g = gb();
    g.rom_len = (len as usize).min(ROM_MAX);
    g.parse_header();
    g.reset();
}

#[no_mangle]
pub extern "C" fn reset() {
    gb().reset();
}

#[no_mangle]
pub extern "C" fn step_frame() {
    gb().step_frame();
}

#[no_mangle]
pub extern "C" fn frame_buffer() -> *const u8 {
    gb().fb.as_ptr()
}

#[no_mangle]
pub extern "C" fn frame_width() -> u32 { SCREEN_W as u32 }
#[no_mangle]
pub extern "C" fn frame_height() -> u32 { SCREEN_H as u32 }

#[no_mangle]
pub extern "C" fn set_buttons(mask: u32) {
    gb().buttons = mask as u8;
}

#[no_mangle]
pub extern "C" fn serial_ptr() -> *const u8 { gb().serial.as_ptr() }
#[no_mangle]
pub extern "C" fn serial_len() -> u32 { gb().serial_len as u32 }

// Audio: interleaved stereo f32 samples produced during the last step_frame().
#[no_mangle]
pub extern "C" fn audio_ptr() -> *const f32 { gb().apu.out.as_ptr() }
#[no_mangle]
pub extern "C" fn audio_len() -> u32 { gb().apu.out_len as u32 }

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    loop {}
}
