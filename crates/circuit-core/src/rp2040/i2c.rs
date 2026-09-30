// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040's two I²C controllers, Synopsys DW_apb_i2c (datasheet §4.3;
//! pico-sdk `hardware/regs/i2c.h`), as masters on the circuit's
//! transaction-level bus ([`crate::i2c`]).
//!
//! Every write to `IC_DATA_CMD` queues a command (a byte to send, or a read,
//! with its STOP and RESTART flags) in the 16-entry transmit FIFO. The
//! controller works through them one at a time on the model's clock: a
//! START, the address byte (from `IC_TAR`, with the command's direction)
//! whenever a transaction begins, the direction changes or RESTART asks,
//! then the data byte, then a STOP if the command asks — nine SCL periods a
//! byte, one for START and STOP, an SCL period being `FS_SCL_HCNT +
//! FS_SCL_LCNT` cycles of `clk_sys` (the SDK always programs fast mode's
//! counts). What went on the wire is reported as [`I2cEvent`]s for the
//! board to deliver; the acknowledge of an address and the bytes read come
//! from the snapshot of the bus the board took before the run.
//!
//! Model choices, as for the Uno's TWI and the ESP32-C3's controller:
//!
//! * No waveforms: SDA and SCL stay at their pull-ups. A slave that is not
//!   there does not acknowledge its address, which aborts the transfer with
//!   `ABRT_7B_ADDR_NOACK` as the SDK expects; data bytes are always
//!   acknowledged. A master-receiver acknowledges every byte but one with
//!   STOP.
//! * No arbitration, clock stretching, spike filter or bus timeouts; slave
//!   mode and DMA are not modelled.

use crate::i2c::{I2cEvent, I2cSnapshot};
use std::collections::VecDeque;

pub const I2C0_BASE: u32 = 0x4004_4000;
pub const I2C1_BASE: u32 = 0x4004_8000;
const FIFO_DEPTH: usize = 16;

/// Raw interrupt bits.
const RX_UNDER: u32 = 1 << 0;
const RX_OVER: u32 = 1 << 1;
const RX_FULL: u32 = 1 << 2;
const TX_OVER: u32 = 1 << 3;
const TX_EMPTY: u32 = 1 << 4;
const TX_ABRT: u32 = 1 << 6;
const ACTIVITY: u32 = 1 << 8;
const STOP_DET: u32 = 1 << 9;
const START_DET: u32 = 1 << 10;
const RESTART_DET: u32 = 1 << 12;
/// The latched ones (everything but the FIFO levels).
const LATCHED: u32 =
    RX_UNDER | RX_OVER | TX_OVER | TX_ABRT | ACTIVITY | STOP_DET | START_DET | RESTART_DET;

/// `IC_TX_ABRT_SOURCE` bits.
pub const ABRT_7B_ADDR_NOACK: u32 = 1 << 0;
const ABRT_USER_ABRT: u32 = 1 << 16;

#[derive(Clone, Copy, Debug)]
struct Command {
    data: u8,
    read: bool,
    stop: bool,
    restart: bool,
}

/// What finishes when the command on the wire does.
#[derive(Clone, Copy, Debug)]
struct InFlight {
    done: u64,
    rx: Option<u8>,
    stop: bool,
    abort: u32,
}

pub struct I2c {
    con: u32,
    tar: u32,
    sar: u32,
    hcnt: [u32; 2],
    lcnt: [u32; 2],
    intr_mask: u32,
    rx_tl: u32,
    tx_tl: u32,
    enable: u32,
    sda_hold: u32,
    sda_setup: u32,
    ack_general_call: u32,
    fs_spklen: u32,
    dma_cr: u32,
    raw: u32,
    abort_source: u32,
    tx: VecDeque<Command>,
    rx: VecDeque<u8>,
    in_flight: Option<InFlight>,
    /// A transaction is open (START sent, no STOP yet) with this address and
    /// direction.
    open: Option<(u8, bool)>,
    /// When the wire is free for the next command.
    free_at: u64,
    bus: I2cSnapshot,
    traffic: Vec<I2cEvent>,
}

impl Default for I2c {
    fn default() -> Self {
        I2c {
            con: 0x65,
            tar: 0x55,
            sar: 0x55,
            hcnt: [0x28, 0x06],
            lcnt: [0x2F, 0x0D],
            intr_mask: 0x8FF,
            rx_tl: 0,
            tx_tl: 0,
            enable: 0,
            sda_hold: 1,
            sda_setup: 0x64,
            ack_general_call: 1,
            fs_spklen: 7,
            dma_cr: 0,
            raw: 0,
            abort_source: 0,
            tx: VecDeque::new(),
            rx: VecDeque::new(),
            in_flight: None,
            open: None,
            free_at: 0,
            bus: I2cSnapshot::default(),
            traffic: Vec::new(),
        }
    }
}

