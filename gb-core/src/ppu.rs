//! Scanline PPU: OAM(2) → transfer(3) → hblank(0) per line, vblank(1) for
//! lines 144..153. Renders background, window, and sprites into an RGBA buffer.
use crate::{Gb, SCREEN_W};

// A soft green DMG LCD palette (shade 0 = lightest).
const SHADES: [[u8; 3]; 4] = [
    [224, 248, 208],
    [136, 192, 112],
    [52, 104, 86],
    [8, 24, 32],
];

impl Gb {
    pub(crate) fn ppu_step(&mut self, cycles: u32) {
        if self.lcdc & 0x80 == 0 {
            return;
        }
        self.ppu_clock += cycles;
        match self.ppu_mode {
            2 => {
                if self.ppu_clock >= 80 {
                    self.ppu_clock -= 80;
                    self.set_mode(3);
                }
            }
            3 => {
                if self.ppu_clock >= 172 {
                    self.ppu_clock -= 172;
                    self.render_scanline();
                    self.set_mode(0);
                }
            }
            0 => {
                if self.ppu_clock >= 204 {
                    self.ppu_clock -= 204;
                    self.ly += 1;
                    self.check_lyc();
                    if self.ly == 144 {
                        self.set_mode(1);
                        self.iflag |= 0x01; // vblank
                        self.frame_ready = true;
                    } else {
                        self.set_mode(2);
                    }
                }
            }
            1 => {
                if self.ppu_clock >= 456 {
                    self.ppu_clock -= 456;
                    self.ly += 1;
                    if self.ly > 153 {
                        self.ly = 0;
                        self.check_lyc();
                        self.set_mode(2);
                    } else {
                        self.check_lyc();
                    }
                }
            }
            _ => {}
        }
    }

    fn set_mode(&mut self, m: u8) {
        self.ppu_mode = m;
        self.stat = (self.stat & !0x03) | m;
        let src = match m {
            0 => 0x08,
            1 => 0x10,
            2 => 0x20,
            _ => 0,
        };
        if self.stat & src != 0 {
            self.iflag |= 0x02;
        }
    }

    fn check_lyc(&mut self) {
        if self.ly == self.lyc {
            self.stat |= 0x04;
            if self.stat & 0x40 != 0 {
                self.iflag |= 0x02;
            }
        } else {
            self.stat &= !0x04;
        }
    }

    #[inline]
    fn put_px(&mut self, x: usize, y: usize, shade: u8) {
        let c = SHADES[(shade & 3) as usize];
        let i = (y * SCREEN_W + x) * 4;
        self.fb[i] = c[0];
        self.fb[i + 1] = c[1];
        self.fb[i + 2] = c[2];
        self.fb[i + 3] = 255;
    }

    #[inline]
    fn vram_at(&self, addr: u16) -> u8 {
        self.vram[(addr - 0x8000) as usize]
    }

