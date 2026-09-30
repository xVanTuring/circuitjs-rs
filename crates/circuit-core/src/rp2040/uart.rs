// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040's two UARTs, ARM PrimeCell PL011s (datasheet §4.2; pico-sdk
//! `hardware/regs/uart.h`; the PL011 TRM, ARM DDI 0183, for the FIFO and
//! interrupt behaviour).
//!
//! Model choices:
//!
//! * Bytes, not waveforms. A written byte waits in the 32-entry transmit
//!   FIFO and leaves it one frame time after the previous one (start bit,
//!   data bits, parity, stop bits at the programmed baud rate from
//!   `clk_peri`); then it goes to the host. The TX pin idles high while the
//!   UART and its transmitter are enabled, and shows no bits.
//! * Bytes from the host arrive one frame time apart into the receive FIFO;
//!   what does not fit is an overrun and is lost, as on the chip.
//! * The receive interrupt follows the FIFO level against `IFLS`; the
//!   receive timeout interrupt is raised once the FIFO has held data for 32
//!   bit times without a new byte (PL011 TRM §2.8.1); reading the FIFO
//!   empty, or writing `ICR`, ends it. Modem, break, framing and parity
//!   interrupts are never raised: there is no line to go wrong.
//! * DMA requests and IrDA are not modelled.

use std::collections::VecDeque;

pub const UART0_BASE: u32 = 0x4003_4000;
pub const UART1_BASE: u32 = 0x4003_8000;
const FIFO_DEPTH: usize = 32;

/// Interrupt bits (RIS/MIS/IMSC/ICR).
const RXI: u32 = 1 << 4;
const TXI: u32 = 1 << 5;
const RTI: u32 = 1 << 6;
const OEI: u32 = 1 << 10;

pub struct Uart {
    ibrd: u32,
    fbrd: u32,
    lcr_h: u32,
    cr: u32,
    ifls: u32,
    imsc: u32,
    dmacr: u32,
    ilpr: u32,
    /// Raw interrupt bits that latch: overrun.
    ris_latched: u32,
    /// Receive timeout: armed while data sits in the FIFO.
    rt: bool,
    /// Cycle of the last byte received (for the timeout).
    last_rx: u64,
    tx: VecDeque<u8>,
    /// The cycle the byte at the head of `tx` finishes sending.
    tx_done: u64,
    rx: VecDeque<u16>,
    /// Bytes from the host still to arrive, and when the next one does.
    incoming: VecDeque<u8>,
    rx_next: u64,
    /// Sent bytes for the host.
    sent: Vec<u8>,
    /// `clk_peri` in Hz and `clk_sys` in Hz, for bit timing in cycles.
    peri_hz: u64,
    sys_hz: u64,
}

impl Default for Uart {
    fn default() -> Self {
        Uart {
            ibrd: 0,
            fbrd: 0,
            lcr_h: 0,
            cr: 0x300,
            ifls: 0x12,
            imsc: 0,
            dmacr: 0,
            ilpr: 0,
            ris_latched: 0,
            rt: false,
            last_rx: 0,
            tx: VecDeque::new(),
            tx_done: 0,
            rx: VecDeque::new(),
            incoming: VecDeque::new(),
            rx_next: 0,
            sent: Vec::new(),
            peri_hz: 125_000_000,
            sys_hz: 125_000_000,
        }
    }
}

impl Uart {
    fn enabled(&self) -> bool {
        self.cr & 1 != 0
    }

    /// Whether the TX pin is driven (idle high).
    pub fn tx_active(&self) -> bool {
        self.enabled() && self.cr & 1 << 8 != 0
    }

    fn fifo_enabled(&self) -> bool {
        self.lcr_h & 1 << 4 != 0
    }

    fn depth(&self) -> usize {
        if self.fifo_enabled() {
            FIFO_DEPTH
        } else {
            1
        }
    }

    /// Bits per frame: start, 5..8 data, parity, 1 or 2 stop.
    fn frame_bits(&self) -> u64 {
        let data = 5 + u64::from(self.lcr_h >> 5 & 3);
        let parity = u64::from(self.lcr_h >> 1 & 1);
        let stop = 1 + u64::from(self.lcr_h >> 3 & 1);
        1 + data + parity + stop
    }

    /// One bit time in `clk_sys` cycles: 16 × (IBRD + FBRD/64) `clk_peri`
    /// periods.
    fn bit_cycles(&self) -> u64 {
        let div64 = u64::from(self.ibrd) * 64 + u64::from(self.fbrd);
        if div64 == 0 || self.peri_hz == 0 {
            return 1;
        }
        // 16 × div64/64 peri cycles = div64/4 peri cycles, in sys cycles.
        (div64 * self.sys_hz / (4 * self.peri_hz)).max(1)
    }

