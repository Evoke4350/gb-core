//! LR35082 (Game Boy CPU) — fetch/decode/execute for one instruction, plus the
//! CB-prefixed table. Cycle counts are in T-states.
use crate::Gb;

const FZ: u8 = 0x80;
const FN: u8 = 0x40;
const FH: u8 = 0x20;
const FC: u8 = 0x10;

impl Gb {
    // ---- register pairs ----
    fn hl(&self) -> u16 { (self.h as u16) << 8 | self.l as u16 }
    fn bc(&self) -> u16 { (self.b as u16) << 8 | self.c as u16 }
    fn de(&self) -> u16 { (self.d as u16) << 8 | self.e as u16 }
    fn af(&self) -> u16 { (self.a as u16) << 8 | (self.f & 0xF0) as u16 }
    fn set_hl(&mut self, v: u16) { self.h = (v >> 8) as u8; self.l = v as u8; }
    fn set_bc(&mut self, v: u16) { self.b = (v >> 8) as u8; self.c = v as u8; }
    fn set_de(&mut self, v: u16) { self.d = (v >> 8) as u8; self.e = v as u8; }
    fn set_af(&mut self, v: u16) { self.a = (v >> 8) as u8; self.f = (v as u8) & 0xF0; }

    fn flag(&self, m: u8) -> bool { self.f & m != 0 }
    fn set_flags(&mut self, z: bool, n: bool, h: bool, c: bool) {
        self.f = (z as u8) << 7 | (n as u8) << 6 | (h as u8) << 5 | (c as u8) << 4;
    }