    fn render_scanline(&mut self) {
        let ly = self.ly as usize;
        if ly >= 144 {
            return;
        }
        let mut bg_idx = [0u8; SCREEN_W]; // background colour index (0..3) per pixel

        // ---- background ----
        if self.lcdc & 0x01 != 0 {
            let map_base: u16 = if self.lcdc & 0x08 != 0 { 0x9C00 } else { 0x9800 };
            let signed = self.lcdc & 0x10 == 0;
            let y = (self.scy as usize + ly) & 0xFF;
            let tile_row = (y / 8) as u16;
            let line_in_tile = (y % 8) as u16;
            for x in 0..SCREEN_W {
                let sx = (self.scx as usize + x) & 0xFF;
                let tile_col = (sx / 8) as u16;
                let tile_num = self.vram_at(map_base + tile_row * 32 + tile_col);
                let tile_addr = if signed {
                    (0x9000i32 + (tile_num as i8 as i32) * 16) as u16
                } else {
                    0x8000 + (tile_num as u16) * 16
                };
                let lo = self.vram_at(tile_addr + line_in_tile * 2);
                let hi = self.vram_at(tile_addr + line_in_tile * 2 + 1);
                let bit = 7 - (sx % 8);
                let idx = ((hi >> bit) & 1) << 1 | ((lo >> bit) & 1);
                bg_idx[x] = idx;
                let shade = (self.bgp >> (idx * 2)) & 3;
                self.put_px(x, ly, shade);
            }
        } else {
            for x in 0..SCREEN_W {
                self.put_px(x, ly, 0);
            }
        }

        // ---- window ----
        if self.lcdc & 0x20 != 0 && self.wy as usize <= ly && self.wx <= 166 {
            let map_base: u16 = if self.lcdc & 0x40 != 0 { 0x9C00 } else { 0x9800 };
            let signed = self.lcdc & 0x10 == 0;
            let wline = ly - self.wy as usize;
            let tile_row = (wline / 8) as u16;
            let line_in_tile = (wline % 8) as u16;
            let wx0 = self.wx as isize - 7;
            for x in 0..SCREEN_W {
                let wx_in = x as isize - wx0;
                if wx_in < 0 {
                    continue;
                }
                let tile_col = (wx_in as usize / 8) as u16;
                let tile_num = self.vram_at(map_base + tile_row * 32 + tile_col);
                let tile_addr = if signed {
                    (0x9000i32 + (tile_num as i8 as i32) * 16) as u16
                } else {
                    0x8000 + (tile_num as u16) * 16
                };
                let lo = self.vram_at(tile_addr + line_in_tile * 2);
                let hi = self.vram_at(tile_addr + line_in_tile * 2 + 1);
                let bit = 7 - (wx_in as usize % 8);
                let idx = ((hi >> bit) & 1) << 1 | ((lo >> bit) & 1);
                bg_idx[x] = idx;
                let shade = (self.bgp >> (idx * 2)) & 3;
                self.put_px(x, ly, shade);
            }
        }

        // ---- sprites ----
        if self.lcdc & 0x02 != 0 {
            let big = self.lcdc & 0x04 != 0;
            let height: i32 = if big { 16 } else { 8 };
            let mut drawn = 0;
            // OAM order gives priority (lower index wins) on DMG for overlapping.
            for s in 0..40 {
                if drawn >= 10 {
                    break;
                }
                let o = s * 4;
                let sy = self.oam[o] as i32 - 16;
                let sx = self.oam[o + 1] as i32 - 8;
                let mut tile = self.oam[o + 2] as u16;
                let attr = self.oam[o + 3];
                let row = ly as i32 - sy;
                if row < 0 || row >= height {
                    continue;
                }
                drawn += 1;
                if big {
                    tile &= 0xFE;
                }
                let yflip = attr & 0x40 != 0;
                let xflip = attr & 0x20 != 0;
                let pal = if attr & 0x10 != 0 { self.obp1 } else { self.obp0 };
                let behind = attr & 0x80 != 0;
                let line = if yflip { (height - 1 - row) as u16 } else { row as u16 };
                let tile_addr = 0x8000 + tile * 16 + line * 2;
                let lo = self.vram_at(tile_addr);
                let hi = self.vram_at(tile_addr + 1);
                for px in 0..8i32 {
                    let x = sx + px;
                    if x < 0 || x >= SCREEN_W as i32 {
                        continue;
                    }
                    let bit = if xflip { px } else { 7 - px } as u8;
                    let idx = ((hi >> bit) & 1) << 1 | ((lo >> bit) & 1);
                    if idx == 0 {
                        continue; // transparent
                    }
                    if behind && bg_idx[x as usize] != 0 {
                        continue; // bg priority
                    }
                    let shade = (pal >> (idx * 2)) & 3;
                    self.put_px(x as usize, ly, shade);
                }
            }
        }
    }
}