    /// Bits a second: `clk_peri` / (16 × (IBRD + FBRD/64)); 0 before the
    /// divider is set.
    pub fn baud(&self) -> f64 {
        let div64 = u64::from(self.ibrd) * 64 + u64::from(self.fbrd);
        if div64 == 0 {
            return 0.0;
        }
        self.peri_hz as f64 * 4.0 / div64 as f64
    }

    fn frame_cycles(&self) -> u64 {
        self.bit_cycles() * self.frame_bits()
    }

    /// The clocks the baud rate is worked out from.
    pub fn set_clocks(&mut self, peri_hz: u64, sys_hz: u64) {
        self.peri_hz = peri_hz;
        self.sys_hz = sys_hz.max(1);
    }

    /// Move time on to `now`: finish sending, take in arriving bytes, arm
    /// the receive timeout.
    pub fn update(&mut self, now: u64) {
        while !self.tx.is_empty() && self.tx_done <= now {
            let b = self.tx.pop_front().unwrap_or(0);
            self.sent.push(b);
            if !self.tx.is_empty() {
                self.tx_done += self.frame_cycles();
            }
        }
        while !self.incoming.is_empty() && self.rx_next <= now {
            let b = self.incoming.pop_front().unwrap_or(0);
            if self.enabled() && self.cr & 1 << 9 != 0 {
                if self.rx.len() < self.depth() {
                    self.rx.push_back(u16::from(b));
                } else {
                    self.ris_latched |= OEI;
                }
            }
            self.last_rx = self.rx_next;
            self.rt = false;
            self.rx_next += self.frame_cycles();
        }
        if !self.rx.is_empty() && now >= self.last_rx + 32 * self.bit_cycles() {
            self.rt = true;
        }
    }

    /// The next cycle anything happens.
    pub fn next_event(&self) -> Option<u64> {
        let tx = (!self.tx.is_empty()).then_some(self.tx_done);
        let rx = (!self.incoming.is_empty()).then_some(self.rx_next);
        let timeout =
            (!self.rx.is_empty() && !self.rt).then(|| self.last_rx + 32 * self.bit_cycles());
        [tx, rx, timeout].into_iter().flatten().min()
    }

    /// The raw interrupt status.
    fn ris(&self) -> u32 {
        let depth = self.depth();
        // RXIFLSEL: 1/8, 1/4, 1/2, 3/4, 7/8 full.
        let rx_level = match self.ifls >> 3 & 7 {
            0 => 4,
            1 => 8,
            2 => 16,
            3 => 24,
            _ => 28,
        };
        let rx_level = if self.fifo_enabled() { rx_level } else { 1 };
        let tx_level = match self.ifls & 7 {
            0 => 4,
            1 => 8,
            2 => 16,
            3 => 24,
            _ => 28,
        };
        let mut ris = self.ris_latched;
        if self.rx.len() >= rx_level.min(depth) {
            ris |= RXI;
        }
        if self.tx.len() <= tx_level {
            ris |= TXI;
        }
        if self.rt {
            ris |= RTI;
        }
        ris
    }

    pub fn irq(&self) -> bool {
        self.ris() & self.imsc != 0
    }

    /// Queue bytes a terminal sends; they arrive one frame apart from `now`.
    pub fn receive(&mut self, bytes: &[u8], now: u64) {
        if self.incoming.is_empty() {
            self.rx_next = now.max(self.rx_next) + self.frame_cycles();
        }
        self.incoming.extend(bytes);
    }

