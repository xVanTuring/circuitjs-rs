// SPDX-License-Identifier: GPL-2.0-or-later
//! The remote control peripheral (RMT), transmit side: channels 0 and 1.
//!
//! Register layout and reset values are from
//! `soc/esp32c3/register/soc/rmt_reg.h`; how ESP-IDF drives it from
//! `hal/esp32c3/include/hal/rmt_ll.h`. A transmission is a list of 32-bit
//! symbols in the channel's block of RMT memory (`RMTMEM`, 48 words a block
//! at `BASE + 0x400`): `duration0` in bits 14:0 with `level0` in bit 15,
//! `duration1` in bits 30:16 with `level1` in bit 31, durations in ticks of
//! the channel clock. A zero duration ends the transmission. The channel
//! clock is the group clock (`SYS_CONF.SCLK_SEL`: 1 APB 80 MHz, 2 RC_FAST
//! 17.5 MHz, 3 XTAL 40 MHz) divided by `SCLK_DIV_NUM + 1 + DIV_A / DIV_B`,
//! then by the channel's `DIV_CNT` (0 means 256).
//!
//! The channel's output is signal 51 + n in the GPIO matrix.
//!
//! Model choices:
//! * Each symbol is read from memory when the transmitter reaches it, so
//!   symbols software writes during a transmission (the refill after a
//!   `TX_THR_EVENT` interrupt) are sent. `TX_THR_EVENT` is raised each time
//!   the number of symbols sent reaches a multiple of `TX_LIM`. Reading
//!   past the end of the channel's memory wraps with `MEM_TX_WRAP_EN` and
//!   is an error (`ERR` interrupt, transmission over) without.
//! * At the end the output goes to `IDLE_OUT_LV` when `IDLE_OUT_EN` is set
//!   and otherwise keeps its last level, and `TX_END` is raised. In
//!   continuous mode the list starts again, and with `TX_LOOP_CNT_EN` it
//!   stops after `TX_LOOP_NUM` passes with `TX_LOOP` and `TX_END`.
//! * Carrier modulation is not applied, the synchronous start of several
//!   channels is not modelled, and the receive channels (2, 3) only store
//!   their registers.

use super::TICKS_PER_SECOND;

pub const BASE: u32 = 0x6001_6000;
/// `RMT_SIG_OUT0_IDX`; channel 1 is the next signal.
pub const SIG_OUT0: u32 = 51;
pub const TX_CHANNELS: usize = 2;

const CH0CONF0: u32 = 0x10;
const CH0STATUS: u32 = 0x28;
const INT_RAW: u32 = 0x38;
const INT_ST: u32 = 0x3C;
const INT_ENA: u32 = 0x40;
const INT_CLR: u32 = 0x44;
const CH0_TX_LIM: u32 = 0x58;
const SYS_CONF: u32 = 0x68;
const DATE: u32 = 0xCC;
/// `RMTMEM`.
pub const MEM: u32 = 0x400;
pub const WORDS_PER_BLOCK: usize = 48;
const MEM_WORDS: usize = 4 * WORDS_PER_BLOCK;

const TX_START: u32 = 1 << 0;
const MEM_RD_RST: u32 = 1 << 1;
const APB_MEM_RST: u32 = 1 << 2;
const TX_CONTI_MODE: u32 = 1 << 3;
const MEM_TX_WRAP_EN: u32 = 1 << 4;
const IDLE_OUT_LV: u32 = 1 << 5;
const IDLE_OUT_EN: u32 = 1 << 6;
const TX_STOP: u32 = 1 << 7;
const AFIFO_RST: u32 = 1 << 23;
const CONF_UPDATE: u32 = 1 << 24;
const LOOP_COUNT_RESET: u32 = 1 << 20;
const TX_LOOP_CNT_EN: u32 = 1 << 19;

