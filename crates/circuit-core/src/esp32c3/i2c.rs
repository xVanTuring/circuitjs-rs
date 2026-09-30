// SPDX-License-Identifier: GPL-2.0-or-later
//! The I²C controller (`I2C_EXT0`), as a bus master.
//!
//! Register layout and reset values are from
//! `soc/esp32c3/register/soc/i2c_reg.h`; the way software drives it from
//! `hal/esp32c3/include/hal/i2c_ll.h`. A master transfer is a command list:
//! software fills the TX FIFO through `DATA`, writes up to eight commands
//! into `COMD0..7` — `op_code` 6 (re)start, 1 write, 3 read, 2 stop, 4 end,
//! with `byte_num`, `ack_en`, `ack_exp` and `ack_val` — and sets
//! `CTR.TRANS_START`. The controller runs the list from `COMD0`, sets each
//! command's `done` bit, and stops at a STOP (`TRANS_COMPLETE` interrupt),
//! an END (`END_DETECT`, the bus stays held for the next list), or a NACK
//! where an acknowledge was expected (`NACK`).
//!
//! The wire is not simulated bit by bit; bytes travel on the circuit's
//! transaction-level bus, [`crate::i2c`], whose module comment explains why.
//! The board hands the controller a [`I2cSnapshot`] of what is wired to its
//! SDA and SCL pads before the chip runs, and takes the [`I2cEvent`]s back
//! afterwards.
//!
//! Model choices:
//! * A command list takes as long as its bits would on the wire: one SCL
//!   period for a (re)start or stop, nine per byte. The period is
//!   `SCL_LOW_PERIOD + 1 + SCL_HIGH_PERIOD + SCL_WAIT_HIGH_PERIOD` cycles
//!   of the source clock (40 MHz XTAL, or 17.5 MHz RC_FAST with
//!   `SCLK_SEL`) divided by `SCLK_DIV_NUM + 1`. The whole list is carried
//!   out when that time is up.
//! * An address answers when the snapshot says something is wired there;
//!   every data byte to an answering address is acknowledged. A read takes
//!   the addressed device's queued bytes, then all-ones.
//! * No arbitration, clock stretching, timeouts or bus-clear pulses: the
//!   bus-clear request (`SCL_RST_SLV_EN`) finishes at once. Slave mode, the
//!   FIFO watermark interrupts and the non-FIFO RAM access are stored or
//!   approximated, not modelled.

use crate::i2c::{I2cEvent, I2cSnapshot, RELEASED};
use std::collections::VecDeque;

use super::TICKS_PER_SECOND;

pub const BASE: u32 = 0x6001_3000;
/// `I2CEXT0_SCL_OUT_IDX`, `I2CEXT0_SDA_OUT_IDX`.
pub const SIG_SCL: u32 = 53;
pub const SIG_SDA: u32 = 54;

const SCL_LOW_PERIOD: u32 = 0x00;
const CTR: u32 = 0x04;
const SR: u32 = 0x08;
const FIFO_ST: u32 = 0x14;
const FIFO_CONF: u32 = 0x18;
const DATA: u32 = 0x1C;
const INT_RAW: u32 = 0x20;
const INT_CLR: u32 = 0x24;
const INT_ENA: u32 = 0x28;
const INT_STATUS: u32 = 0x2C;
const SCL_HIGH_PERIOD: u32 = 0x38;
const CLK_CONF: u32 = 0x54;
const COMD0: u32 = 0x58;
const COMMANDS: u32 = 8;
const SCL_SP_CONF: u32 = 0x80;
const DATE: u32 = 0xF8;
const TXFIFO_MEM: u32 = 0x100;
const RXFIFO_MEM: u32 = 0x180;

const TRANS_START: u32 = 1 << 5;
const FSM_RST: u32 = 1 << 10;
const CONF_UPGATE: u32 = 1 << 11;
const RX_FIFO_RST: u32 = 1 << 12;
const TX_FIFO_RST: u32 = 1 << 13;
const CMD_DONE: u32 = 1 << 31;

pub const INT_RXFIFO_WM: u32 = 1 << 0;
pub const INT_TXFIFO_WM: u32 = 1 << 1;
pub const INT_RXFIFO_OVF: u32 = 1 << 2;
pub const INT_END_DETECT: u32 = 1 << 3;
pub const INT_BYTE_TRANS_DONE: u32 = 1 << 4;
pub const INT_MST_TXFIFO_UDF: u32 = 1 << 6;
pub const INT_TRANS_COMPLETE: u32 = 1 << 7;
pub const INT_TRANS_START: u32 = 1 << 9;
pub const INT_NACK: u32 = 1 << 10;
pub const INT_TXFIFO_OVF: u32 = 1 << 11;
pub const INT_RXFIFO_UDF: u32 = 1 << 12;

