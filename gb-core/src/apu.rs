//! Game Boy APU: two pulse channels (ch1 with sweep), a wave channel, and a
//! noise channel, a 512 Hz frame sequencer, and a downsampler that emits stereo
//! f32 samples into an output buffer JS drains each frame.

const DUTY: [[u8; 8]; 4] = [
    [0, 0, 0, 0, 0, 0, 0, 1],
    [1, 0, 0, 0, 0, 0, 0, 1],
    [1, 0, 0, 0, 0, 1, 1, 1],
    [0, 1, 1, 1, 1, 1, 1, 0],
];
const NOISE_DIV: [u32; 8] = [8, 16, 32, 48, 64, 80, 96, 112];

pub const SAMPLE_RATE: f32 = 48000.0;
const CPU_HZ: f32 = 4194304.0;
const CYCLES_PER_SAMPLE: f32 = CPU_HZ / SAMPLE_RATE;
pub const AUDIO_CAP: usize = 4096 * 2; // stereo interleaved

#[derive(Clone, Copy)]
struct Pulse {
    enabled: bool,
    dac: bool,
    duty: u8,
    pos: u8,
    timer: i32,
    freq: u16,
    len: u16,
    len_en: bool,
    env_init: u8,
    env_dir: bool,
    env_period: u8,
    env_timer: u8,
    vol: u8,
    // sweep (ch1 only)
    sw_period: u8,
    sw_dir: bool,
    sw_shift: u8,
    sw_timer: u8,
    sw_on: bool,
    sw_shadow: u16,
}
impl Pulse {
    const fn new() -> Pulse {
        Pulse { enabled: false, dac: false, duty: 0, pos: 0, timer: 0, freq: 0, len: 0, len_en: false,
            env_init: 0, env_dir: false, env_period: 0, env_timer: 0, vol: 0,
            sw_period: 0, sw_dir: false, sw_shift: 0, sw_timer: 0, sw_on: false, sw_shadow: 0 }
    }
    fn step(&mut self, cycles: i32) {
        self.timer -= cycles;
        while self.timer <= 0 {
            self.timer += ((2048 - self.freq as i32) * 4).max(1);
            self.pos = (self.pos + 1) & 7;
        }
    }
    fn out(&self) -> u8 {
        if self.enabled && self.dac && DUTY[self.duty as usize][self.pos as usize] != 0 { self.vol } else { 0 }
    }
    fn trigger(&mut self, sweep: bool) {
        self.enabled = self.dac;
        if self.len == 0 { self.len = 64; }
        self.timer = ((2048 - self.freq as i32) * 4).max(1);
        self.env_timer = if self.env_period == 0 { 8 } else { self.env_period };
        self.vol = self.env_init;
        if sweep {
            self.sw_shadow = self.freq;
            self.sw_timer = if self.sw_period == 0 { 8 } else { self.sw_period };
            self.sw_on = self.sw_period != 0 || self.sw_shift != 0;
            if self.sw_shift != 0 { self.sweep_calc(); }
        }
    }
    fn sweep_calc(&mut self) -> u16 {
        let mut n = self.sw_shadow >> self.sw_shift;
        n = if self.sw_dir { self.sw_shadow.wrapping_sub(n) } else { self.sw_shadow.wrapping_add(n) };
        if n > 2047 { self.enabled = false; }
        n
    }
    fn clock_sweep(&mut self) {
        if self.sw_timer > 0 { self.sw_timer -= 1; }
        if self.sw_timer == 0 {
            self.sw_timer = if self.sw_period == 0 { 8 } else { self.sw_period };
            if self.sw_on && self.sw_period != 0 {
                let n = self.sweep_calc();
                if n <= 2047 && self.sw_shift != 0 {
                    self.sw_shadow = n;
                    self.freq = n;
                    self.sweep_calc();
                }
            }
        }
    }
    fn clock_len(&mut self) {
        if self.len_en && self.len > 0 {
            self.len -= 1;
            if self.len == 0 { self.enabled = false; }
        }
    }
    fn clock_env(&mut self) {
        if self.env_period == 0 { return; }
        if self.env_timer > 0 { self.env_timer -= 1; }
        if self.env_timer == 0 {
            self.env_timer = self.env_period;
            if self.env_dir && self.vol < 15 { self.vol += 1; }
            else if !self.env_dir && self.vol > 0 { self.vol -= 1; }
        }
    }
}