    fn fetch(&mut self) -> u8 {
        let v = self.read8(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }
    fn fetch16(&mut self) -> u16 {
        let lo = self.fetch() as u16;
        let hi = self.fetch() as u16;
        hi << 8 | lo
    }
    fn push(&mut self, v: u16) {
        self.sp = self.sp.wrapping_sub(2);
        self.write16(self.sp, v);
    }
    fn pop(&mut self) -> u16 {
        let v = self.read16(self.sp);
        self.sp = self.sp.wrapping_add(2);
        v
    }

    // register file index: 0 B,1 C,2 D,3 E,4 H,5 L,6 (HL),7 A
    fn get_r(&mut self, i: u8) -> u8 {
        match i {
            0 => self.b, 1 => self.c, 2 => self.d, 3 => self.e,
            4 => self.h, 5 => self.l, 6 => { let a = self.hl(); self.read8(a) }, _ => self.a,
        }
    }
    fn set_r(&mut self, i: u8, v: u8) {
        match i {
            0 => self.b = v, 1 => self.c = v, 2 => self.d = v, 3 => self.e = v,
            4 => self.h = v, 5 => self.l = v, 6 => { let a = self.hl(); self.write8(a, v); }, _ => self.a = v,
        }
    }

    // ---- 8-bit ALU on A ----
    fn add8(&mut self, v: u8) {
        let a = self.a; let r = a.wrapping_add(v);
        self.set_flags(r == 0, false, (a & 0xF) + (v & 0xF) > 0xF, a as u16 + v as u16 > 0xFF);
        self.a = r;
    }
    fn adc8(&mut self, v: u8) {
        let c = self.flag(FC) as u8; let a = self.a; let r = a.wrapping_add(v).wrapping_add(c);
        self.set_flags(r == 0, false, (a & 0xF) + (v & 0xF) + c > 0xF, a as u16 + v as u16 + c as u16 > 0xFF);
        self.a = r;
    }
    fn sub8(&mut self, v: u8) {
        let a = self.a; let r = a.wrapping_sub(v);
        self.set_flags(r == 0, true, (a & 0xF) < (v & 0xF), (a as u16) < (v as u16));
        self.a = r;
    }
    fn sbc8(&mut self, v: u8) {
        let c = self.flag(FC) as u8; let a = self.a; let r = a.wrapping_sub(v).wrapping_sub(c);
        self.set_flags(r == 0, true, (a & 0xF) as i16 - (v & 0xF) as i16 - (c as i16) < 0,
            (a as i16 - v as i16 - c as i16) < 0);
        self.a = r;
    }
    fn and8(&mut self, v: u8) { self.a &= v; let z = self.a == 0; self.set_flags(z, false, true, false); }
    fn or8(&mut self, v: u8) { self.a |= v; let z = self.a == 0; self.set_flags(z, false, false, false); }
    fn xor8(&mut self, v: u8) { self.a ^= v; let z = self.a == 0; self.set_flags(z, false, false, false); }
    fn cp8(&mut self, v: u8) {
        let a = self.a; let r = a.wrapping_sub(v);
        self.set_flags(r == 0, true, (a & 0xF) < (v & 0xF), (a as u16) < (v as u16));
    }
    fn inc8(&mut self, v: u8) -> u8 {
        let r = v.wrapping_add(1); let c = self.flag(FC);
        self.set_flags(r == 0, false, (v & 0xF) + 1 > 0xF, c); r
    }
    fn dec8(&mut self, v: u8) -> u8 {
        let r = v.wrapping_sub(1); let c = self.flag(FC);
        self.set_flags(r == 0, true, (v & 0xF) == 0, c); r
    }
    fn add_hl(&mut self, v: u16) {
        let hl = self.hl(); let r = hl.wrapping_add(v);
        let h = (hl & 0xFFF) + (v & 0xFFF) > 0xFFF;
        let c = hl as u32 + v as u32 > 0xFFFF;
        self.f = (self.f & FZ) | ((h as u8) << 5) | ((c as u8) << 4);
        self.set_hl(r);
    }

    // ---- rotates/shifts (CB core; also reused by RLCA etc.) ----
    fn rlc(&mut self, v: u8) -> u8 { let c = v >> 7; let r = (v << 1) | c; self.set_flags(r == 0, false, false, c != 0); r }
    fn rrc(&mut self, v: u8) -> u8 { let c = v & 1; let r = (v >> 1) | (c << 7); self.set_flags(r == 0, false, false, c != 0); r }
    fn rl(&mut self, v: u8) -> u8 { let old = self.flag(FC) as u8; let c = v >> 7; let r = (v << 1) | old; self.set_flags(r == 0, false, false, c != 0); r }
    fn rr(&mut self, v: u8) -> u8 { let old = self.flag(FC) as u8; let c = v & 1; let r = (v >> 1) | (old << 7); self.set_flags(r == 0, false, false, c != 0); r }
    fn sla(&mut self, v: u8) -> u8 { let c = v >> 7; let r = v << 1; self.set_flags(r == 0, false, false, c != 0); r }
    fn sra(&mut self, v: u8) -> u8 { let c = v & 1; let r = (v >> 1) | (v & 0x80); self.set_flags(r == 0, false, false, c != 0); r }
    fn srl(&mut self, v: u8) -> u8 { let c = v & 1; let r = v >> 1; self.set_flags(r == 0, false, false, c != 0); r }
    fn swap(&mut self, v: u8) -> u8 { let r = (v >> 4) | (v << 4); self.set_flags(r == 0, false, false, false); r }

    fn jr(&mut self, taken: bool) -> u32 {
        let off = self.fetch() as i8 as i16;
        if taken { self.pc = (self.pc as i16).wrapping_add(off) as u16; 12 } else { 8 }
    }

    /// Execute one instruction; returns T-cycles.
    pub(crate) fn step(&mut self) -> u32 {
        if self.ime_pending { self.ime = true; self.ime_pending = false; }
        if self.halted { return 4; }
        let op = self.fetch();
        match op {
            0x00 => 4,
            0x10 => { self.fetch(); 4 } // STOP (treat as NOP, consume operand)
            0x76 => { self.halted = true; 4 } // HALT

            // LD rr,d16
            0x01 => { let v = self.fetch16(); self.set_bc(v); 12 }
            0x11 => { let v = self.fetch16(); self.set_de(v); 12 }
            0x21 => { let v = self.fetch16(); self.set_hl(v); 12 }
            0x31 => { self.sp = self.fetch16(); 12 }

            // LD (rr),A / A,(rr)
            0x02 => { let a = self.bc(); self.write8(a, self.a); 8 }
            0x12 => { let a = self.de(); self.write8(a, self.a); 8 }
            0x22 => { let a = self.hl(); self.write8(a, self.a); self.set_hl(a.wrapping_add(1)); 8 }
            0x32 => { let a = self.hl(); self.write8(a, self.a); self.set_hl(a.wrapping_sub(1)); 8 }
            0x0A => { let a = self.bc(); self.a = self.read8(a); 8 }
            0x1A => { let a = self.de(); self.a = self.read8(a); 8 }
            0x2A => { let a = self.hl(); self.a = self.read8(a); self.set_hl(a.wrapping_add(1)); 8 }
            0x3A => { let a = self.hl(); self.a = self.read8(a); self.set_hl(a.wrapping_sub(1)); 8 }

            // INC/DEC rr
            0x03 => { let v = self.bc().wrapping_add(1); self.set_bc(v); 8 }
            0x13 => { let v = self.de().wrapping_add(1); self.set_de(v); 8 }
            0x23 => { let v = self.hl().wrapping_add(1); self.set_hl(v); 8 }
            0x33 => { self.sp = self.sp.wrapping_add(1); 8 }
            0x0B => { let v = self.bc().wrapping_sub(1); self.set_bc(v); 8 }
            0x1B => { let v = self.de().wrapping_sub(1); self.set_de(v); 8 }
            0x2B => { let v = self.hl().wrapping_sub(1); self.set_hl(v); 8 }
            0x3B => { self.sp = self.sp.wrapping_sub(1); 8 }

            // INC/DEC r
            0x04 | 0x0C | 0x14 | 0x1C | 0x24 | 0x2C | 0x34 | 0x3C => {
                let i = (op >> 3) & 7; let v = self.get_r(i); let r = self.inc8(v); self.set_r(i, r);
                if i == 6 { 12 } else { 4 }
            }
            0x05 | 0x0D | 0x15 | 0x1D | 0x25 | 0x2D | 0x35 | 0x3D => {
                let i = (op >> 3) & 7; let v = self.get_r(i); let r = self.dec8(v); self.set_r(i, r);
                if i == 6 { 12 } else { 4 }
            }

            // LD r,d8
            0x06 | 0x0E | 0x16 | 0x1E | 0x26 | 0x2E | 0x36 | 0x3E => {
                let i = (op >> 3) & 7; let v = self.fetch(); self.set_r(i, v);
                if i == 6 { 12 } else { 8 }
            }

            // rotates on A
            0x07 => { let r = self.rlc(self.a); self.a = r; self.f &= !FZ; 4 }
            0x0F => { let r = self.rrc(self.a); self.a = r; self.f &= !FZ; 4 }
            0x17 => { let r = self.rl(self.a); self.a = r; self.f &= !FZ; 4 }
            0x1F => { let r = self.rr(self.a); self.a = r; self.f &= !FZ; 4 }

            0x08 => { let a = self.fetch16(); self.write16(a, self.sp); 20 }
            0x09 => { let v = self.bc(); self.add_hl(v); 8 }
            0x19 => { let v = self.de(); self.add_hl(v); 8 }
            0x29 => { let v = self.hl(); self.add_hl(v); 8 }
            0x39 => { let v = self.sp; self.add_hl(v); 8 }

            0x18 => self.jr(true),
            0x20 => { let t = !self.flag(FZ); self.jr(t) }
            0x28 => { let t = self.flag(FZ); self.jr(t) }
            0x30 => { let t = !self.flag(FC); self.jr(t) }
            0x38 => { let t = self.flag(FC); self.jr(t) }

            0x27 => { self.daa(); 4 }
            0x2F => { self.a = !self.a; self.f |= FN | FH; 4 }
            0x37 => { self.f = (self.f & FZ) | FC; 4 }
            0x3F => { let c = !self.flag(FC); self.f = (self.f & FZ) | ((c as u8) << 4); 4 }

            // LD r,r' (0x40-0x7F, minus HALT already handled)
            0x40..=0x7F => {
                let dst = (op >> 3) & 7; let src = op & 7;
                let v = self.get_r(src); self.set_r(dst, v);
                if dst == 6 || src == 6 { 8 } else { 4 }
            }

            // ALU A,r (0x80-0xBF)
            0x80..=0xBF => {
                let src = op & 7; let v = self.get_r(src);
                match (op >> 3) & 7 {
                    0 => self.add8(v), 1 => self.adc8(v), 2 => self.sub8(v), 3 => self.sbc8(v),
                    4 => self.and8(v), 5 => self.xor8(v), 6 => self.or8(v), _ => self.cp8(v),
                }
                if src == 6 { 8 } else { 4 }
            }

            // 0xC0.. control/imm ALU/stack
            0xC6 => { let v = self.fetch(); self.add8(v); 8 }
            0xCE => { let v = self.fetch(); self.adc8(v); 8 }
            0xD6 => { let v = self.fetch(); self.sub8(v); 8 }
            0xDE => { let v = self.fetch(); self.sbc8(v); 8 }
            0xE6 => { let v = self.fetch(); self.and8(v); 8 }
            0xEE => { let v = self.fetch(); self.xor8(v); 8 }
            0xF6 => { let v = self.fetch(); self.or8(v); 8 }
            0xFE => { let v = self.fetch(); self.cp8(v); 8 }

            0xC1 => { let v = self.pop(); self.set_bc(v); 12 }
            0xD1 => { let v = self.pop(); self.set_de(v); 12 }
            0xE1 => { let v = self.pop(); self.set_hl(v); 12 }
            0xF1 => { let v = self.pop(); self.set_af(v); 12 }
            0xC5 => { let v = self.bc(); self.push(v); 16 }
            0xD5 => { let v = self.de(); self.push(v); 16 }
            0xE5 => { let v = self.hl(); self.push(v); 16 }
            0xF5 => { let v = self.af(); self.push(v); 16 }

            0xC3 => { self.pc = self.fetch16(); 16 }
            0xC2 => { let a = self.fetch16(); if !self.flag(FZ) { self.pc = a; 16 } else { 12 } }
            0xCA => { let a = self.fetch16(); if self.flag(FZ) { self.pc = a; 16 } else { 12 } }
            0xD2 => { let a = self.fetch16(); if !self.flag(FC) { self.pc = a; 16 } else { 12 } }
            0xDA => { let a = self.fetch16(); if self.flag(FC) { self.pc = a; 16 } else { 12 } }
            0xE9 => { self.pc = self.hl(); 4 }

            0xCD => { let a = self.fetch16(); let pc = self.pc; self.push(pc); self.pc = a; 24 }
            0xC4 => { let a = self.fetch16(); if !self.flag(FZ) { let pc = self.pc; self.push(pc); self.pc = a; 24 } else { 12 } }
            0xCC => { let a = self.fetch16(); if self.flag(FZ) { let pc = self.pc; self.push(pc); self.pc = a; 24 } else { 12 } }
            0xD4 => { let a = self.fetch16(); if !self.flag(FC) { let pc = self.pc; self.push(pc); self.pc = a; 24 } else { 12 } }
            0xDC => { let a = self.fetch16(); if self.flag(FC) { let pc = self.pc; self.push(pc); self.pc = a; 24 } else { 12 } }

            0xC9 => { self.pc = self.pop(); 16 }
            0xD9 => { self.pc = self.pop(); self.ime = true; 16 }
            0xC0 => { if !self.flag(FZ) { self.pc = self.pop(); 20 } else { 8 } }
            0xC8 => { if self.flag(FZ) { self.pc = self.pop(); 20 } else { 8 } }
            0xD0 => { if !self.flag(FC) { self.pc = self.pop(); 20 } else { 8 } }
            0xD8 => { if self.flag(FC) { self.pc = self.pop(); 20 } else { 8 } }

            0xC7 | 0xCF | 0xD7 | 0xDF | 0xE7 | 0xEF | 0xF7 | 0xFF => {
                let pc = self.pc; self.push(pc); self.pc = (op & 0x38) as u16; 16
            }

            0xE0 => { let a = 0xFF00 + self.fetch() as u16; self.write8(a, self.a); 12 }
            0xF0 => { let a = 0xFF00 + self.fetch() as u16; self.a = self.read8(a); 12 }
            0xE2 => { let a = 0xFF00 + self.c as u16; self.write8(a, self.a); 8 }
            0xF2 => { let a = 0xFF00 + self.c as u16; self.a = self.read8(a); 8 }
            0xEA => { let a = self.fetch16(); self.write8(a, self.a); 16 }
            0xFA => { let a = self.fetch16(); self.a = self.read8(a); 16 }

            0xE8 => { let r = self.add_sp_e8(); self.sp = r; 16 }
            0xF8 => { let r = self.add_sp_e8(); self.set_hl(r); 12 }
            0xF9 => { self.sp = self.hl(); 8 }

            0xF3 => { self.ime = false; self.ime_pending = false; 4 }
            0xFB => { self.ime_pending = true; 4 }

            0xCB => self.cb(),

            // undefined opcodes: treat as NOP
            _ => 4,
        }
    }

    fn add_sp_e8(&mut self) -> u16 {
        let e = self.fetch() as i8 as i16 as u16;
        let sp = self.sp;
        let h = (sp & 0xF) + (e & 0xF) > 0xF;
        let c = (sp & 0xFF) + (e & 0xFF) > 0xFF;
        self.set_flags(false, false, h, c);
        sp.wrapping_add(e)
    }

    fn daa(&mut self) {
        let mut a = self.a as u16;
        if !self.flag(FN) {
            if self.flag(FH) || (a & 0x0F) > 9 { a += 0x06; }
            if self.flag(FC) || a > 0x9F { a += 0x60; }
        } else {
            if self.flag(FH) { a = a.wrapping_sub(0x06) & 0xFF; }
            if self.flag(FC) { a = a.wrapping_sub(0x60); }
        }
        let carry = self.flag(FC) || (a & 0x100) != 0;
        self.a = a as u8;
        let z = self.a == 0;
        self.f = (self.f & FN) | ((z as u8) << 7) | ((carry as u8) << 4);
    }

    fn cb(&mut self) -> u32 {
        let op = self.fetch();
        let i = op & 7;
        let v = self.get_r(i);
        let cycles = if i == 6 { 16 } else { 8 };
        match op >> 3 {
            0 => { let r = self.rlc(v); self.set_r(i, r); cycles }
            1 => { let r = self.rrc(v); self.set_r(i, r); cycles }
            2 => { let r = self.rl(v); self.set_r(i, r); cycles }
            3 => { let r = self.rr(v); self.set_r(i, r); cycles }
            4 => { let r = self.sla(v); self.set_r(i, r); cycles }
            5 => { let r = self.sra(v); self.set_r(i, r); cycles }
            6 => { let r = self.swap(v); self.set_r(i, r); cycles }
            7 => { let r = self.srl(v); self.set_r(i, r); cycles }
            0x08..=0x0F => { // BIT b,r
                let b = (op >> 3) & 7; let z = v & (1 << b) == 0; let c = self.flag(FC);
                self.set_flags(z, false, true, c);
                if i == 6 { 12 } else { 8 }
            }
            0x10..=0x17 => { let b = (op >> 3) & 7; self.set_r(i, v & !(1 << b)); cycles } // RES
            _ => { let b = (op >> 3) & 7; self.set_r(i, v | (1 << b)); cycles } // SET (0x18..=0x1F)
        }
    }
}
