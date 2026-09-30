// SPDX-License-Identifier: GPL-2.0-or-later
//! The general-purpose SPI controller (GPSPI2, "FSPI") as a master.
//!
//! Register layout and reset values are from
//! `soc/esp32c3/register/soc/spi_reg.h`; signal numbers from
//! `soc/esp32c3/include/soc/gpio_sig_map.h`; how the Arduino core drives it
//! from `cores/esp32/esp32-hal-spi.c` (Arduino-ESP32 3.3.11), which is the
//! user-defined-transaction path with CPU-filled `W0..W15`.
//!
//! A transaction starts when `SPI_CMD.USR` is set and shifts
//! `SPI_MS_DLEN.MS_DATA_BITLEN + 1` bits out of the byte stream in `W0..W15`
//! (byte k is bits `8(k%4)..` of `W(k/4)`), most significant bit of each byte
//! first unless `SPI_CTRL.WR_BIT_ORDER` is set; with `USR_MISO` the bits read
//! back replace them in place. `USR` stays set until the last bit is done,
//! and then `TRANS_DONE` is raised.
//!
//! What reaches the pins goes through the GPIO matrix as signals, edge by
//! edge on the tick it happens: SCK (`FSPICLK`, 63), MOSI (`FSPID`, 65) and
//! CS0 (`FSPICS0`, 68). MISO (`FSPIQ`, 64) is read from the matrix's input
//! side on the tick of each sampling edge, so a part answering on the wire
//! within the run is heard.
//!
//! Model choices:
//! * The SPI clock is APB (80 MHz, two ticks) divided by `(CLKDIV_PRE + 1) ×
//!   (CLKCNT_N + 1)`, high for `CLKCNT_H + 1` of those counts, or APB itself
//!   with `CLK_EQU_SYSCLK`.
//! * Clock polarity is `SPI_MISC.CK_IDLE_EDGE`; the phase is that XOR
//!   `SPI_USER.CK_OUT_EDGE`, the way `spiSetDataMode` sets them: in phase 0
//!   data goes out half a period before the leading edge and is sampled on
//!   it, in phase 1 it goes out on the leading edge and is sampled on the
//!   trailing one.
//! * CS0 goes active half a period before the first bit and back after the
//!   last, unless `CS0_DIS`; `MASTER_CS_POL` bit 0 makes it active high.
//!   The command, address and dummy phases, the DMA and slave mode are not
//!   modelled (the Arduino core uses none of them), nor is the controller's
//!   interrupt line: the core polls `USR`.

use std::collections::VecDeque;

pub const BASE: u32 = 0x6002_4000;
/// `FSPICLK_OUT_IDX`, `FSPIQ_IN_IDX`, `FSPID_OUT_IDX`, `FSPICS0_OUT_IDX`.
pub const SIG_CLK: u32 = 63;
pub const SIG_Q: u32 = 64;
pub const SIG_D: u32 = 65;
pub const SIG_CS0: u32 = 68;

const CMD: u32 = 0x00;
const CTRL: u32 = 0x08;
const CLOCK: u32 = 0x0C;
const USER: u32 = 0x10;
const MS_DLEN: u32 = 0x1C;
const MISC: u32 = 0x20;
const DMA_INT_ENA: u32 = 0x34;
const DMA_INT_CLR: u32 = 0x38;
const DMA_INT_RAW: u32 = 0x3C;
const DMA_INT_ST: u32 = 0x40;
const W0: u32 = 0x98;
const WORDS: usize = 16;
const DATE: u32 = 0xF0;

const USR: u32 = 1 << 24;
const UPDATE: u32 = 1 << 23;
const WR_BIT_ORDER: u32 = 1 << 26;
const RD_BIT_ORDER: u32 = 1 << 25;
const CLK_EQU_SYSCLK: u32 = 1 << 31;
const CK_OUT_EDGE: u32 = 1 << 9;
const USR_MISO: u32 = 1 << 28;
const USR_MOSI: u32 = 1 << 27;
const CK_IDLE_EDGE: u32 = 1 << 29;
const CS0_DIS: u32 = 1 << 0;
const MASTER_CS_POL0: u32 = 1 << 7;
const TRANS_DONE: u32 = 1 << 12;

