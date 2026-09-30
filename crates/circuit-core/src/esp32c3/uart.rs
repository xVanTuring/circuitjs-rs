// SPDX-License-Identifier: GPL-2.0-or-later
//! UART0 and UART1, at the byte level.
//!
//! Register layout and reset values are from
//! `soc/esp32c3/register/soc/uart_reg.h`; the FIFO access, clock and baud
//! rate arithmetic, the `UART_REG_UPDATE` handshake and the timeout units
//! are from `hal/esp32c3/include/hal/uart_ll.h`.
//!
//! Bytes are not turned into a waveform on the TX pin. Each byte takes the
//! time its frame would take on the wire — start bit, data bits, parity,
//! stop bits at the configured baud rate — and then appears in an output
//! queue the host collects. Bytes the host sends arrive in the receive FIFO
//! one frame apart.
//!
//! Interrupts (`UART_INT_RAW`):
//! * `TXFIFO_EMPTY` and `RXFIFO_FULL` are levels — the FIFO count below or
//!   at/above its threshold — which is what "set by hardware" (`SS` in the
//!   header) amounts to: clearing one while the condition holds sets it
//!   again.
//! * `TX_DONE` latches when the transmitter finishes its last byte,
//!   `RXFIFO_TOUT` when the receiver has been idle for `RX_TOUT_THRHD` bit
//!   times with data waiting, `RXFIFO_OVF` when a byte arrives at a full
//!   FIFO. Writing `INT_CLR` clears them.
//!
//! Not modelled: flow control, break, RS-485, IrDA, parity or framing
//! errors (nothing on this line can corrupt a byte), autobaud, loopback, and
//! the clock enables — the UART runs whether or not its clocks are gated.

use super::TICKS_PER_SECOND;
use std::collections::VecDeque;

pub const UART0_BASE: u32 = 0x6000_0000;
pub const UART1_BASE: u32 = 0x6001_0000;

pub const FIFO: u32 = 0x00;
pub const INT_RAW: u32 = 0x04;
pub const INT_ST: u32 = 0x08;
pub const INT_ENA: u32 = 0x0C;
pub const INT_CLR: u32 = 0x10;
pub const CLKDIV: u32 = 0x14;
pub const STATUS: u32 = 0x1C;
pub const CONF0: u32 = 0x20;
pub const CONF1: u32 = 0x24;
pub const MEM_CONF: u32 = 0x60;
pub const FSM_STATUS: u32 = 0x6C;
pub const CLK_CONF: u32 = 0x78;
pub const ID: u32 = 0x80;

pub const INT_RXFIFO_FULL: u32 = 1 << 0;
pub const INT_TXFIFO_EMPTY: u32 = 1 << 1;
pub const INT_RXFIFO_OVF: u32 = 1 << 4;
pub const INT_RXFIFO_TOUT: u32 = 1 << 8;
pub const INT_TX_DONE: u32 = 1 << 14;
/// `UART_LL_INTR_MASK`: the 20 interrupt bits.
const INT_MASK: u32 = 0x7FFFF;

const CONF0_RXFIFO_RST: u32 = 1 << 17;
const CONF0_TXFIFO_RST: u32 = 1 << 18;
const CONF1_RX_TOUT_EN: u32 = 1 << 21;
/// `UART_REG_UPDATE`: set by software to latch configuration, cleared by
/// the hardware once it has.
const ID_REG_UPDATE: u32 = 1 << 31;

/// `SOC_UART_FIFO_LEN`.
pub const FIFO_LEN: usize = 128;

/// Reset values (`uart_reg.h`), offsets 0x00..=0x80.
const RESETS: [u32; 33] = [
    0x00000000, 0x00000002, 0x00000000, 0x00000000, 0x00000000, 0x000002b6, 0x00000008, 0xe000c000,
    0x1000001c, 0x0000c060, 0x00000fff, 0x00000fff, 0x00000000, 0x00000000, 0x000000f0, 0x000026e0,
    0x00002200, 0x0000000a, 0x00040100, 0x00000000, 0x00000901, 0x00000901, 0x0000000b, 0x0000032b,
    0x000a0012, 0x00000000, 0x00080100, 0x00000000, 0x00000fff, 0x00000fff, 0x03701000, 0x02008270,
    0x40000500,
];