/// Reset values (`rmt_reg.h`), registers 0x00..=0xCC.
const RESETS: &[(u32, u32)] = &[
    (0x010, 0x0071_0200),
    (0x014, 0x0071_0200),
    (0x018, 0x30FF_FF02),
    (0x01C, 0x0000_01E8),
    (0x020, 0x30FF_FF02),
    (0x024, 0x0000_01E8),
    (0x048, 0x0040_0040),
    (0x04C, 0x0040_0040),
    (0x058, 0x0000_0080),
    (0x05C, 0x0000_0080),
    (0x060, 0x0000_0080),
    (0x064, 0x0000_0080),
    (0x068, 0x0500_0010),
    (DATE, 0x0200_6231),
];

const SLOTS: usize = (DATE / 4) as usize + 1;

/// A transmission in progress.
#[derive(Clone, Copy, Debug)]
struct Tx {
    /// The tick the transmission started, and the channel ticks since.
    start: u64,
    units: u64,
    /// The symbol being sent, as an offset into the channel's memory.
    symbol: usize,
    /// The symbol's word, read when the transmitter reached it.
    word: u32,
    /// In the second half of the symbol.
    second: bool,
    sent: u32,
    loops: u32,
}

pub struct Rmt {
    regs: [u32; SLOTS],
    mem: [u32; MEM_WORDS],
    int_raw: u32,
    tx: [Option<Tx>; TX_CHANNELS],
    /// The read pointer each channel starts from.
    rd: [usize; TX_CHANNELS],
    level: [bool; TX_CHANNELS],
    /// Output changes since the last collection: (tick, signal, level).
    edges: Vec<(u64, u32, bool)>,
}

impl Default for Rmt {
    fn default() -> Self {
        let mut regs = [0u32; SLOTS];
        for &(off, v) in RESETS {
            regs[(off / 4) as usize] = v;
        }
        Rmt {
            regs,
            mem: [0; MEM_WORDS],
            int_raw: 0,
            tx: [None; TX_CHANNELS],
            rd: [0; TX_CHANNELS],
            level: [false; TX_CHANNELS],
            edges: Vec::new(),
        }
    }
}

impl Rmt {
    fn reg(&self, off: u32) -> u32 {
        self.regs[(off / 4) as usize]
    }

    fn conf(&self, ch: usize) -> u32 {
        self.reg(CH0CONF0 + 4 * ch as u32)
    }

    /// Simulator ticks per channel tick, as a fraction.
    fn tick_ratio(&self, ch: usize) -> (u128, u128) {
        let sys = self.reg(SYS_CONF);
        let src: u128 = match (sys >> 24) & 3 {
            2 => 17_500_000,
            3 => 40_000_000,
            _ => 80_000_000,
        };
        let integral = ((sys >> 4) & 0xFF) as u128 + 1;
        let (a, b) = (((sys >> 12) & 0x3F) as u128, ((sys >> 18) & 0x3F) as u128);
        let (a, b) = if b == 0 { (0, 1) } else { (a, b) };
        let div_cnt = match (self.conf(ch) >> 8) & 0xFF {
            0 => 256,
            d => d as u128,
        };
        let num = TICKS_PER_SECOND as u128 * (integral * b + a) * div_cnt;
        (num, src * b)
    }

    /// The tick at which `units` channel ticks after `start` have passed.
    fn tick_at(&self, ch: usize, start: u64, units: u64) -> u64 {
        let (num, den) = self.tick_ratio(ch);
        start + (units as u128 * num).div_ceil(den) as u64
    }

    fn set_level(&mut self, ch: usize, level: bool, tick: u64) {
        if self.level[ch] != level {
            self.level[ch] = level;
            self.edges.push((tick, SIG_OUT0 + ch as u32, level));
        }
    }

    /// Words of memory the channel may use: its blocks, `MEM_SIZE` of them.
    fn mem_len(&self, ch: usize) -> usize {
        let blocks = ((self.conf(ch) >> 16) & 7).max(1) as usize;
        (blocks * WORDS_PER_BLOCK).min(MEM_WORDS - ch * WORDS_PER_BLOCK)
    }