/// Every register's reset value, by offset, from the `default` of each
/// field in `spi_reg.h`.
const RESET: [(u32, u32); 17] = [
    (0x00, 0),
    (0x04, 0),
    (CTRL, 0x003C_0000),
    (CLOCK, 0x8000_3043),
    (USER, 0x8000_00C0),
    (0x14, 0xB841_0007),
    (0x18, 0x7800_0000),
    (MS_DLEN, 0),
    (MISC, 0x0000_003E),
    (0x24, 0),
    (0x28, 0),
    (0x2C, 0),
    (0x30, 0),
    (DMA_INT_ENA, 0),
    (0xE0, 0x0280_0000),
    (0xE4, 0),
    (0xE8, 0),
];
const DATE_VALUE: u32 = 0x0200_7220;

/// One thing the transaction does, at a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Cs(bool),
    Sck(bool),
    /// Put bit `n` on MOSI.
    Out(usize),
    /// Read MISO into bit `n`.
    Sample(usize),
    Done,
}

pub struct Spi2 {
    regs: [u32; 64],
    w: [u32; WORDS],
    /// The transaction in flight, in tick order.
    steps: VecDeque<(u64, Step)>,
    /// Bits read back so far, by bit number.
    rx: Vec<bool>,
    /// Output signal changes since the last collection: (tick, signal, level).
    edges: Vec<(u64, u32, bool)>,
    sck: bool,
    mosi: bool,
    cs: bool,
}

impl Default for Spi2 {
    fn default() -> Self {
        let mut regs = [0; 64];
        for (off, v) in RESET {
            regs[(off / 4) as usize] = v;
        }
        Spi2 {
            regs,
            w: [0; WORDS],
            steps: VecDeque::new(),
            rx: Vec::new(),
            edges: Vec::new(),
            sck: false,
            mosi: false,
            // FSPICS0 idles high, as the matrix starts it (`Gpio`).
            cs: true,
        }
    }
}

impl Spi2 {
    fn reg(&self, off: u32) -> u32 {
        self.regs[(off / 4) as usize]
    }

    pub fn busy(&self) -> bool {
        !self.steps.is_empty()
    }

    fn cpol(&self) -> bool {
        self.reg(MISC) & CK_IDLE_EDGE != 0
    }

    fn cpha(&self) -> bool {
        self.cpol() ^ (self.reg(USER) & CK_OUT_EDGE != 0)
    }

    /// Ticks in an SPI clock period, and in its first (active) half.
    fn period(&self) -> (u64, u64) {
        let c = self.reg(CLOCK);
        if c & CLK_EQU_SYSCLK != 0 {
            return (2, 1);
        }
        let pre = ((c >> 18) & 0xF) as u64 + 1;
        let n = ((c >> 12) & 0x3F) as u64 + 1;
        let h = ((c >> 6) & 0x3F) as u64 + 1;
        let period = 2 * pre * n;
        (period, (2 * pre * h).clamp(1, period - 1))
    }

    /// Bit `n` of the stream as it goes out: byte `n / 8`, most significant
    /// bit first unless the write order is LSB first.
    fn out_bit(&self, n: usize) -> bool {
        let byte = (self.w[n / 32] >> (8 * ((n / 8) % 4))) & 0xFF;
        let k = n % 8;
        let bit = if self.reg(CTRL) & WR_BIT_ORDER != 0 {
            k
        } else {
            7 - k
        };
        byte >> bit & 1 != 0
    }

    fn set_in_bit(&mut self, n: usize, v: bool) {
        let k = n % 8;
        let bit = if self.reg(CTRL) & RD_BIT_ORDER != 0 {
            k
        } else {
            7 - k
        };
        let shift = 8 * ((n / 8) % 4) + bit;
        let word = &mut self.w[n / 32];
        *word = (*word & !(1 << shift)) | (v as u32) << shift;
    }

