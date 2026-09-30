// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040's two SPI controllers, ARM PrimeCell PL022s (datasheet §4.4;
//! pico-sdk `hardware/regs/spi.h`; the PL022 TRM, ARM DDI 0194, §2.5 for
//! the Motorola SPI frame format), as masters.
//!
//! Unlike the UART and I²C, the SPI master puts its waveform on the pins:
//! every SCK, TX (MOSI) and CSn edge of a frame is reported with its exact
//! cycle, so parts that read pin traces (a 74HC595 on hardware SPI) see each
//! bit. A frame's edges are all produced when it starts, stamped with the
//! times they fall on; the receive side is worked out at the same moment.
//!
//! Model choices:
//!
//! * Motorola SPI format only (`FRF` 0), all four clock modes, 4..16-bit
//!   frames, MSB first. The TI and National Microwire formats and slave
//!   mode are not modelled.
//! * What RX (MISO) reads: the transmitted bits under `SSPCR1.LBM`, or when
//!   the MISO pin is wired to the MOSI pin; otherwise the MISO pin's level
//!   when the frame starts, held for the whole frame (the circuit only
//!   meets the chip at timestep boundaries, and parts that answer inside a
//!   run do not see SPI frames bit by bit).
//! * CSn (when a pin has the SPI CSn function) goes low for each frame.
//! * DMA requests are not modelled; the receive timeout interrupt is raised
//!   whenever the receive FIFO holds data and the controller is idle.

use std::collections::VecDeque;

pub const SPI0_BASE: u32 = 0x4003_C000;
pub const SPI1_BASE: u32 = 0x4004_0000;
const FIFO_DEPTH: usize = 8;

/// Pin roles, as the GPIO function table numbers them (`gpio & 3`).
pub const ROLE_RX: usize = 0;
pub const ROLE_CSN: usize = 1;
pub const ROLE_SCK: usize = 2;
pub const ROLE_TX: usize = 3;

/// Interrupt bits.
const RORI: u32 = 1 << 0;
const RTI: u32 = 1 << 1;
const RXI: u32 = 1 << 2;
const TXI: u32 = 1 << 3;

/// What the board decides about the receive line for the next frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RxSource {
    /// A level held for the frame.
    Level(bool),
    /// The MISO pin is wired to the MOSI pin.
    Loop,
}

pub struct Spi {
    cr0: u32,
    cr1: u32,
    cpsr: u32,
    imsc: u32,
    ris_latched: u32,
    dmacr: u32,
    tx: VecDeque<u16>,
    rx: VecDeque<u16>,
    /// The frame on the wire: when it ends and what it received.
    busy_until: Option<(u64, u16)>,
    /// Output edges: (cycle, role, level).
    edges: Vec<(u64, usize, bool)>,
    /// How the receive line reads, as the board set it.
    pub rx_source: RxSource,
    peri_hz: u64,
    sys_hz: u64,
}

impl Default for Spi {
    fn default() -> Self {
        Spi {
            cr0: 0,
            cr1: 0,
            cpsr: 0,
            imsc: 0,
            ris_latched: 0,
            dmacr: 0,
            tx: VecDeque::new(),
            rx: VecDeque::new(),
            busy_until: None,
            edges: Vec::new(),
            rx_source: RxSource::Level(false),
            peri_hz: 125_000_000,
            sys_hz: 125_000_000,
        }
    }
}

impl Spi {
    fn enabled(&self) -> bool {
        self.cr1 & 2 != 0
    }

    fn bits(&self) -> u32 {
        (self.cr0 & 0xF).max(3) + 1
    }

    fn cpol(&self) -> bool {
        self.cr0 & 1 << 6 != 0
    }

    fn cpha(&self) -> bool {
        self.cr0 & 1 << 7 != 0
    }

    pub fn set_clocks(&mut self, peri_hz: u64, sys_hz: u64) {
        self.peri_hz = peri_hz.max(1);
        self.sys_hz = sys_hz.max(1);
    }

    /// One bit in `clk_sys` cycles: CPSDVSR × (1 + SCR) `clk_peri` periods.
    fn bit_cycles(&self) -> u64 {
        let div = u64::from(self.cpsr & 0xFE).max(2) * (1 + u64::from(self.cr0 >> 8 & 0xFF));
        (div * self.sys_hz / self.peri_hz).max(2)
    }