    /// Start sending the symbol at the transmitter's read position, at `at`.
    fn begin_symbol(&mut self, ch: usize, mut tx: Tx, at: u64) {
        let word = self.mem[ch * WORDS_PER_BLOCK + tx.symbol];
        tx.word = word;
        tx.second = false;
        if word & 0x7FFF == 0 {
            self.end_of_list(ch, tx, at);
            return;
        }
        self.set_level(ch, word & (1 << 15) != 0, at);
        tx.units += (word & 0x7FFF) as u64;
        self.tx[ch] = Some(tx);
    }

    /// The zero-duration marker: finish, or go round again in continuous
    /// mode.
    fn end_of_list(&mut self, ch: usize, mut tx: Tx, at: u64) {
        let conf = self.conf(ch);
        if conf & TX_CONTI_MODE != 0 {
            tx.loops += 1;
            let lim = self.reg(CH0_TX_LIM + 4 * ch as u32);
            let counted = lim & TX_LOOP_CNT_EN != 0;
            if !(counted && tx.loops >= (lim >> 9) & 0x3FF) {
                tx.symbol = 0;
                if tx.units == 0 {
                    // An empty list would loop without time passing.
                    self.finish(ch, at);
                    return;
                }
                self.begin_symbol(ch, tx, at);
                return;
            }
            self.int_raw |= 1 << (12 + ch);
        }
        self.finish(ch, at);
    }

    fn finish(&mut self, ch: usize, at: u64) {
        self.tx[ch] = None;
        let conf = self.conf(ch);
        if conf & IDLE_OUT_EN != 0 {
            self.set_level(ch, conf & IDLE_OUT_LV != 0, at);
        }
        self.int_raw |= 1 << ch;
    }

    /// Work through every symbol boundary up to `now`.
    pub fn update(&mut self, now: u64) {
        for ch in 0..TX_CHANNELS {
            while let Some(mut tx) = self.tx[ch] {
                let at = self.tick_at(ch, tx.start, tx.units);
                if at > now {
                    break;
                }
                if !tx.second {
                    let d1 = (tx.word >> 16) & 0x7FFF;
                    if d1 == 0 {
                        // Level 0 was the last thing to send.
                        self.end_of_list(ch, tx, at);
                        continue;
                    }
                    tx.second = true;
                    self.set_level(ch, tx.word & (1 << 31) != 0, at);
                    tx.units += d1 as u64;
                    self.tx[ch] = Some(tx);
                    continue;
                }
                // The symbol is done.
                tx.sent += 1;
                let lim = self.reg(CH0_TX_LIM + 4 * ch as u32) & 0x1FF;
                if lim != 0 && tx.sent % lim == 0 {
                    self.int_raw |= 1 << (8 + ch);
                }
                tx.symbol += 1;
                if tx.symbol >= self.mem_len(ch) {
                    if self.conf(ch) & MEM_TX_WRAP_EN == 0 {
                        self.int_raw |= 1 << (4 + ch);
                        self.finish(ch, at);
                        continue;
                    }
                    tx.symbol = 0;
                }
                self.rd[ch] = tx.symbol;
                self.begin_symbol(ch, tx, at);
            }
        }
    }

    pub fn next_event(&self) -> u64 {
        (0..TX_CHANNELS)
            .filter_map(|ch| self.tx[ch].map(|tx| self.tick_at(ch, tx.start, tx.units)))
            .min()
            .unwrap_or(u64::MAX)
    }

    /// Output changes since the last call: (tick, signal, level).
    pub fn take_edges(&mut self) -> Vec<(u64, u32, bool)> {
        std::mem::take(&mut self.edges)
    }

    pub fn irq(&self) -> bool {
        self.int_raw & self.reg(INT_ENA) != 0
    }