const OP_WRITE: u32 = 1;
const OP_STOP: u32 = 2;
const OP_READ: u32 = 3;
const OP_END: u32 = 4;
const OP_RESTART: u32 = 6;

const FIFO_LEN: usize = 32;
/// SCL period when the timing registers have not been set: 100 kHz.
const DEFAULT_SCL_TICKS: u64 = TICKS_PER_SECOND / 100_000;

/// Reset values that are not zero (`i2c_reg.h`).
const RESETS: &[(u32, u32)] = &[
    (0x004, 0x0000_020B),
    (0x00C, 0x0000_0010),
    (0x018, 0x0000_408B),
    (0x040, 0x0000_0008),
    (0x044, 0x0000_0008),
    (0x048, 0x0000_0008),
    (0x04C, 0x0000_0008),
    (0x050, 0x0000_0300),
    (0x054, 0x0020_0000),
    (0x078, 0x0000_0010),
    (0x07C, 0x0000_0010),
    (DATE, 0x2007_0201),
];

pub struct I2c {
    /// Registers 0x00..=0xF8 as written.
    regs: [u32; (DATE / 4) as usize + 1],
    tx: VecDeque<u8>,
    rx: VecDeque<u8>,
    int_raw: u32,
    /// Between a start and a stop.
    busy: bool,
    /// The next byte written is an address.
    expect_address: bool,
    /// The address of the transfer in progress, its direction, and whether
    /// it answered.
    addressed: Option<(u8, bool, bool)>,
    /// The acknowledge level the last written byte got back (`RESP_REC`).
    resp_rec: bool,
    /// When the command list started with `TRANS_START` finishes.
    pending: Option<u64>,
    bus: I2cSnapshot,
    traffic: Vec<I2cEvent>,
}

impl Default for I2c {
    fn default() -> Self {
        let mut regs = [0u32; (DATE / 4) as usize + 1];
        for &(off, v) in RESETS {
            regs[(off / 4) as usize] = v;
        }
        I2c {
            regs,
            tx: VecDeque::new(),
            rx: VecDeque::new(),
            int_raw: 0,
            busy: false,
            expect_address: false,
            addressed: None,
            resp_rec: false,
            pending: None,
            bus: I2cSnapshot::default(),
            traffic: Vec::new(),
        }
    }
}

impl I2c {
    fn reg(&self, off: u32) -> u32 {
        self.regs[(off / 4) as usize]
    }

    /// What the circuit has wired to this controller's pads, for the
    /// coming run.
    pub fn set_bus(&mut self, bus: I2cSnapshot) {
        self.bus = bus;
    }

    /// What the controller put on the bus since the last call.
    pub fn take_traffic(&mut self) -> Vec<I2cEvent> {
        std::mem::take(&mut self.traffic)
    }

    /// After a reset: keep the circuit's snapshot and the traffic not yet
    /// collected from the controller that was reset, and end a transfer it
    /// left open, since the bus is let go.
    pub fn carry_over(&mut self, mut old: I2c) {
        old.stop();
        self.bus = old.bus;
        self.traffic = old.traffic;
    }

    /// Interrupt bits, the latched ones plus the FIFO watermark levels.
    fn raw(&self) -> u32 {
        let conf = self.reg(FIFO_CONF);
        let mut raw = self.int_raw;
        if self.rx.len() >= (conf & 0x1F) as usize {
            raw |= INT_RXFIFO_WM;
        }
        if self.tx.len() <= ((conf >> 5) & 0x1F) as usize {
            raw |= INT_TXFIFO_WM;
        }
        raw
    }

    pub fn irq(&self) -> bool {
        self.raw() & self.reg(INT_ENA) != 0
    }

    pub fn next_event(&self) -> u64 {
        self.pending.unwrap_or(u64::MAX)
    }

    /// Finish a command list whose time is up.
    pub fn update(&mut self, now: u64) {
        if let Some(at) = self.pending {
            if now >= at {
                self.pending = None;
                self.execute();
            }
        }
    }