pub struct Uart {
    regs: [u32; 33],
    tx: VecDeque<u8>,
    /// The byte on the wire and when its stop bit ends.
    shifting: Option<u64>,
    /// Bytes that have left the transmitter, for the host.
    sent: Vec<u8>,
    rx: VecDeque<u8>,
    /// Bytes the host has sent that are still on their way, and when the
    /// next one lands.
    incoming: VecDeque<u8>,
    next_arrival: u64,
    last_arrival: u64,
    /// Latched interrupt bits; the level ones are computed on read.
    latched: u32,
}

impl Default for Uart {
    fn default() -> Self {
        Uart {
            regs: RESETS,
            tx: VecDeque::new(),
            shifting: None,
            sent: Vec::new(),
            rx: VecDeque::new(),
            incoming: VecDeque::new(),
            next_arrival: 0,
            last_arrival: 0,
            latched: 0,
        }
    }
}

impl Uart {
    fn reg(&self, off: u32) -> u32 {
        self.regs[(off / 4) as usize]
    }

    /// UART0 as the ROM leaves it: 115200 baud on its default clock (the
    /// 40 MHz crystal divided by 2).
    pub fn rom_console() -> Self {
        let mut u = Uart::default();
        // (20 MHz << 4) / 115200 = 2777: 173 and 9/16.
        u.regs[(CLKDIV / 4) as usize] = 9 << 20 | 173;
        u
    }

    /// Bits a second at the current clock and divider.
    pub fn baud(&self) -> f64 {
        TICKS_PER_SECOND as f64 * 16.0 / self.bit_time16().max(1) as f64
    }

    /// One bit, in sixteenths of a tick.
    fn bit_time16(&self) -> u128 {
        let clk = self.reg(CLK_CONF);
        let sclk_hz: u128 = match (clk >> 20) & 3 {
            1 => 80_000_000,
            2 => 17_500_000,
            _ => 40_000_000,
        };
        let div_num = ((clk >> 12) & 0xFF) as u128 + 1;
        let div = self.reg(CLKDIV);
        let div16 = ((div & 0xFFF) as u128 * 16 + ((div >> 20) & 0xF) as u128).max(16);
        TICKS_PER_SECOND as u128 * div_num * div16 / sclk_hz
    }

    /// One frame, in ticks.
    pub fn frame_ticks(&self) -> u64 {
        let conf0 = self.reg(CONF0);
        let data = 5 + ((conf0 >> 2) & 3) as u128;
        let parity = ((conf0 >> 1) & 1) as u128;
        // STOP_BIT_NUM: 1 → 1 bit, 2 → 1.5 bits, 3 → 2 bits; counted in halves.
        let stop_halves = match (conf0 >> 4) & 3 {
            2 => 3,
            3 => 4,
            _ => 2,
        };
        let halves = 2 * (1 + data + parity) + stop_halves;
        (self.bit_time16() * halves / 32).max(1) as u64
    }

    fn level_interrupts(&self) -> u32 {
        let conf1 = self.reg(CONF1);
        let rx_thr = (conf1 & 0x1FF) as usize;
        let tx_thr = ((conf1 >> 9) & 0x1FF) as usize;
        let mut v = 0;
        if self.tx.len() < tx_thr {
            v |= INT_TXFIFO_EMPTY;
        }
        if !self.rx.is_empty() && self.rx.len() >= rx_thr {
            v |= INT_RXFIFO_FULL;
        }
        v
    }

    fn raw(&self) -> u32 {
        self.latched | self.level_interrupts()
    }

    /// Whether the interrupt output is asserted.
    pub fn irq(&self) -> bool {
        self.raw() & self.reg(INT_ENA) != 0
    }