impl I2c {
    fn enabled(&self) -> bool {
        self.enable & 1 != 0
    }

    /// One SCL period in `clk_sys` cycles, from the counts of the speed mode
    /// `IC_CON` selects.
    fn scl_cycles(&self) -> u64 {
        let fast = self.con >> 1 & 3 != 1;
        let i = fast as usize;
        u64::from(self.hcnt[i] + self.lcnt[i]).max(16)
    }

    /// What the circuit has wired to this controller's pins, for the coming
    /// run.
    pub fn set_bus(&mut self, bus: I2cSnapshot) {
        self.bus = bus;
    }

    /// What went on the wire since the last call.
    pub fn take_traffic(&mut self) -> Vec<I2cEvent> {
        std::mem::take(&mut self.traffic)
    }

    /// Log what the controller did on the wire, and let the bus snapshot
    /// follow it so a register-file slave's pointer moves as it would.
    fn record(&mut self, ev: I2cEvent) {
        self.bus.note(&ev);
        self.traffic.push(ev);
    }

    /// Carry what the circuit side knows across a reset of the block.
    pub fn carry_over(&mut self, old: I2c) {
        self.bus = old.bus;
        self.traffic = old.traffic;
    }

    /// Put the next command on the wire at `t`.
    fn start_next(&mut self, t: u64) {
        let Some(cmd) = self.tx.pop_front() else {
            return;
        };
        let bit = self.scl_cycles();
        let addr = (self.tar & 0x7F) as u8;
        let mut cycles = 0;
        let mut abort = 0;
        let mut stop = cmd.stop;
        let needs_address = match self.open {
            None => {
                cycles += bit;
                self.raw |= START_DET | ACTIVITY;
                true
            }
            Some((_, dir)) => {
                if cmd.restart || dir != cmd.read {
                    cycles += bit;
                    self.raw |= RESTART_DET;
                    true
                } else {
                    false
                }
            }
        };
        let mut rx = None;
        if needs_address {
            let ack = self.bus.responds(addr);
            self.record(I2cEvent::Addressed {
                addr,
                read: cmd.read,
                ack,
            });
            cycles += 9 * bit;
            if !ack {
                // The address went unanswered: stop, and (when the address
                // phase ends) flush what is still queued.
                abort = ABRT_7B_ADDR_NOACK;
                stop = true;
            } else {
                self.open = Some((addr, cmd.read));
            }
        }
        if abort == 0 {
            if cmd.read {
                let byte = self.bus.take_readable(addr);
                self.record(I2cEvent::Read {
                    byte,
                    ack: !cmd.stop,
                });
                rx = Some(byte);
            } else {
                self.record(I2cEvent::Written(cmd.data));
            }
            cycles += 9 * bit;
        }
        if stop {
            self.record(I2cEvent::Stopped);
            cycles += bit;
            self.open = None;
        }
        self.in_flight = Some(InFlight {
            done: t + cycles,
            rx,
            stop,
            abort,
        });
    }

    /// Move the wire on to `now`.
    pub fn update(&mut self, now: u64) {
        loop {
            if let Some(f) = self.in_flight {
                if f.done > now {
                    return;
                }
                self.in_flight = None;
                self.free_at = f.done;
                if let Some(b) = f.rx {
                    if self.rx.len() < FIFO_DEPTH {
                        self.rx.push_back(b);
                    } else {
                        self.raw |= RX_OVER;
                    }
                }
                if f.abort != 0 {
                    // TX_FLUSH_CNT: the commands flushed with the aborted one.
                    let flushed = self.tx.len() as u32 + 1;
                    self.tx.clear();
                    self.abort_source |= f.abort | flushed << 23;
                    self.raw |= TX_ABRT;
                }
                if f.stop {
                    self.raw |= STOP_DET;
                }
            }
            if !self.enabled() || self.tx.is_empty() {
                return;
            }
            // The next command follows the last one without a gap (a write
            // to an idle controller moved `free_at` up to its own time).
            self.start_next(self.free_at);
        }
    }

    pub fn next_event(&self) -> Option<u64> {
        self.in_flight.map(|f| f.done)
    }