    /// One SCL period in ticks.
    fn scl_ticks(&self) -> u64 {
        let clk = self.reg(CLK_CONF);
        let source_hz: u64 = if clk & (1 << 20) != 0 {
            17_500_000
        } else {
            40_000_000
        };
        let div = (clk & 0xFF) as u64 + 1;
        let high = self.reg(SCL_HIGH_PERIOD);
        let cycles = (self.reg(SCL_LOW_PERIOD) & 0x1FF) as u64
            + 1
            + (high & 0x1FF) as u64
            + ((high >> 9) & 0x7F) as u64;
        if cycles <= 1 {
            return DEFAULT_SCL_TICKS;
        }
        (cycles * div * TICKS_PER_SECOND).div_ceil(source_hz)
    }

    /// How long the command list takes on the wire.
    fn list_ticks(&self) -> u64 {
        let mut periods = 0u64;
        for i in 0..COMMANDS {
            let cmd = self.reg(COMD0 + 4 * i);
            match (cmd >> 11) & 7 {
                OP_RESTART => periods += 1,
                OP_WRITE | OP_READ => periods += 9 * (cmd & 0xFF) as u64,
                OP_STOP => {
                    periods += 1;
                    break;
                }
                _ => break,
            }
        }
        periods.max(1) * self.scl_ticks()
    }

    /// Run the command list from `COMD0`.
    fn execute(&mut self) {
        for i in 0..COMMANDS {
            let off = COMD0 + 4 * i;
            let cmd = self.reg(off);
            let op = (cmd >> 11) & 7;
            let count = cmd & 0xFF;
            match op {
                OP_RESTART => {
                    self.busy = true;
                    self.expect_address = true;
                }
                OP_WRITE => {
                    let ack_en = cmd & (1 << 8) != 0;
                    let ack_exp = cmd & (1 << 9) != 0;
                    for _ in 0..count {
                        let Some(byte) = self.tx.pop_front() else {
                            self.int_raw |= INT_MST_TXFIFO_UDF;
                            return;
                        };
                        let acked = self.write_byte(byte);
                        self.resp_rec = !acked;
                        self.int_raw |= INT_BYTE_TRANS_DONE;
                        if ack_en && self.resp_rec != ack_exp {
                            self.regs[(off / 4) as usize] |= CMD_DONE;
                            self.nack();
                            return;
                        }
                    }
                }
                OP_READ => {
                    let master_ack = cmd & (1 << 10) == 0;
                    for _ in 0..count {
                        let byte = match self.addressed {
                            Some((addr, true, true)) => self.bus.take_readable(addr),
                            _ => RELEASED,
                        };
                        if self.rx.len() < FIFO_LEN {
                            self.rx.push_back(byte);
                        } else {
                            self.int_raw |= INT_RXFIFO_OVF;
                        }
                        self.traffic.push(I2cEvent::Read {
                            byte,
                            ack: master_ack,
                        });
                        self.int_raw |= INT_BYTE_TRANS_DONE;
                    }
                }
                OP_STOP => {
                    self.regs[(off / 4) as usize] |= CMD_DONE;
                    self.stop();
                    self.int_raw |= INT_TRANS_COMPLETE;
                    return;
                }
                OP_END => {
                    self.regs[(off / 4) as usize] |= CMD_DONE;
                    self.int_raw |= INT_END_DETECT;
                    return;
                }
                _ => return,
            }
            self.regs[(off / 4) as usize] |= CMD_DONE;
        }
    }

    /// Clock out one byte; returns whether it was acknowledged.
    fn write_byte(&mut self, byte: u8) -> bool {
        if self.expect_address {
            self.expect_address = false;
            let addr = byte >> 1;
            let read = byte & 1 != 0;
            let ack = self.bus.responds(addr);
            self.addressed = Some((addr, read, ack));
            self.record(I2cEvent::Addressed { addr, read, ack });
            return ack;
        }
        match self.addressed {
            Some((_, false, true)) => {
                self.record(I2cEvent::Written(byte));
                true
            }
            _ => false,
        }
    }

    /// A NACK where an acknowledge was expected ends the transfer.
    fn nack(&mut self) {
        self.int_raw |= INT_NACK;
        self.stop();
    }

    /// Log what the controller did on the wire, and let the bus snapshot
    /// follow it so a register-file slave's pointer moves as it would.
    fn record(&mut self, ev: I2cEvent) {
        self.bus.note(&ev);
        self.traffic.push(ev);
    }

    fn stop(&mut self) {
        if self.busy {
            self.record(I2cEvent::Stopped);
        }
        self.busy = false;
        self.expect_address = false;
        self.addressed = None;
    }

    fn status(&self) -> u32 {
        let mut sr = 3 << 14; // STRETCH_CAUSE reads 3 when idle.
        sr |= self.resp_rec as u32;
        sr |= ((self.busy || self.pending.is_some()) as u32) << 4;
        sr |= (self.rx.len() as u32) << 8;
        sr |= (self.tx.len() as u32) << 18;
        sr
    }