    /// Queue a byte for transmission, as a write to `UART_FIFO_REG` does.
    /// The FIFO holds `FIFO_LEN` bytes; a write to a full FIFO is lost.
    pub fn transmit(&mut self, b: u8, now: u64) {
        if self.tx.len() < FIFO_LEN {
            self.tx.push_back(b);
        }
        self.start_next(now);
    }

    /// Queue bytes without the FIFO limit: the ROM's console output, which
    /// on the chip waits for room instead of dropping bytes.
    pub fn transmit_blocking(&mut self, bytes: &[u8], now: u64) {
        self.tx.extend(bytes.iter().copied());
        self.start_next(now);
    }

    fn start_next(&mut self, now: u64) {
        if self.shifting.is_none() && !self.tx.is_empty() {
            self.shifting = Some(now + self.frame_ticks());
        }
    }

    /// Bytes from the host, arriving one frame apart.
    pub fn receive(&mut self, bytes: &[u8], now: u64) {
        if self.incoming.is_empty() {
            self.next_arrival = now + self.frame_ticks();
        }
        self.incoming.extend(bytes.iter().copied());
    }

    /// Bytes that have gone out on the wire since the last call.
    pub fn take_sent(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.sent)
    }

    /// Everything handed to the transmitter, sent or still queued, emptying
    /// it: what a reset that leaves the UART running would still put on the
    /// wire.
    pub fn drain(&mut self) -> Vec<u8> {
        let mut out = std::mem::take(&mut self.sent);
        out.extend(self.tx.drain(..));
        self.shifting = None;
        out
    }

    fn rx_timeout_at(&self) -> Option<u64> {
        if self.reg(CONF1) & CONF1_RX_TOUT_EN == 0
            || self.rx.is_empty()
            || self.latched & INT_RXFIFO_TOUT != 0
        {
            return None;
        }
        let bits = ((self.reg(MEM_CONF) >> 16) & 0x3FF) as u128;
        Some(self.last_arrival + (self.bit_time16() * bits / 16) as u64)
    }

    /// Advance the transmitter and receiver to `now`.
    pub fn update(&mut self, now: u64) {
        while let Some(done) = self.shifting {
            if done > now {
                break;
            }
            if let Some(b) = self.tx.pop_front() {
                self.sent.push(b);
            }
            self.shifting = None;
            if self.tx.is_empty() {
                self.latched |= INT_TX_DONE;
            } else {
                self.shifting = Some(done + self.frame_ticks());
            }
        }
        while !self.incoming.is_empty() && self.next_arrival <= now {
            let b = self.incoming.pop_front().unwrap_or(0);
            if self.rx.len() < FIFO_LEN {
                self.rx.push_back(b);
            } else {
                self.latched |= INT_RXFIFO_OVF;
            }
            self.last_arrival = self.next_arrival;
            self.next_arrival += self.frame_ticks();
        }
        if let Some(at) = self.rx_timeout_at() {
            if at <= now {
                self.latched |= INT_RXFIFO_TOUT;
            }
        }
    }

    /// The tick at which the transmitter will have sent everything queued:
    /// `now` when it is idle already.
    pub fn idle_at(&self, now: u64) -> u64 {
        match self.shifting {
            // The front of `tx` is the byte on the wire.
            Some(done) => done + self.frame_ticks() * (self.tx.len().max(1) as u64 - 1),
            None => now,
        }
    }

    pub fn next_event(&self) -> u64 {
        let tx = self.shifting.unwrap_or(u64::MAX);
        let rx = if self.incoming.is_empty() {
            u64::MAX
        } else {
            self.next_arrival
        };
        tx.min(rx).min(self.rx_timeout_at().unwrap_or(u64::MAX))
    }

    pub fn read(&mut self, off: u32) -> Option<u32> {
        if off % 4 != 0 || off > ID {
            return None;
        }
        Some(match off {
            FIFO => self.rx.pop_front().map_or(0, |b| b as u32),
            INT_RAW => self.raw(),
            INT_ST => self.raw() & self.reg(INT_ENA),
            INT_CLR => 0,
            STATUS => {
                (self.reg(STATUS) & !(0x3FF << 16 | 0x3FF))
                    | (self.tx.len().min(0x3FF) as u32) << 16
                    | self.rx.len() as u32
            }
            // RX and TX state machines idle, or transmitting.
            FSM_STATUS => {
                if self.shifting.is_some() {
                    0xF << 4
                } else {
                    0
                }
            }
            ID => self.reg(ID) & !ID_REG_UPDATE,
            _ => self.reg(off),
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        if off % 4 != 0 || off > ID {
            return false;
        }
        let slot = (off / 4) as usize;
        match off {
            FIFO => self.transmit(v as u8, now),
            INT_RAW | INT_ST | STATUS | FSM_STATUS => {}
            INT_CLR => self.latched &= !v,
            INT_ENA => self.regs[slot] = v & INT_MASK,
            CONF0 => {
                if v & CONF0_TXFIFO_RST != 0 {
                    self.tx.clear();
                    self.shifting = None;
                }
                if v & CONF0_RXFIFO_RST != 0 {
                    self.rx.clear();
                }
                self.regs[slot] = v;
            }
            ID => self.regs[slot] = v & !ID_REG_UPDATE,
            _ => self.regs[slot] = v,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// UART0 set up the way `uart_ll_set_baudrate(115200)` does on the APB
    /// clock: sclk_div 1, clk_div (80 MHz << 4) / 115200 = 11111.
    fn at_115200() -> Uart {
        let mut u = Uart::default();
        // SCLK_SEL 1 (APB), SCLK_DIV_NUM 0, clock enables on.
        u.write(CLK_CONF, 1 << 20 | 0x7 << 22, 0);
        u.write(CLKDIV, 7 << 20 | 694, 0);
        u
    }

    #[test]
    fn a_frame_at_115200_8n1_is_ten_bit_times() {
        let u = at_115200();
        // 2 ticks per APB cycle * 11111/16 cycles per bit = 1388.875 ticks;
        // ten bits is 13888.75, truncated.
        assert_eq!(u.frame_ticks(), 13_888);
        let rom = Uart::rom_console();
        // 4 ticks * 2 * 2777/16 = 1388.5 per bit.
        assert_eq!(rom.frame_ticks(), 13_885);
    }

    #[test]
    fn parity_and_two_stop_bits_lengthen_the_frame() {
        let mut u = at_115200();
        // 7 data bits (BIT_NUM 2), parity, 2 stop bits (STOP_BIT_NUM 3):
        // 1 + 7 + 1 + 2 = 11 bits.
        u.write(CONF0, 3 << 4 | 2 << 2 | 1 << 1, 0);
        assert_eq!(u.frame_ticks(), (1388.875f64 * 11.0) as u64);
        // 1.5 stop bits: 10.5 bits.
        u.write(CONF0, 2 << 4 | 2 << 2 | 1 << 1, 0);
        assert_eq!(u.frame_ticks(), (1388.875f64 * 10.5) as u64);
    }

    #[test]
    fn bytes_leave_one_frame_apart_and_tx_done_follows_the_last() {
        let mut u = at_115200();
        u.write(FIFO, b'h' as u32, 1000);
        u.write(FIFO, b'i' as u32, 1000);
        assert_eq!(u.read(STATUS).unwrap() >> 16 & 0x3FF, 2);
        assert_eq!(u.next_event(), 1000 + 13_888);
        u.update(1000 + 13_888);
        assert_eq!(u.take_sent(), b"h");
        assert_eq!(u.read(INT_RAW).unwrap() & INT_TX_DONE, 0);
        u.update(1000 + 2 * 13_888);
        assert_eq!(u.take_sent(), b"i");
        assert_ne!(u.read(INT_RAW).unwrap() & INT_TX_DONE, 0);
        assert_eq!(u.next_event(), u64::MAX);
        u.write(INT_CLR, INT_TX_DONE, 0);
        assert_eq!(u.read(INT_RAW).unwrap() & INT_TX_DONE, 0);
    }

    #[test]
    fn a_full_fifo_drops_writes() {
        let mut u = at_115200();
        for k in 0..200 {
            u.write(FIFO, k, 0);
        }
        assert_eq!(u.read(STATUS).unwrap() >> 16 & 0x3FF, 128);
    }

    #[test]
    fn txfifo_empty_is_a_level_against_the_threshold() {
        let mut u = at_115200();
        u.write(CONF1, 2 << 9 | 0x60, 0);
        u.write(INT_ENA, INT_TXFIFO_EMPTY, 0);
        assert!(u.irq(), "empty FIFO is below 2");
        u.write(INT_CLR, INT_TXFIFO_EMPTY, 0);
        assert!(u.irq(), "clearing does not stick while the condition holds");
        u.write(FIFO, 1, 0);
        u.write(FIFO, 2, 0);
        assert!(!u.irq());
    }

    #[test]
    fn received_bytes_arrive_one_frame_apart_and_time_out() {
        let mut u = at_115200();
        u.write(CONF1, 0x60 | CONF1_RX_TOUT_EN, 0);
        // Timeout after 10 bit times.
        u.write(MEM_CONF, 10 << 16, 0);
        u.write(INT_ENA, INT_RXFIFO_TOUT | INT_RXFIFO_FULL, 0);
        u.receive(b"ok", 0);
        u.update(13_887);
        assert_eq!(u.read(STATUS).unwrap() & 0x3FF, 0);
        u.update(13_888);
        assert_eq!(u.read(STATUS).unwrap() & 0x3FF, 1);
        u.update(2 * 13_888);
        assert_eq!(u.read(STATUS).unwrap() & 0x3FF, 2);
        assert!(!u.irq());
        // 10 bit times after the last byte landed.
        assert_eq!(u.next_event(), 2 * 13_888 + 13_888);
        u.update(3 * 13_888);
        assert!(u.irq());
        assert_eq!(u.read(FIFO), Some(b'o' as u32));
        assert_eq!(u.read(FIFO), Some(b'k' as u32));
        assert_eq!(u.read(FIFO), Some(0), "empty FIFO reads 0");
        u.write(INT_CLR, INT_RXFIFO_TOUT, 0);
        assert!(!u.irq());
    }

    #[test]
    fn rxfifo_full_fires_at_the_threshold_and_overflow_latches() {
        let mut u = at_115200();
        u.write(CONF1, 3, 0);
        u.write(INT_ENA, INT_RXFIFO_FULL, 0);
        u.receive(b"abc", 0);
        u.update(2 * 13_888);
        assert!(!u.irq());
        u.update(3 * 13_888);
        assert!(u.irq());
        let many = vec![b'x'; 200];
        u.receive(&many, 0);
        u.update(1_000_000_000);
        assert_eq!(u.read(STATUS).unwrap() & 0x3FF, 128);
        assert_ne!(u.read(INT_RAW).unwrap() & INT_RXFIFO_OVF, 0);
    }

    #[test]
    fn the_register_update_handshake_completes_at_once() {
        let mut u = Uart::default();
        let id = u.read(ID).unwrap();
        u.write(ID, id | ID_REG_UPDATE, 0);
        assert_eq!(u.read(ID).unwrap() & ID_REG_UPDATE, 0);
        assert_eq!(u.read(ID), Some(0x4000_0500));
    }

    #[test]
    fn fifo_resets_empty_both_directions() {
        let mut u = at_115200();
        u.write(FIFO, 1, 0);
        u.receive(b"z", 0);
        u.update(20_000);
        u.write(CONF0, 0x1C | CONF0_TXFIFO_RST | CONF0_RXFIFO_RST, 20_000);
        assert_eq!(u.read(STATUS).unwrap() & (0x3FF << 16 | 0x3FF), 0);
    }
}