    fn signal(&mut self, tick: u64, sig: u32, level: bool) {
        let cur = match sig {
            SIG_CLK => &mut self.sck,
            SIG_D => &mut self.mosi,
            _ => &mut self.cs,
        };
        if *cur != level {
            *cur = level;
            self.edges.push((tick, sig, level));
        }
    }

    /// Lay out the whole transaction from `now`.
    fn start(&mut self, now: u64) {
        let bits = ((self.reg(MS_DLEN) & 0x3_FFFF) as usize + 1).min(WORDS * 32);
        let (period, active) = self.period();
        let cpol = self.cpol();
        let cpha = self.cpha();
        let use_cs = self.reg(MISC) & CS0_DIS == 0;
        let cs_active = self.reg(MISC) & MASTER_CS_POL0 != 0;
        let mosi = self.reg(USER) & USR_MOSI != 0;
        let miso = self.reg(USER) & USR_MISO != 0;
        let half = period - active;
        let mut steps = Vec::new();
        // The clock starts from its idle level whatever it was left at.
        steps.push((now, Step::Sck(cpol)));
        if use_cs {
            steps.push((now, Step::Cs(cs_active)));
        }
        let first = now + half;
        for n in 0..bits {
            let lead = first + n as u64 * period;
            let trail = lead + active;
            if cpha {
                if mosi {
                    steps.push((lead, Step::Out(n)));
                }
                steps.push((lead, Step::Sck(!cpol)));
                if miso {
                    steps.push((trail, Step::Sample(n)));
                }
                steps.push((trail, Step::Sck(cpol)));
            } else {
                if mosi {
                    steps.push((lead - half, Step::Out(n)));
                }
                if miso {
                    steps.push((lead, Step::Sample(n)));
                }
                steps.push((lead, Step::Sck(!cpol)));
                steps.push((trail, Step::Sck(cpol)));
            }
        }
        let end = first + bits as u64 * period;
        if use_cs {
            steps.push((end, Step::Cs(!cs_active)));
        }
        steps.push((end, Step::Done));
        // Laid out in order already; a stable sort keeps same-tick steps as
        // listed should that ever change.
        steps.sort_by_key(|s| s.0);
        self.rx = vec![false; bits];
        self.steps = steps.into();
    }

    /// Carry out everything due by `now`. `miso` reads the level of the
    /// matrix's FSPIQ input at the moment of a sampling edge.
    pub fn update(&mut self, now: u64, mut miso: impl FnMut() -> bool) {
        while let Some(&(at, step)) = self.steps.front() {
            if at > now {
                break;
            }
            self.steps.pop_front();
            match step {
                Step::Cs(level) => self.signal(at, SIG_CS0, level),
                Step::Sck(level) => self.signal(at, SIG_CLK, level),
                Step::Out(n) => {
                    let bit = self.out_bit(n);
                    self.signal(at, SIG_D, bit);
                }
                Step::Sample(n) => self.rx[n] = miso(),
                Step::Done => {
                    if self.reg(USER) & USR_MISO != 0 {
                        for n in 0..self.rx.len() {
                            let v = self.rx[n];
                            self.set_in_bit(n, v);
                        }
                    }
                    self.regs[(CMD / 4) as usize] &= !USR;
                    self.regs[(DMA_INT_RAW / 4) as usize] |= TRANS_DONE;
                }
            }
        }
    }

    /// The tick of the next step of a transaction in flight.
    pub fn next_event(&self) -> u64 {
        self.steps.front().map_or(u64::MAX, |s| s.0)
    }

    /// Output signal changes since the last call: (tick, signal, level).
    pub fn take_edges(&mut self) -> Vec<(u64, u32, bool)> {
        std::mem::take(&mut self.edges)
    }