    /// The idle levels of the outputs, reported whenever the configuration
    /// changes: SCK at CPOL, CSn high.
    fn idle(&mut self, now: u64) {
        let cpol = self.cpol();
        self.edges.push((now, ROLE_SCK, cpol));
        self.edges.push((now, ROLE_CSN, true));
    }

    /// Start the next frame at `t`.
    fn start_frame(&mut self, t: u64) {
        let Some(word) = self.tx.pop_front() else {
            return;
        };
        let n = self.bits();
        let bit = self.bit_cycles();
        let half = bit / 2;
        let cpol = self.cpol();
        let loopback = self.cr1 & 1 != 0 || self.rx_source == RxSource::Loop;
        self.edges.push((t, ROLE_CSN, false));
        let mut rx = 0u16;
        for i in 0..n {
            let b = word >> (n - 1 - i) & 1 != 0;
            let t0 = t + u64::from(i) * bit;
            if self.cpha() {
                // Data changes on the leading edge, is sampled on the
                // trailing one.
                self.edges.push((t0, ROLE_SCK, !cpol));
                self.edges.push((t0, ROLE_TX, b));
                self.edges.push((t0 + half, ROLE_SCK, cpol));
            } else {
                // Data is set up half a bit before the sampling edge.
                self.edges.push((t0, ROLE_TX, b));
                self.edges.push((t0 + half, ROLE_SCK, !cpol));
                self.edges.push((t0 + bit, ROLE_SCK, cpol));
            }
            let sample = match (loopback, self.rx_source) {
                (true, _) => b,
                (false, RxSource::Level(l)) => l,
                (false, RxSource::Loop) => b,
            };
            rx = rx << 1 | sample as u16;
        }
        let end = t + u64::from(n) * bit;
        self.edges.push((end, ROLE_CSN, true));
        self.busy_until = Some((end, rx));
    }

    /// Finish frames and start queued ones up to `now`.
    pub fn update(&mut self, now: u64) {
        loop {
            if let Some((end, rx)) = self.busy_until {
                if end > now {
                    return;
                }
                self.busy_until = None;
                if self.rx.len() < FIFO_DEPTH {
                    self.rx.push_back(rx);
                } else {
                    self.ris_latched |= RORI;
                }
                if self.enabled() && !self.tx.is_empty() {
                    self.start_frame(end);
                    continue;
                }
                return;
            }
            if !self.enabled() || self.tx.is_empty() {
                return;
            }
            self.start_frame(now);
        }
    }

    pub fn next_event(&self) -> Option<u64> {
        self.busy_until.map(|(t, _)| t)
    }

    /// Output edges since the last call: (cycle, role, level).
    pub fn take_edges(&mut self) -> Vec<(u64, usize, bool)> {
        std::mem::take(&mut self.edges)
    }

    fn ris(&self) -> u32 {
        let mut ris = self.ris_latched;
        if self.tx.len() <= FIFO_DEPTH / 2 {
            ris |= TXI;
        }
        if self.rx.len() >= FIFO_DEPTH / 2 {
            ris |= RXI;
        }
        if !self.rx.is_empty() && self.busy_until.is_none() && self.tx.is_empty() {
            ris |= RTI;
        }
        ris
    }

    pub fn irq(&self) -> bool {
        self.ris() & self.imsc != 0
    }