    pub fn read(&mut self, off: u32) -> Option<u32> {
        if off % 4 != 0 || off >= RXFIFO_MEM + 4 * FIFO_LEN as u32 {
            return None;
        }
        Some(match off {
            SR => self.status(),
            FIFO_ST => (self.rx.len() as u32) << 5 | (self.tx.len() as u32) << 15,
            DATA => match self.rx.pop_front() {
                Some(b) => b as u32,
                None => {
                    self.int_raw |= INT_RXFIFO_UDF;
                    0
                }
            },
            INT_RAW => self.raw(),
            INT_CLR => 0,
            INT_STATUS => self.raw() & self.reg(INT_ENA),
            o if o >= RXFIFO_MEM => self
                .rx
                .get(((o - RXFIFO_MEM) / 4) as usize)
                .map_or(0, |&b| b as u32),
            o if o >= TXFIFO_MEM => self
                .tx
                .get(((o - TXFIFO_MEM) / 4) as usize)
                .map_or(0, |&b| b as u32),
            o if o <= DATE => self.reg(o),
            _ => 0,
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        if off % 4 != 0 || off >= RXFIFO_MEM + 4 * FIFO_LEN as u32 {
            return false;
        }
        match off {
            CTR => {
                self.regs[(CTR / 4) as usize] = v & !(TRANS_START | FSM_RST | CONF_UPGATE);
                if v & FSM_RST != 0 {
                    self.pending = None;
                    self.stop();
                }
                if v & TRANS_START != 0 && self.pending.is_none() {
                    for i in 0..COMMANDS {
                        self.regs[((COMD0 + 4 * i) / 4) as usize] &= !CMD_DONE;
                    }
                    self.int_raw |= INT_TRANS_START;
                    self.pending = Some(now + self.list_ticks());
                }
            }
            SR | FIFO_ST | INT_RAW | INT_STATUS | DATE => {}
            FIFO_CONF => {
                self.regs[(FIFO_CONF / 4) as usize] = v;
                if v & RX_FIFO_RST != 0 {
                    self.rx.clear();
                }
                if v & TX_FIFO_RST != 0 {
                    self.tx.clear();
                }
            }
            DATA => {
                if self.tx.len() < FIFO_LEN {
                    self.tx.push_back(v as u8);
                } else {
                    self.int_raw |= INT_TXFIFO_OVF;
                }
            }
            INT_CLR => self.int_raw &= !v,
            // The bus-clear pulses are over as soon as they are asked for.
            SCL_SP_CONF => self.regs[(SCL_SP_CONF / 4) as usize] = v & !1,
            o if o >= TXFIFO_MEM => {}
            o => self.regs[(o / 4) as usize] = v,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn cmd(op: u32, bytes: u32, flags: u32) -> u32 {
        op << 11 | flags | bytes
    }
    const ACK_EN: u32 = 1 << 8;
    const NACK_VAL: u32 = 1 << 10;

    /// 100 kHz from the 40 MHz crystal, as `i2c_ll_master_cal_bus_clk`
    /// works it out: divider 1, half cycle 200.
    fn at_100khz(i2c: &mut I2c) {
        i2c.write(CLK_CONF, 1 << 21, 0);
        i2c.write(SCL_LOW_PERIOD, 199, 0);
        i2c.write(SCL_HIGH_PERIOD, (200 / 2 - 2) << 9 | (200 - 98), 0);
    }

    fn start(i2c: &mut I2c, cmds: &[u32], now: u64) {
        for (i, c) in cmds.iter().enumerate() {
            i2c.write(COMD0 + 4 * i as u32, *c, now);
        }
        i2c.write(CTR, 0x10 | TRANS_START, now);
    }

    #[test]
    fn a_write_to_a_present_device_completes_after_its_bits() {
        let mut i2c = I2c::default();
        at_100khz(&mut i2c);
        let mut snap = I2cSnapshot::default();
        snap.add(0x27, []);
        i2c.set_bus(snap);
        for b in [0x27 << 1, 0x08] {
            i2c.write(DATA, b, 0);
        }
        start(
            &mut i2c,
            &[
                cmd(OP_RESTART, 0, 0),
                cmd(OP_WRITE, 2, ACK_EN),
                cmd(OP_STOP, 0, 0),
            ],
            1000,
        );
        // 400 cycles of 4 ticks each is 1600 ticks a period; 20 periods.
        assert_eq!(i2c.next_event(), 1000 + 20 * 1600);
        assert_ne!(i2c.read(SR).unwrap() & 1 << 4, 0, "busy meanwhile");
        i2c.update(1000 + 20 * 1600 - 1);
        assert_eq!(i2c.raw() & INT_TRANS_COMPLETE, 0);
        i2c.update(1000 + 20 * 1600);
        assert_ne!(i2c.raw() & INT_TRANS_COMPLETE, 0);
        assert_eq!(i2c.raw() & INT_NACK, 0);
        assert_ne!(i2c.read(COMD0 + 8).unwrap() & CMD_DONE, 0);
        assert_eq!(
            i2c.take_traffic(),
            vec![
                I2cEvent::Addressed {
                    addr: 0x27,
                    read: false,
                    ack: true
                },
                I2cEvent::Written(0x08),
                I2cEvent::Stopped,
            ]
        );
        assert_eq!(i2c.read(SR).unwrap() & 1 << 4, 0, "idle again");
    }

    #[test]
    fn an_absent_address_is_not_acknowledged() {
        let mut i2c = I2c::default();
        i2c.write(DATA, 0x3C << 1, 0);
        i2c.write(INT_ENA, INT_NACK, 0);
        start(
            &mut i2c,
            &[
                cmd(OP_RESTART, 0, 0),
                cmd(OP_WRITE, 1, ACK_EN),
                cmd(OP_STOP, 0, 0),
            ],
            0,
        );
        i2c.update(u64::MAX - 1);
        assert!(i2c.irq());
        assert_eq!(i2c.read(SR).unwrap() & 1, 1, "RESP_REC: NACK");
        assert_eq!(
            i2c.read(COMD0 + 8).unwrap() & CMD_DONE,
            0,
            "the stop never ran"
        );
        assert_eq!(
            i2c.take_traffic(),
            vec![
                I2cEvent::Addressed {
                    addr: 0x3C,
                    read: false,
                    ack: false
                },
                I2cEvent::Stopped
            ]
        );
    }

    #[test]
    fn a_read_fills_the_rx_fifo_from_the_device() {
        let mut i2c = I2c::default();
        let mut snap = I2cSnapshot::default();
        snap.add(0x20, [0xA5, 0x5A]);
        i2c.set_bus(snap);
        i2c.write(DATA, 0x20 << 1 | 1, 0);
        start(
            &mut i2c,
            &[
                cmd(OP_RESTART, 0, 0),
                cmd(OP_WRITE, 1, ACK_EN),
                cmd(OP_READ, 2, 0),
                cmd(OP_READ, 1, NACK_VAL),
                cmd(OP_END, 0, 0),
            ],
            0,
        );
        i2c.update(u64::MAX - 1);
        assert_ne!(i2c.raw() & INT_END_DETECT, 0);
        assert_eq!(i2c.read(SR).unwrap() >> 8 & 0x3F, 3);
        let bytes: Vec<u32> = (0..3).map(|_| i2c.read(DATA).unwrap()).collect();
        assert_eq!(bytes, vec![0xA5, 0x5A, 0xFF], "then the released bus");
        assert_eq!(
            i2c.take_traffic()[3],
            I2cEvent::Read {
                byte: 0xFF,
                ack: false
            }
        );
        assert_ne!(i2c.read(SR).unwrap() & 1 << 4, 0, "END keeps the bus");
        // The next list carries on with a stop.
        start(&mut i2c, &[cmd(OP_STOP, 0, 0)], 10);
        i2c.update(u64::MAX - 1);
        assert_eq!(i2c.take_traffic(), vec![I2cEvent::Stopped]);
    }

    #[test]
    fn fifo_resets_and_the_bus_clear_request_finish_at_once() {
        let mut i2c = I2c::default();
        i2c.write(DATA, 1, 0);
        i2c.write(DATA, 2, 0);
        assert_eq!(i2c.read(SR).unwrap() >> 18 & 0x3F, 2);
        i2c.write(FIFO_CONF, 0x408B | TX_FIFO_RST, 0);
        i2c.write(FIFO_CONF, 0x408B, 0);
        assert_eq!(i2c.read(SR).unwrap() >> 18 & 0x3F, 0);
        i2c.write(SCL_SP_CONF, 9 << 1 | 1, 0);
        assert_eq!(i2c.read(SCL_SP_CONF), Some(9 << 1));
        assert_eq!(i2c.read(INT_RAW).unwrap() & INT_TXFIFO_WM, INT_TXFIFO_WM);
    }
}