    /// What has been sent since the last call.
    pub fn take_sent(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.sent)
    }

    /// Everything still queued to send, as if it had gone out.
    pub fn drain(&mut self) -> Vec<u8> {
        let mut out = std::mem::take(&mut self.sent);
        out.extend(self.tx.drain(..));
        out
    }

    pub fn read(&mut self, off: u32, now: u64) -> Option<u32> {
        Some(match off {
            0x000 => match self.rx.pop_front() {
                Some(v) => {
                    if self.rx.is_empty() {
                        self.rt = false;
                    } else {
                        // Reading restarts the timeout's count.
                        self.last_rx = now;
                    }
                    u32::from(v)
                }
                None => 0,
            },
            0x004 => (self.ris_latched & OEI != 0) as u32 * 8,
            0x018 => {
                let busy = !self.tx.is_empty();
                (busy as u32) << 3
                    | (self.rx.is_empty() as u32) << 4
                    | ((self.tx.len() >= self.depth()) as u32) << 5
                    | ((self.rx.len() >= self.depth()) as u32) << 6
                    | (self.tx.is_empty() as u32) << 7
            }
            0x020 => self.ilpr,
            0x024 => self.ibrd,
            0x028 => self.fbrd,
            0x02C => self.lcr_h,
            0x030 => self.cr,
            0x034 => self.ifls,
            0x038 => self.imsc,
            0x03C => self.ris(),
            0x040 => self.ris() & self.imsc,
            0x048 => self.dmacr,
            // PrimeCell identification (datasheet §4.2.8).
            0xFE0 => 0x11,
            0xFE4 => 0x10,
            0xFE8 => 0x34,
            0xFEC => 0x00,
            0xFF0 => 0x0D,
            0xFF4 => 0xF0,
            0xFF8 => 0x05,
            0xFFC => 0xB1,
            _ => return None,
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        match off {
            0x000 => {
                if self.tx.len() < self.depth() {
                    if self.tx.is_empty() {
                        self.tx_done = now + self.frame_cycles();
                    }
                    self.tx.push_back(v as u8);
                }
            }
            0x004 => self.ris_latched &= !OEI,
            0x020 => self.ilpr = v & 0xFF,
            0x024 => self.ibrd = v & 0xFFFF,
            0x028 => self.fbrd = v & 0x3F,
            0x02C => {
                // Turning the FIFOs off flushes them.
                if self.fifo_enabled() && v & 1 << 4 == 0 {
                    self.rx.clear();
                }
                self.lcr_h = v & 0xFF;
            }
            0x030 => self.cr = v & 0xFF87,
            0x034 => self.ifls = v & 0x3F,
            0x038 => self.imsc = v & 0x7FF,
            0x044 => {
                self.ris_latched &= !v;
                if v & RTI != 0 {
                    self.rt = false;
                    self.last_rx = now;
                }
            }
            0x048 => self.dmacr = v & 7,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `uart_init(uart, 115200)` at `clk_peri` = `clk_sys` = 125 MHz:
    /// IBRD 67, FBRD 52 (the SDK's rounding), 8N1 with FIFOs, enabled.
    fn uart_115200() -> Uart {
        let mut u = Uart::default();
        u.set_clocks(125_000_000, 125_000_000);
        u.write(0x024, 67, 0);
        u.write(0x028, 52, 0);
        u.write(0x02C, 3 << 5 | 1 << 4, 0);
        u.write(0x030, 1 | 1 << 8 | 1 << 9, 0);
        u
    }

    #[test]
    fn a_byte_takes_ten_bit_times() {
        let u = uart_115200();
        // Divisor 67 + 52/64 = 67.8125; a bit is 16 × that = 1085 cycles.
        assert_eq!(u.bit_cycles(), 1085);
        assert_eq!(u.frame_cycles(), 10_850);
    }

    #[test]
    fn transmitted_bytes_leave_one_frame_apart() {
        let mut u = uart_115200();
        u.write(0, b'h'.into(), 100);
        u.write(0, b'i'.into(), 100);
        assert_eq!(u.read(0x018, 100).unwrap() & 1 << 3, 1 << 3, "busy");
        assert_eq!(u.next_event(), Some(100 + 10_850));
        u.update(100 + 10_850);
        assert_eq!(u.take_sent(), b"h");
        u.update(100 + 2 * 10_850);
        assert_eq!(u.take_sent(), b"i");
        assert_eq!(
            u.read(0x018, 0).unwrap() & (1 << 7 | 1 << 3),
            1 << 7,
            "TXFE, idle"
        );
    }

    #[test]
    fn received_bytes_raise_the_timeout_interrupt() {
        let mut u = uart_115200();
        // uart_set_irq_enables(rx): RXIM | RTIM, RX level 1/8.
        u.write(0x034, 0, 0);
        u.write(0x038, RXI | RTI, 0);
        u.receive(b"ab", 0);
        u.update(2 * 10_850);
        assert!(
            !u.irq(),
            "two bytes: below the 1/8 level, before the timeout"
        );
        let timeout = u.next_event().unwrap();
        assert_eq!(timeout, 2 * 10_850 + 32 * 1085);
        u.update(timeout);
        assert!(u.irq());
        assert_eq!(u.read(0x040, 0), Some(RTI));
        assert_eq!(u.read(0, 0), Some(u32::from(b'a')));
        assert_eq!(u.read(0, 0), Some(u32::from(b'b')));
        assert!(!u.irq(), "an empty FIFO clears the timeout");
        // Four bytes reach the level.
        u.receive(b"wxyz", timeout);
        u.update(timeout + 4 * 10_850);
        assert_eq!(u.read(0x03C, 0).unwrap() & RXI, RXI);
    }

    #[test]
    fn an_overrun_loses_the_byte_and_latches() {
        let mut u = uart_115200();
        u.write(0x02C, 3 << 5, 0); // FIFOs off: one byte of holding register
        u.receive(b"12", 0);
        u.update(3 * 10_850);
        assert_eq!(u.read(0, 0), Some(u32::from(b'1')));
        assert_eq!(u.read(0x03C, 0).unwrap() & OEI, OEI);
        u.write(0x044, OEI, 0);
        assert_eq!(u.read(0x03C, 0).unwrap() & OEI, 0);
    }
}