    pub fn read(&mut self, off: u32) -> Option<u32> {
        Some(match off {
            0x00 => self.cr0,
            0x04 => self.cr1,
            0x08 => u32::from(self.rx.pop_front().unwrap_or(0)),
            0x0C => {
                let busy = self.busy_until.is_some() || !self.tx.is_empty();
                (self.tx.is_empty() as u32)
                    | ((self.tx.len() < FIFO_DEPTH) as u32) << 1
                    | (!self.rx.is_empty() as u32) << 2
                    | ((self.rx.len() >= FIFO_DEPTH) as u32) << 3
                    | (busy as u32) << 4
            }
            0x10 => self.cpsr,
            0x14 => self.imsc,
            0x18 => self.ris(),
            0x1C => self.ris() & self.imsc,
            0x24 => self.dmacr,
            // PrimeCell identification (datasheet §4.4.4).
            0xFE0 => 0x22,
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
            0x00 => {
                self.cr0 = v & 0xFFFF;
                self.idle(now);
            }
            0x04 => {
                self.cr1 = v & 0xF;
                self.idle(now);
                self.update(now);
            }
            0x08 => {
                if self.tx.len() < FIFO_DEPTH {
                    self.tx.push_back(v as u16);
                    self.update(now);
                }
            }
            0x10 => self.cpsr = v & 0xFF,
            0x14 => self.imsc = v & 0xF,
            0x20 => self.ris_latched &= !(v & (RORI | RTI)),
            0x24 => self.dmacr = v & 3,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// spi_init at 1 MHz from a 125 MHz clk_peri: CPSDVSR 2, SCR 61 (the
    /// SDK's search), 8-bit mode 0, enabled.
    fn master() -> Spi {
        let mut s = Spi::default();
        s.set_clocks(125_000_000, 125_000_000);
        s.write(0x10, 2, 0);
        s.write(0x00, 61 << 8 | 7, 0);
        s.write(0x04, 2, 0);
        s.take_edges();
        s
    }

    #[test]
    fn a_frame_takes_eight_bit_times_and_draws_its_waveform() {
        let mut s = master();
        // 2 × 62 = 124 cycles a bit.
        assert_eq!(s.bit_cycles(), 124);
        s.write(0x08, 0xA5, 1000);
        assert_eq!(s.read(0x0C).unwrap() & 1 << 4, 1 << 4, "busy");
        assert_eq!(s.next_event(), Some(1000 + 8 * 124));
        let e = s.take_edges();
        // Mode 0: MOSI set, SCK up half a bit later, down at the bit's end.
        let tx: Vec<(u64, bool)> = e
            .iter()
            .filter(|x| x.1 == ROLE_TX)
            .map(|x| (x.0, x.2))
            .collect();
        let bits: Vec<bool> = tx.iter().map(|x| x.1).collect();
        assert_eq!(bits, [true, false, true, false, false, true, false, true]);
        assert_eq!(tx[1].0, 1000 + 124);
        let sck: Vec<(u64, bool)> = e
            .iter()
            .filter(|x| x.1 == ROLE_SCK)
            .map(|x| (x.0, x.2))
            .collect();
        assert_eq!(sck[0], (1062, true));
        assert_eq!(sck[1], (1124, false));
        assert_eq!(sck.len(), 16);
        s.update(1000 + 8 * 124);
        assert_eq!(s.read(0x08), Some(0), "MISO held low");
    }

    #[test]
    fn loopback_returns_what_was_sent() {
        let mut s = master();
        s.write(0x04, 2 | 1, 0); // LBM
        s.write(0x08, 0x3C, 0);
        s.update(10_000);
        assert_eq!(s.read(0x08), Some(0x3C));
        s.write(0x04, 2, 0);
        s.rx_source = RxSource::Loop;
        s.write(0x08, 0x81, 10_000);
        s.update(20_000);
        assert_eq!(s.read(0x08), Some(0x81), "MISO wired to MOSI");
        s.rx_source = RxSource::Level(true);
        s.write(0x08, 0x00, 20_000);
        s.update(30_000);
        assert_eq!(s.read(0x08), Some(0xFF), "MISO held high");
    }

    #[test]
    fn queued_frames_follow_back_to_back() {
        let mut s = master();
        for b in [1, 2, 3] {
            s.write(0x08, b, 0);
        }
        s.update(8 * 124);
        assert_eq!(s.next_event(), Some(16 * 124), "the second started at once");
        s.update(24 * 124);
        assert_eq!(s.read(0x0C).unwrap() & 1 << 4, 0, "idle");
        assert_eq!(s.read(0x0C).unwrap() >> 2 & 1, 1, "three words to read");
    }

    #[test]
    fn mode_3_changes_data_on_the_falling_edge() {
        let mut s = master();
        s.write(0x00, 61 << 8 | 3 << 6 | 7, 0);
        s.take_edges();
        s.write(0x08, 0x80, 0);
        let e = s.take_edges();
        // Idle high; the first edge (at 0) falls with MOSI's first bit.
        assert!(e.contains(&(0, ROLE_SCK, false)));
        assert!(e.contains(&(0, ROLE_TX, true)));
        assert!(e.contains(&(62, ROLE_SCK, true)));
    }
}