#[derive(Clone, Copy)]
struct Wave {
    enabled: bool, dac: bool, timer: i32, freq: u16, len: u16, len_en: bool,
    vol_shift: u8, pos: u8, sample: u8, ram: [u8; 16],
}
impl Wave {
    const fn new() -> Wave { Wave { enabled: false, dac: false, timer: 0, freq: 0, len: 0, len_en: false, vol_shift: 0, pos: 0, sample: 0, ram: [0; 16] } }
    fn step(&mut self, cycles: i32) {
        self.timer -= cycles;
        while self.timer <= 0 {
            self.timer += ((2048 - self.freq as i32) * 2).max(1);
            self.pos = (self.pos + 1) & 31;
            let byte = self.ram[(self.pos / 2) as usize];
            self.sample = if self.pos & 1 == 0 { byte >> 4 } else { byte & 0x0F };
        }
    }
    fn out(&self) -> u8 {
        if !self.enabled || !self.dac { return 0; }
        match self.vol_shift { 0 => 0, 1 => self.sample, 2 => self.sample >> 1, _ => self.sample >> 2 }
    }
    fn trigger(&mut self) {
        self.enabled = self.dac;
        if self.len == 0 { self.len = 256; }
        self.timer = ((2048 - self.freq as i32) * 2).max(1);
        self.pos = 0;
    }
    fn clock_len(&mut self) { if self.len_en && self.len > 0 { self.len -= 1; if self.len == 0 { self.enabled = false; } } }
}

#[derive(Clone, Copy)]
struct Noise {
    enabled: bool, dac: bool, timer: i32, len: u16, len_en: bool,
    env_init: u8, env_dir: bool, env_period: u8, env_timer: u8, vol: u8,
    lfsr: u16, width7: bool, div_code: u8, shift: u8,
}
impl Noise {
    const fn new() -> Noise { Noise { enabled: false, dac: false, timer: 0, len: 0, len_en: false, env_init: 0, env_dir: false, env_period: 0, env_timer: 0, vol: 0, lfsr: 0x7FFF, width7: false, div_code: 0, shift: 0 } }
    fn period(&self) -> i32 { (NOISE_DIV[self.div_code as usize] << self.shift) as i32 }
    fn step(&mut self, cycles: i32) {
        self.timer -= cycles;
        while self.timer <= 0 {
            self.timer += self.period().max(1);
            let b = (self.lfsr & 1) ^ ((self.lfsr >> 1) & 1);
            self.lfsr >>= 1;
            self.lfsr |= b << 14;
            if self.width7 { self.lfsr = (self.lfsr & !0x40) | (b << 6); }
        }
    }
    fn out(&self) -> u8 { if self.enabled && self.dac && (self.lfsr & 1) == 0 { self.vol } else { 0 } }
    fn trigger(&mut self) {
        self.enabled = self.dac;
        if self.len == 0 { self.len = 64; }
        self.timer = self.period().max(1);
        self.env_timer = if self.env_period == 0 { 8 } else { self.env_period };
        self.vol = self.env_init;
        self.lfsr = 0x7FFF;
    }
    fn clock_len(&mut self) { if self.len_en && self.len > 0 { self.len -= 1; if self.len == 0 { self.enabled = false; } } }
    fn clock_env(&mut self) {
        if self.env_period == 0 { return; }
        if self.env_timer > 0 { self.env_timer -= 1; }
        if self.env_timer == 0 {
            self.env_timer = self.env_period;
            if self.env_dir && self.vol < 15 { self.vol += 1; } else if !self.env_dir && self.vol > 0 { self.vol -= 1; }
        }
    }
}

