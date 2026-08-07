//! DIV / TIMA timer. DIV is the top byte of a 16-bit counter that ticks every
//! T-cycle; TIMA increments on the falling edge of a DIV bit selected by TAC.
use crate::Gb;

impl Gb {
    pub(crate) fn timer_step(&mut self, cycles: u32) {
        let bit = match self.tac & 0x03 { 0 => 9, 1 => 3, 2 => 5, _ => 7 };
        for _ in 0..cycles {
            let old = self.div;
            self.div = self.div.wrapping_add(1);
            if self.tac & 0x04 != 0 {
                let old_b = (old >> bit) & 1;
                let new_b = (self.div >> bit) & 1;
                if old_b == 1 && new_b == 0 {
                    let (t, ov) = self.tima.overflowing_add(1);
                    if ov {
                        self.tima = self.tma;
                        self.iflag |= 0x04; // timer interrupt
                    } else {
                        self.tima = t;
                    }
                }
            }
        }
    }
}