    fn raw_intr(&self) -> u32 {
        let mut raw = self.raw & LATCHED;
        let tx_done = self.con & 1 << 8 == 0 || self.in_flight.is_none();
        if self.tx.len() as u32 <= self.tx_tl && tx_done {
            raw |= TX_EMPTY;
        }
        if self.rx.len() as u32 > self.rx_tl {
            raw |= RX_FULL;
        }
        raw
    }

    pub fn irq(&self) -> bool {
        self.raw_intr() & self.intr_mask != 0
    }

    pub fn read(&mut self, off: u32) -> Option<u32> {
        Some(match off {
            0x00 => self.con,
            0x04 => self.tar,
            0x08 => self.sar,
            0x10 => match self.rx.pop_front() {
                Some(b) => u32::from(b),
                None => {
                    self.raw |= RX_UNDER;
                    0
                }
            },
            0x14 => self.hcnt[0],
            0x18 => self.lcnt[0],
            0x1C => self.hcnt[1],
            0x20 => self.lcnt[1],
            0x2C => self.raw_intr() & self.intr_mask,
            0x30 => self.intr_mask,
            0x34 => self.raw_intr(),
            0x38 => self.rx_tl,
            0x3C => self.tx_tl,
            // IC_CLR_INTR clears every latched bit and the abort source.
            0x40 => {
                let any = (self.raw & LATCHED != 0) as u32;
                self.raw &= !LATCHED;
                self.abort_source = 0;
                any
            }
            0x44..=0x68 | 0xA8 => {
                let bit = match off {
                    0x44 => RX_UNDER,
                    0x48 => RX_OVER,
                    0x4C => TX_OVER,
                    0x54 => TX_ABRT,
                    0x5C => ACTIVITY,
                    0x60 => STOP_DET,
                    0x64 => START_DET,
                    0xA8 => RESTART_DET,
                    _ => 0,
                };
                let was = (self.raw & bit != 0) as u32;
                self.raw &= !bit;
                if bit == TX_ABRT {
                    self.abort_source = 0;
                }
                was
            }
            0x6C => self.enable,
            0x70 => {
                let busy = self.in_flight.is_some() || self.open.is_some();
                busy as u32
                    | ((self.tx.len() < FIFO_DEPTH) as u32) << 1
                    | (self.tx.is_empty() as u32) << 2
                    | (!self.rx.is_empty() as u32) << 3
                    | ((self.rx.len() >= FIFO_DEPTH) as u32) << 4
                    | (busy as u32) << 5
            }
            0x74 => self.tx.len() as u32,
            0x78 => self.rx.len() as u32,
            0x7C => self.sda_hold,
            0x80 => self.abort_source,
            0x88 => self.dma_cr,
            0x94 => self.sda_setup,
            0x98 => self.ack_general_call,
            0x9C => self.enable & 1,
            0xA0 => self.fs_spklen,
            // COMP_PARAM_1 reads zero on the RP2040 (its reset value).
            0xF4 => 0,
            0xF8 => 0x3230_312A,
            0xFC => 0x4457_0140,
            _ => return None,
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        match off {
            0x00 => self.con = v & 0x7FF,
            0x04 => self.tar = v & 0xFFF,
            0x08 => self.sar = v & 0x3FF,
            0x10 => {
                if self.tx.len() >= FIFO_DEPTH {
                    self.raw |= TX_OVER;
                } else {
                    self.tx.push_back(Command {
                        data: v as u8,
                        read: v & 1 << 8 != 0,
                        stop: v & 1 << 9 != 0,
                        restart: v & 1 << 10 != 0,
                    });
                    self.free_at = self.free_at.max(now);
                    self.update(now);
                }
            }
            0x14 => self.hcnt[0] = v & 0xFFFF,
            0x18 => self.lcnt[0] = v & 0xFFFF,
            0x1C => self.hcnt[1] = v & 0xFFFF,
            0x20 => self.lcnt[1] = v & 0xFFFF,
            0x30 => self.intr_mask = v & 0x1FFF,
            0x38 => self.rx_tl = v & 0xFF,
            0x3C => self.tx_tl = v & 0xFF,
            0x6C => {
                if v & 2 != 0 {
                    // ABORT: flush the transmit FIFO and stop.
                    self.tx.clear();
                    self.abort_source |= ABRT_USER_ABRT;
                    self.raw |= TX_ABRT;
                }
                if v & 1 == 0 {
                    // Disabling flushes both FIFOs.
                    self.tx.clear();
                    self.rx.clear();
                    self.open = None;
                }
                self.enable = v & 5;
                self.free_at = self.free_at.max(now);
                self.update(now);
            }
            0x7C => self.sda_hold = v,
            0x84 => {}
            0x88 => self.dma_cr = v & 3,
            0x8C | 0x90 => {}
            0x94 => self.sda_setup = v & 0xFF,
            0x98 => self.ack_general_call = v & 1,
            0xA0 => self.fs_spklen = v & 0xFF,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `i2c_init(i2c0, 100000)` at 200 MHz: period 2000 cycles, LCNT 1200,
    /// HCNT 800, fast-mode counts, TX_EMPTY_CTRL, enabled; talking to 0x27.
    fn master() -> I2c {
        let mut i = I2c::default();
        i.write(0x00, 0x65 | 1 << 8, 0);
        i.write(0x1C, 800, 0);
        i.write(0x20, 1200, 0);
        i.write(0x04, 0x27, 0);
        i.write(0x6C, 1, 0);
        i
    }

    fn with_display(i: &mut I2c) {
        let mut bus = I2cSnapshot::default();
        bus.add(0x27, [0xA5, 0x5A]);
        i.set_bus(bus);
    }

    #[test]
    fn a_write_takes_start_address_data_and_stop() {
        let mut i = master();
        with_display(&mut i);
        // i2c_write_blocking(0x27, [0x08], stop).
        i.write(0x10, 0x08 | 1 << 9, 100);
        assert_eq!(i.read(0x34).unwrap() & TX_EMPTY, 0, "shifting out");
        // START + 9 address bits + 9 data bits + STOP = 20 periods.
        assert_eq!(i.next_event(), Some(100 + 20 * 2000));
        i.update(100 + 20 * 2000);
        let raw = i.read(0x34).unwrap();
        assert_ne!(raw & TX_EMPTY, 0);
        assert_ne!(raw & STOP_DET, 0);
        assert_eq!(
            i.take_traffic(),
            [
                I2cEvent::Addressed {
                    addr: 0x27,
                    read: false,
                    ack: true
                },
                I2cEvent::Written(0x08),
                I2cEvent::Stopped
            ]
        );
        assert_eq!(i.read(0x80), Some(0), "no abort");
        i.read(0x60);
        assert_eq!(
            i.read(0x34).unwrap() & STOP_DET,
            0,
            "cleared by its register"
        );
    }

    #[test]
    fn an_absent_address_aborts_the_transfer() {
        let mut i = master();
        i.write(0x10, 0x01, 0);
        i.write(0x10, 0x02 | 1 << 9, 0);
        i.update(1_000_000);
        assert_eq!(
            i.read(0x80).unwrap() & ABRT_7B_ADDR_NOACK,
            ABRT_7B_ADDR_NOACK
        );
        assert_ne!(i.read(0x34).unwrap() & (TX_ABRT | STOP_DET), 0);
        assert_eq!(i.read(0x74), Some(0), "the rest was flushed");
        assert_eq!(
            i.take_traffic(),
            [
                I2cEvent::Addressed {
                    addr: 0x27,
                    read: false,
                    ack: false
                },
                I2cEvent::Stopped
            ]
        );
        // Reading IC_CLR_TX_ABRT clears the flag and the source.
        i.read(0x54);
        assert_eq!(i.read(0x80), Some(0));
    }

    #[test]
    fn reads_fill_the_receive_fifo_from_the_snapshot() {
        let mut i = master();
        with_display(&mut i);
        // Two reads, the second with STOP.
        i.write(0x10, 1 << 8, 0);
        i.write(0x10, 1 << 8 | 1 << 9, 0);
        i.update(10_000_000);
        assert_eq!(i.read(0x78), Some(2));
        assert_eq!(i.read(0x10), Some(0xA5));
        assert_eq!(i.read(0x10), Some(0x5A));
        let t = i.take_traffic();
        assert_eq!(
            t[1],
            I2cEvent::Read {
                byte: 0xA5,
                ack: true
            }
        );
        assert_eq!(
            t[2],
            I2cEvent::Read {
                byte: 0x5A,
                ack: false
            }
        );
        assert_eq!(t[3], I2cEvent::Stopped);
    }

    #[test]
    fn a_direction_change_sends_a_repeated_start() {
        let mut i = master();
        with_display(&mut i);
        // Write a register pointer without STOP, then read with RESTART.
        i.write(0x10, 0x10, 0);
        i.write(0x10, 1 << 8 | 1 << 9 | 1 << 10, 0);
        i.update(10_000_000);
        let t = i.take_traffic();
        assert_eq!(t.len(), 5, "{t:?}");
        assert_eq!(
            t[2],
            I2cEvent::Addressed {
                addr: 0x27,
                read: true,
                ack: true
            }
        );
    }
}