pub struct Apu {
    ch1: Pulse, ch2: Pulse, ch3: Wave, ch4: Noise,
    power: bool,
    nr50: u8, nr51: u8,
    fs_counter: i32, fs_step: u8,
    sample_counter: f32,
    pub out: [f32; AUDIO_CAP],
    pub out_len: usize,
}

impl Apu {
    pub const fn new() -> Apu {
        Apu { ch1: Pulse::new(), ch2: Pulse::new(), ch3: Wave::new(), ch4: Noise::new(),
            power: false, nr50: 0, nr51: 0, fs_counter: 0, fs_step: 0, sample_counter: 0.0,
            out: [0.0; AUDIO_CAP], out_len: 0 }
    }

    pub fn reset_output(&mut self) { self.out_len = 0; }

    pub fn step(&mut self, cycles: u32) {
        if !self.power {
            // still advance the sampler so the buffer stays time-aligned (silence)
            self.gen_samples(cycles, true);
            return;
        }
        let c = cycles as i32;
        self.ch1.step(c);
        self.ch2.step(c);
        self.ch3.step(c);
        self.ch4.step(c);

        self.fs_counter += c;
        while self.fs_counter >= 8192 {
            self.fs_counter -= 8192;
            match self.fs_step {
                0 | 4 => { self.len_all(); }
                2 | 6 => { self.len_all(); self.ch1.clock_sweep(); }
                7 => { self.ch1.clock_env(); self.ch2.clock_env(); self.ch4.clock_env(); }
                _ => {}
            }
            self.fs_step = (self.fs_step + 1) & 7;
        }
        self.gen_samples(cycles, false);
    }

    fn len_all(&mut self) { self.ch1.clock_len(); self.ch2.clock_len(); self.ch3.clock_len(); self.ch4.clock_len(); }

    fn gen_samples(&mut self, cycles: u32, silent: bool) {
        self.sample_counter += cycles as f32;
        while self.sample_counter >= CYCLES_PER_SAMPLE {
            self.sample_counter -= CYCLES_PER_SAMPLE;
            if self.out_len + 2 > AUDIO_CAP { return; }
            let (l, r) = if silent { (0.0, 0.0) } else { self.mix() };
            self.out[self.out_len] = l;
            self.out[self.out_len + 1] = r;
            self.out_len += 2;
        }
    }

    fn dac(v: u8) -> f32 { (v as f32) / 7.5 - 1.0 }

    fn mix(&self) -> (f32, f32) {
        let o = [
            (self.ch1.dac, Apu::dac(self.ch1.out())),
            (self.ch2.dac, Apu::dac(self.ch2.out())),
            (self.ch3.dac, Apu::dac(self.ch3.out())),
            (self.ch4.dac, Apu::dac(self.ch4.out())),
        ];
        let mut l = 0.0f32;
        let mut r = 0.0f32;
        for i in 0..4 {
            if !o[i].0 { continue; }
            if self.nr51 & (0x10 << i) != 0 { l += o[i].1; }
            if self.nr51 & (0x01 << i) != 0 { r += o[i].1; }
        }
        let lv = ((self.nr50 >> 4) & 7) as f32 + 1.0;
        let rv = (self.nr50 & 7) as f32 + 1.0;
        // /4 channels, /8 max master
        (l * lv / 32.0, r * rv / 32.0)
    }