    pub fn read(&self, off: u32) -> Option<u32> {
        if off % 4 != 0 || off >= 0x100 {
            return None;
        }
        Some(match off {
            o if (W0..W0 + 4 * WORDS as u32).contains(&o) => self.w[((o - W0) / 4) as usize],
            DMA_INT_ST => self.reg(DMA_INT_RAW) & self.reg(DMA_INT_ENA),
            DMA_INT_CLR => 0,
            DATE => DATE_VALUE,
            o => self.regs[(o / 4) as usize],
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        if off % 4 != 0 || off >= 0x100 {
            return false;
        }
        match off {
            o if (W0..W0 + 4 * WORDS as u32).contains(&o) => {
                self.w[((o - W0) / 4) as usize] = v;
            }
            CMD => {
                // UPDATE takes the configuration at once and reads back 0.
                self.regs[(CMD / 4) as usize] = v & !UPDATE;
                if v & USR != 0 && !self.busy() {
                    self.start(now);
                }
            }
            DMA_INT_CLR => self.regs[(DMA_INT_RAW / 4) as usize] &= !v,
            DMA_INT_RAW | DMA_INT_ST | DATE => {}
            MISC => {
                self.regs[(MISC / 4) as usize] = v;
                // A new clock polarity shows at once on an idle bus.
                if !self.busy() {
                    self.signal(now, SIG_CLK, v & CK_IDLE_EDGE != 0);
                }
            }
            o => self.regs[(o / 4) as usize] = v,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Arduino core's set-up: `spiStartBus` then `spiSetDataMode`,
    /// `spiSetBitOrder` and a 1 MHz clock — 80 MHz / 80, and `CLKCNT_N` has
    /// only six bits, so `CLKDIV_PRE` 1 (÷ 2), `CLKCNT_N` 39, `CLKCNT_H` 19,
    /// `CLKCNT_L` 39.
    fn arduino_bus(mode: u8) -> Spi2 {
        let mut s = Spi2::default();
        s.write(USER, USR_MOSI | USR_MISO | 1, 0);
        let (idle, out) = match mode {
            0 => (false, false),
            1 => (false, true),
            2 => (true, true),
            _ => (true, false),
        };
        let misc = s.reg(MISC) & !CK_IDLE_EDGE | if idle { CK_IDLE_EDGE } else { 0 };
        s.write(MISC, misc, 0);
        let user = s.reg(USER) & !CK_OUT_EDGE | if out { CK_OUT_EDGE } else { 0 };
        s.write(USER, user, 0);
        s.write(CLOCK, 1 << 18 | 39 << 12 | 19 << 6 | 39, 0);
        s.take_edges();
        s
    }

    fn transfer_byte(s: &mut Spi2, byte: u8, at: u64) {
        s.write(MS_DLEN, 7, at);
        s.write(W0, byte as u32, at);
        s.write(CMD, UPDATE, at);
        s.write(CMD, USR, at);
    }

    /// Edges of one signal as (tick, level).
    fn of(edges: &[(u64, u32, bool)], sig: u32) -> Vec<(u64, bool)> {
        edges
            .iter()
            .filter(|e| e.1 == sig)
            .map(|e| (e.0, e.2))
            .collect()
    }

    #[test]
    fn registers_reset_to_the_header_defaults() {
        let s = Spi2::default();
        assert_eq!(s.read(CLOCK), Some(0x8000_3043));
        assert_eq!(s.read(MISC), Some(0x3E));
        assert_eq!(s.read(DATE), Some(0x0200_7220));
        assert_eq!(s.read(0x100), None);
    }

    #[test]
    fn a_mode0_byte_at_1_mhz_clocks_msb_first_and_takes_eight_microseconds() {
        let mut s = arduino_bus(0);
        transfer_byte(&mut s, 0xA5, 1000);
        assert!(s.busy());
        assert_eq!(s.read(CMD).unwrap() & (USR | UPDATE), USR);
        s.update(u64::MAX - 1, || false);
        assert_eq!(s.read(CMD).unwrap() & USR, 0);
        assert_eq!(s.read(DMA_INT_RAW).unwrap() & TRANS_DONE, TRANS_DONE);
        let e = s.take_edges();
        // A 160-tick period, high for 80. CS falls at 1000, the first
        // rising edge is half a period later, the last falling edge at
        // 1080 + 7·160 + 80 = 2280, and CS rises a half period after that.
        let sck = of(&e, SIG_CLK);
        assert_eq!(sck.len(), 16);
        assert_eq!(sck[0], (1080, true));
        assert_eq!(sck[1], (1160, false));
        assert_eq!(sck[15], (2280, false));
        assert_eq!(of(&e, SIG_CS0), [(1000, false), (2360, true)]);
        // 0xA5 = 1010_0101, each bit half a period before its rising edge;
        // repeated levels make no edge.
        assert_eq!(
            of(&e, SIG_D),
            [
                (1000, true),
                (1160, false),
                (1320, true),
                (1480, false),
                (1800, true),
                (1960, false),
                (2120, true)
            ]
        );
    }

    #[test]
    fn the_bits_read_back_are_what_miso_held_at_each_sampling_edge() {
        let mut s = arduino_bus(0);
        transfer_byte(&mut s, 0x00, 0);
        // MISO follows a pattern by time: high during bit 0, 2, 3 and 7's
        // rising edges (80, 400, 560, 1200).
        let high_at = [80u64, 400, 560, 1200];
        while s.busy() {
            let t = s.next_event();
            s.update(t, || high_at.contains(&t));
        }
        assert_eq!(s.read(W0).unwrap() & 0xFF, 0b1011_0001);
    }

    #[test]
    fn mode1_puts_data_out_on_the_leading_edge_and_samples_on_the_trailing() {
        let mut s = arduino_bus(1);
        transfer_byte(&mut s, 0x80, 0);
        let mut sampled = Vec::new();
        while s.busy() {
            let t = s.next_event();
            s.update(t, || {
                sampled.push(t);
                false
            });
        }
        let e = s.take_edges();
        assert_eq!(
            of(&e, SIG_D)[0],
            (80, true),
            "bit 7 on the first rising edge"
        );
        assert_eq!(sampled[0], 160, "read on the first falling edge");
    }

    #[test]
    fn mode3_idles_high_and_lsb_first_reverses_each_byte() {
        let mut s = arduino_bus(3);
        assert!(s.sck, "the idle level shows as soon as it is set");
        s.write(CTRL, WR_BIT_ORDER | RD_BIT_ORDER, 0);
        transfer_byte(&mut s, 0x01, 0);
        s.update(u64::MAX - 1, || false);
        let e = s.take_edges();
        let sck = of(&e, SIG_CLK);
        assert_eq!(sck[0], (80, false), "the leading edge falls");
        // Phase 1: bit 0 (LSB first) goes out on that leading edge.
        assert_eq!(of(&e, SIG_D)[0], (80, true));
    }

    #[test]
    fn a_long_transfer_runs_through_the_word_buffer() {
        let mut s = arduino_bus(0);
        s.write(CLOCK, CLK_EQU_SYSCLK, 0);
        s.write(MS_DLEN, 63, 0);
        s.write(W0, 0x0403_0201, 0);
        s.write(W0 + 4, 0x0807_0605, 0);
        s.write(CMD, USR, 0);
        // Loop MOSI back to MISO: the words come back as they went.
        while s.busy() {
            let now = s.next_event();
            let level = s.mosi;
            s.update(now, || level);
        }
        assert_eq!(s.read(W0), Some(0x0403_0201));
        assert_eq!(s.read(W0 + 4), Some(0x0807_0605));
    }

    #[test]
    fn cs0_dis_keeps_cs_still_and_a_busy_controller_ignores_usr() {
        let mut s = arduino_bus(0);
        s.write(MISC, s.reg(MISC) | CS0_DIS, 0);
        transfer_byte(&mut s, 0xFF, 0);
        let steps = s.steps.len();
        s.write(CMD, USR, 5);
        assert_eq!(s.steps.len(), steps, "no second transaction");
        s.update(u64::MAX - 1, || false);
        assert!(of(&s.take_edges(), SIG_CS0).is_empty());
    }
}