    pub fn read(&self, off: u32) -> Option<u32> {
        if off % 4 != 0 {
            return None;
        }
        if (MEM..MEM + 4 * MEM_WORDS as u32).contains(&off) {
            return Some(self.mem[((off - MEM) / 4) as usize]);
        }
        if off > DATE {
            return None;
        }
        Some(match off {
            o if (CH0STATUS..CH0STATUS + 8).contains(&o) => {
                let ch = ((o - CH0STATUS) / 4) as usize;
                let (state, raddr) = match self.tx[ch] {
                    Some(tx) => (1, tx.symbol),
                    None => (0, self.rd[ch]),
                };
                state << 9 | (raddr as u32 & 0x1FF)
            }
            INT_RAW => self.int_raw,
            INT_ST => self.int_raw & self.reg(INT_ENA),
            INT_CLR => 0,
            o => self.reg(o),
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        if off % 4 != 0 {
            return false;
        }
        if (MEM..MEM + 4 * MEM_WORDS as u32).contains(&off) {
            self.mem[((off - MEM) / 4) as usize] = v;
            return true;
        }
        if off > DATE {
            return false;
        }
        self.update(now);
        match off {
            o if (CH0CONF0..CH0CONF0 + 8).contains(&o) => {
                let ch = ((o - CH0CONF0) / 4) as usize;
                let wt = TX_START | MEM_RD_RST | APB_MEM_RST | AFIFO_RST | CONF_UPDATE;
                self.regs[(o / 4) as usize] = v & !(wt | TX_STOP);
                if v & MEM_RD_RST != 0 {
                    self.rd[ch] = 0;
                }
                if v & TX_STOP != 0 && self.tx[ch].is_some() {
                    self.tx[ch] = None;
                    let conf = self.conf(ch);
                    if conf & IDLE_OUT_EN != 0 {
                        self.set_level(ch, conf & IDLE_OUT_LV != 0, now);
                    }
                }
                if v & TX_START != 0 && self.tx[ch].is_none() {
                    let tx = Tx {
                        start: now,
                        units: 0,
                        symbol: self.rd[ch].min(self.mem_len(ch) - 1),
                        word: 0,
                        second: false,
                        sent: 0,
                        loops: 0,
                    };
                    self.begin_symbol(ch, tx, now);
                } else if self.tx[ch].is_none() && v & IDLE_OUT_EN != 0 {
                    self.set_level(ch, v & IDLE_OUT_LV != 0, now);
                }
            }
            o if (CH0STATUS..CH0STATUS + 16).contains(&o) => {}
            INT_RAW | INT_ST => {}
            INT_CLR => self.int_raw &= !v,
            o if (CH0_TX_LIM..CH0_TX_LIM + 8).contains(&o) => {
                self.regs[(o / 4) as usize] = v & !LOOP_COUNT_RESET;
            }
            o => self.regs[(o / 4) as usize] = v,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A symbol word: `level0` for `d0`, then `level1` for `d1`.
    fn sym(l0: bool, d0: u32, l1: bool, d1: u32) -> u32 {
        (l1 as u32) << 31 | d1 << 16 | (l0 as u32) << 15 | d0
    }

    /// Channel 0 at 10 MHz from APB, as Arduino's `rmtInit(…, 10000000)`
    /// leaves it: group divider 1, channel divider 8, so one channel tick is
    /// 100 ns = 16 simulator ticks.
    fn at_10mhz(r: &mut Rmt) {
        r.write(SYS_CONF, 1 << 31 | 1 << 26 | 1 << 24, 0);
        r.write(CH0CONF0, 8 << 8 | 1 << 16 | IDLE_OUT_EN, 0);
    }

    fn run(r: &mut Rmt, from: u64, to: u64) -> Vec<(u64, bool)> {
        let mut now = from;
        while now < to {
            now = r.next_event().clamp(now + 1, to);
            r.update(now);
        }
        r.take_edges().into_iter().map(|(t, _, l)| (t, l)).collect()
    }

    #[test]
    fn a_ws2812_bit_pair_comes_out_with_exact_timing() {
        let mut r = Rmt::default();
        at_10mhz(&mut r);
        r.write(INT_ENA, 1, 0);
        // A 1 bit (800 ns high, 400 ns low), a 0 bit (400 high, 800 low), end.
        for (i, w) in [sym(true, 8, false, 4), sym(true, 4, false, 8), 0]
            .iter()
            .enumerate()
        {
            r.write(MEM + 4 * i as u32, *w, 0);
        }
        r.write(CH0CONF0, 8 << 8 | 1 << 16 | IDLE_OUT_EN | MEM_RD_RST, 100);
        r.write(
            CH0CONF0,
            8 << 8 | 1 << 16 | IDLE_OUT_EN | CONF_UPDATE | TX_START,
            100,
        );
        let edges = run(&mut r, 100, 10_000);
        assert_eq!(
            edges,
            vec![
                (100, true),
                (100 + 128, false),
                (100 + 192, true),
                (100 + 256, false)
            ]
        );
        assert!(r.irq(), "TX_END");
        assert_eq!(r.next_event(), u64::MAX);
        // The end came at 24 ticks of 100 ns after the start.
        assert_eq!(r.read(CH0STATUS).unwrap() >> 9 & 7, 0, "idle");
        r.write(INT_CLR, 1, 10_000);
        assert!(!r.irq());
    }

    #[test]
    fn symbols_written_during_the_transmission_are_sent() {
        let mut r = Rmt::default();
        at_10mhz(&mut r);
        r.write(CH0_TX_LIM, 2, 0);
        for i in 0..3 {
            r.write(MEM + 4 * i, sym(true, 10, false, 10), 0);
        }
        r.write(
            CH0CONF0,
            8 << 8 | 1 << 16 | IDLE_OUT_EN | MEM_RD_RST | TX_START,
            0,
        );
        // Two symbols are 40 channel ticks, 640 simulator ticks; the third
        // starts there.
        run(&mut r, 0, 640);
        assert_ne!(r.read(INT_RAW).unwrap() & 1 << 8, 0, "threshold after two");
        assert_eq!(r.read(INT_RAW).unwrap() & 1, 0, "still going");
        // The refill lands while the third symbol is on the wire, before the
        // transmitter reads the fourth word at 960.
        r.write(MEM + 12, sym(true, 5, false, 5), 640);
        let edges = run(&mut r, 640, 5_000);
        assert_eq!(edges, vec![(800, false), (960, true), (1040, false)]);
        assert_ne!(r.read(INT_RAW).unwrap() & 1, 0, "then the end");
    }

    #[test]
    fn a_zero_second_duration_ends_after_the_first_half() {
        let mut r = Rmt::default();
        at_10mhz(&mut r);
        r.write(MEM, sym(true, 3, false, 0), 0);
        r.write(CH0CONF0, 8 << 8 | 1 << 16 | IDLE_OUT_EN | TX_START, 0);
        assert_eq!(run(&mut r, 0, 1_000), vec![(0, true), (48, false)]);
    }

    #[test]
    fn continuous_mode_repeats_until_the_loop_count() {
        let mut r = Rmt::default();
        at_10mhz(&mut r);
        r.write(MEM, sym(true, 1, false, 1), 0);
        r.write(MEM + 4, 0, 0);
        r.write(CH0_TX_LIM, TX_LOOP_CNT_EN | 3 << 9 | 0x80, 0);
        r.write(
            CH0CONF0,
            8 << 8 | 1 << 16 | IDLE_OUT_EN | TX_CONTI_MODE | TX_START,
            0,
        );
        let rises = run(&mut r, 0, 10_000).iter().filter(|e| e.1).count();
        assert_eq!(rises, 3);
        let raw = r.read(INT_RAW).unwrap();
        assert_eq!(raw & (1 << 12 | 1), 1 << 12 | 1, "loop done, then end");
    }

    #[test]
    fn running_off_the_end_without_wrap_is_an_error() {
        let mut r = Rmt::default();
        at_10mhz(&mut r);
        for i in 0..48 {
            r.write(MEM + 4 * i, sym(true, 1, false, 1), 0);
        }
        r.write(CH0CONF0, 8 << 8 | 1 << 16 | IDLE_OUT_EN | TX_START, 0);
        run(&mut r, 0, 100_000);
        assert_ne!(r.read(INT_RAW).unwrap() & 1 << 4, 0);
    }
}