    pub fn read(&self, addr: u16) -> u8 {
        match addr {
            0xFF26 => {
                let mut v = if self.power { 0x80 } else { 0 } | 0x70;
                if self.ch1.enabled { v |= 1; }
                if self.ch2.enabled { v |= 2; }
                if self.ch3.enabled { v |= 4; }
                if self.ch4.enabled { v |= 8; }
                v
            }
            0xFF24 => self.nr50,
            0xFF25 => self.nr51,
            0xFF30..=0xFF3F => self.ch3.ram[(addr - 0xFF30) as usize],
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, addr: u16, v: u8) {
        if !self.power && addr != 0xFF26 && !(0xFF30..=0xFF3F).contains(&addr) {
            return; // when powered off, only NR52 + wave RAM are writable
        }
        match addr {
            0xFF10 => { self.ch1.sw_period = (v >> 4) & 7; self.ch1.sw_dir = v & 8 != 0; self.ch1.sw_shift = v & 7; }
            0xFF11 => { self.ch1.duty = v >> 6; self.ch1.len = 64 - (v & 0x3F) as u16; }
            0xFF12 => { self.ch1.env_init = v >> 4; self.ch1.env_dir = v & 8 != 0; self.ch1.env_period = v & 7; self.ch1.dac = v & 0xF8 != 0; if !self.ch1.dac { self.ch1.enabled = false; } }
            0xFF13 => { self.ch1.freq = (self.ch1.freq & 0x700) | v as u16; }
            0xFF14 => { self.ch1.freq = (self.ch1.freq & 0xFF) | (((v & 7) as u16) << 8); self.ch1.len_en = v & 0x40 != 0; if v & 0x80 != 0 { self.ch1.trigger(true); } }

            0xFF16 => { self.ch2.duty = v >> 6; self.ch2.len = 64 - (v & 0x3F) as u16; }
            0xFF17 => { self.ch2.env_init = v >> 4; self.ch2.env_dir = v & 8 != 0; self.ch2.env_period = v & 7; self.ch2.dac = v & 0xF8 != 0; if !self.ch2.dac { self.ch2.enabled = false; } }
            0xFF18 => { self.ch2.freq = (self.ch2.freq & 0x700) | v as u16; }
            0xFF19 => { self.ch2.freq = (self.ch2.freq & 0xFF) | (((v & 7) as u16) << 8); self.ch2.len_en = v & 0x40 != 0; if v & 0x80 != 0 { self.ch2.trigger(false); } }

            0xFF1A => { self.ch3.dac = v & 0x80 != 0; if !self.ch3.dac { self.ch3.enabled = false; } }
            0xFF1B => { self.ch3.len = 256 - v as u16; }
            0xFF1C => { self.ch3.vol_shift = (v >> 5) & 3; }
            0xFF1D => { self.ch3.freq = (self.ch3.freq & 0x700) | v as u16; }
            0xFF1E => { self.ch3.freq = (self.ch3.freq & 0xFF) | (((v & 7) as u16) << 8); self.ch3.len_en = v & 0x40 != 0; if v & 0x80 != 0 { self.ch3.trigger(); } }

            0xFF20 => { self.ch4.len = 64 - (v & 0x3F) as u16; }
            0xFF21 => { self.ch4.env_init = v >> 4; self.ch4.env_dir = v & 8 != 0; self.ch4.env_period = v & 7; self.ch4.dac = v & 0xF8 != 0; if !self.ch4.dac { self.ch4.enabled = false; } }
            0xFF22 => { self.ch4.shift = v >> 4; self.ch4.width7 = v & 8 != 0; self.ch4.div_code = v & 7; }
            0xFF23 => { self.ch4.len_en = v & 0x40 != 0; if v & 0x80 != 0 { self.ch4.trigger(); } }

            0xFF24 => { self.nr50 = v; }
            0xFF25 => { self.nr51 = v; }
            0xFF26 => {
                let on = v & 0x80 != 0;
                if !on && self.power {
                    // power off: clear everything
                    let ram = self.ch3.ram;
                    *self = Apu::new();
                    self.ch3.ram = ram;
                } else if on && !self.power {
                    self.power = true;
                    self.fs_step = 0;
                }
                self.power = on;
            }
            0xFF30..=0xFF3F => { self.ch3.ram[(addr - 0xFF30) as usize] = v; }
            _ => {}
        }
    }
}
