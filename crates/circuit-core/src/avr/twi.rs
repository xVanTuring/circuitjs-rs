// SPDX-License-Identifier: GPL-2.0-or-later
//! TWI (I2C), master only.
//!
//! A master-only two-wire interface, modelled the way the datasheet presents
//! it to firmware: the sketch loads `TWDR` with an address byte or data and
//! writes `TWINT` to run the command it wants in `TWCR`, and the hardware
//! answers with a status code in `TWSR` and `TWINT` set when it is done.
//! Neither arbitration nor `TWWC` is modelled — this is the only master, and
//! a `TWDR` write here always lands — and `TWAR`/`TWAMR` are stored but never
//! consulted, since there is no slave role for them to configure.
//!
//! **The model does not invent a slave, and it does not drive SDA or SCL
//! either.** Who is on the bus comes from outside as an [`I2cSnapshot`] the
//! element refreshes once per timestep, and what the master did goes back out
//! as a list of [`I2cEvent`]s for the element to route; [`crate::i2c`] is
//! where that bargain and its costs are written down. The core itself never
//! learns that nodes or elements exist.
//!
//! With nothing wired to the two pins the snapshot is empty and every address
//! byte is answered with a NACK, which the chip reports as `TW_MT_SLA_NACK`
//! (0x20) for a write and `TW_MR_SLA_NACK` (0x48) for a read; a data byte
//! sent after that is NACKed as well (0x30), and a byte clocked in off a bus
//! nobody drives reads as all ones (0xFF) with a NACK returned (0x58). That
//! is exactly what firmware sees when the chip it wants is missing — the
//! Arduino core's `Wire.endTransmission()` returns 2, "address send, NACK
//! received".
//!
//! With a slave answering, the acknowledged statuses come into reach:
//! `TW_MT_SLA_ACK` (0x18), `TW_MT_DATA_ACK` (0x28), `TW_MR_SLA_ACK` (0x40)
//! and `TW_MR_DATA_ACK` (0x50). A slave that has acknowledged its address
//! acknowledges the data bytes that follow, which is what every device this
//! simulator models does — none of them can refuse a byte mid-transfer.
//! Lost arbitration stays unreachable: this is the only master.

use super::*;
use crate::i2c::{I2cEvent, I2cSnapshot};

/// TWI registers, data addresses (ATmega328P).
pub const TWBR: usize = 0xB8;
pub const TWSR: usize = 0xB9;
pub const TWAR: usize = 0xBA;
pub const TWDR: usize = 0xBB;
pub const TWCR: usize = 0xBC;
pub const TWAMR: usize = 0xBD;

/// `TWCR` bits. `TWWC` (bit 3) is not among them: the datasheet's write
/// collision flag reports a `TWDR` write that arrived while the interface was
/// busy, and here such a write always lands, so a sketch's
/// `do { TWDR = ... } while (TWCR & TWWC)` — the retry the Arduino core wraps
/// a repeated start in — takes one pass and the flag stays clear.
const TWIE: u8 = 1 << 0;
const TWEN: u8 = 1 << 2;
const TWSTO: u8 = 1 << 4;
const TWSTA: u8 = 1 << 5;
const TWEA: u8 = 1 << 6;
pub(super) const TWINT: u8 = 1 << 7;

/// `TWSR`: `TWPS1`/`TWPS0` are the sketch's prescaler; the five bits above
/// them are the status the hardware reports.
pub(super) const TWPS_MASK: u8 = 0b11;
pub(super) const TW_STATUS_MASK: u8 = 0b11111 << 3;

/// TWI status codes, named as the datasheet's tables and `util/twi.h` name
/// them (the Arduino library switches on exactly these).
const TW_START: u8 = 0x08; // START has been transmitted
const TW_REP_START: u8 = 0x10; // repeated START has been transmitted
const TW_MT_SLA_ACK: u8 = 0x18; // SLA+W transmitted, ACK received
const TW_MT_SLA_NACK: u8 = 0x20; // SLA+W transmitted, NACK received
const TW_MT_DATA_ACK: u8 = 0x28; // data byte transmitted, ACK received
const TW_MT_DATA_NACK: u8 = 0x30; // data byte transmitted, NACK received
const TW_MR_SLA_ACK: u8 = 0x40; // SLA+R transmitted, ACK received
const TW_MR_SLA_NACK: u8 = 0x48; // SLA+R transmitted, NACK received
const TW_MR_DATA_ACK: u8 = 0x50; // byte received, ACK returned
const TW_MR_DATA_NACK: u8 = 0x58; // byte received, NACK returned
pub(super) const TW_NO_INFO: u8 = 0xF8; // no operation to report: TWINT is clear (TWSR's reset value)

/// A byte clocked in off a bus nobody drives: released SDA is pulled high.
const TWDR_RELEASED: u8 = 0xFF;

/// CPU cycles per SCL period: the datasheet's bit-rate formula
/// (`F_CPU / (16 + 2 * TWBR * 4^TWPS)`, §22.5.2) read as a period instead of
/// a frequency, so the model needs no `F_CPU`. The Arduino core's
/// `Wire.begin()` leaves `TWBR = 72` with `TWPS = 00`, which at 16 MHz is
/// 160 cycles — the 100 kHz the library asks for.
fn scl_period(twbr: u8, twsr: u8) -> u64 {
    let prescale = 1u64 << (2 * (twsr & TWPS_MASK)); // 4^TWPS, as a shift
    16 + 2 * u64::from(twbr) * prescale
}

/// The four things the interface can be doing. A START and a STOP are one
/// SCL period each; a byte is nine, eight bits and the acknowledge bit.
#[derive(Clone, Copy, Default)]
enum TwiOp {
    #[default]
    Idle,
    Start,
    Stop,
    /// Shifting `TWDR` out, as an address byte or as data.
    Send {
        address: bool,
        read: bool,
    },
    /// Clocking a byte in.
    Recv,
}

impl TwiOp {
    fn periods(self) -> u64 {
        match self {
            TwiOp::Idle => 0,
            TwiOp::Start | TwiOp::Stop => 1,
            TwiOp::Send { .. } | TwiOp::Recv => 9,
        }
    }
}

/// The operation in flight and where the bus stands around it.
#[derive(Clone, Copy, Default)]
pub(super) struct TwiState {
    /// Cycle the operation finishes at; `None` means the interface is idle and
    /// ready for the next command.
    done: Option<u64>,
    /// What finishes there.
    op: TwiOp,
    /// A START has gone out and no STOP has followed: the bus is the master's,
    /// so its next START is a repeated one.
    started: bool,
    /// The next byte transmitted is an address byte rather than data.
    address_next: bool,
    /// The last address byte sent was a read, so the next command with
    /// neither START nor STOP clocks a byte in.
    read_next: bool,
    /// The slave this transaction addressed, and whether it answered. Data
    /// bytes are acknowledged by whoever acknowledged the address, and a read
    /// takes its bytes from that same slave's queue.
    addr: u8,
    addressed: bool,
}

impl Avr {
    /// `TWCR` is the whole interface in one register, so this is where the
    /// datasheet's command sequence lives. Writing a one to `TWINT` clears it,
    /// and that same write is the command: `TWSTA` puts a START on the bus,
    /// `TWSTO` a STOP, and with neither the interface shifts `TWDR` out — or
    /// shifts a byte in if the address just sent was an address to read from.
    /// The interface is idle when `twi.done` is `None`, which is the same
    /// thing as `TWINT` being set apart from inside an ISR (this core clears
    /// the flag on the way into the vector, as it does for every peripheral's
    /// flag, so the flag alone cannot say whether a command would land).
    pub(super) fn write_twcr(&mut self, value: u8) {
        // TWIE/TWEN/TWEA are the sketch's to set and clear. TWINT and TWWC are
        // the hardware's, and TWSTA/TWSTO are requests the write that starts
        // an operation makes and the hardware clears once it has run.
        let app_bits = TWIE | TWEN | TWEA;
        let mut cur = (self.data[TWCR] & !(app_bits | TWSTA | TWSTO)) | (value & app_bits);

        if self.data[TWCR] & TWEN != 0 && cur & TWEN == 0 {
            // "If this bit is written to zero, the TWI is switched off and all
            // TWI transmissions are terminated, regardless of any ongoing
            // operation" (datasheet §22.9.6, TWEN). Nothing is reported: there
            // is no completed operation to raise TWINT for.
            self.twi = TwiState::default();
        }

        if value & TWINT != 0 {
            // Writing a one to the flag clears it — and that same clearing,
            // with the interface enabled and idle, is what starts the
            // operation ("Immediately after the application has cleared
            // TWINT, the TWI will initiate...", datasheet §22.9.6).
            cur &= !TWINT;
            if cur & TWEN != 0 && self.twi.done.is_none() {
                if value & TWSTA != 0 {
                    cur |= TWSTA;
                    self.start_twi_op(TwiOp::Start);
                } else if value & TWSTO != 0 {
                    cur |= TWSTO;
                    self.start_twi_op(TwiOp::Stop);
                } else if self.twi.read_next {
                    self.start_twi_op(TwiOp::Recv);
                } else {
                    let address = self.twi.address_next;
                    // The address byte's lowest bit asks for a read, which is
                    // the whole difference between the two slave-status codes.
                    let read = address && self.data[TWDR] & 1 != 0;
                    self.start_twi_op(TwiOp::Send { address, read });
                }
            }
        }
        self.data[TWCR] = cur;
    }

    /// Put an operation on the bus. Its SCL periods are counted from the
    /// divider the sketch has selected at this moment, the way the SPI latches
    /// its divider when a transfer starts; `tick_twi` finishes it.
    fn start_twi_op(&mut self, op: TwiOp) {
        let period = scl_period(self.read_data(TWBR), self.read_data(TWSR));
        self.twi.op = op;
        self.twi.done = Some(self.cycles + period * op.periods());
    }

    /// Report what the bus just did; the prescaler bits are the sketch's and
    /// stay put.
    fn set_tw_status(&mut self, status: u8) {
        self.data[TWSR] = (self.data[TWSR] & TWPS_MASK) | (status & TW_STATUS_MASK);
    }

    /// The TWI's completion line: `TWINT` tells the sketch the bus is ready
    /// for its next command, and `TWIE` decides whether that is an interrupt.
    pub(super) fn twi_irq(&self, v: u32) -> bool {
        let c = self.read_data(TWCR);
        v == VEC_TWI && c & TWINT != 0 && c & TWIE != 0
    }

    /// A reset drops an operation in flight, which leaves the bus mid-byte;
    /// the status field goes back to its 0xF8 reset value. Traffic already on
    /// the wire is not recalled — the slaves saw it.
    pub(super) fn reset_twi(&mut self) {
        self.twi = TwiState::default();
        self.data[TWSR] = TW_NO_INFO;
    }

    /// Tell the core who is out on the two-wire bus for the coming timestep.
    ///
    /// The host builds this from the circuit — which slaves are wired to the
    /// same two nodes as SDA and SCL — and it is the only thing the
    /// acknowledge depends on. Called once per timestep, before [`Avr::run`].
    pub fn set_twi_bus(&mut self, bus: I2cSnapshot) {
        self.twi_bus = bus;
    }

    /// Collect what the TWI put on the bus, for the host to route to the
    /// slaves each transaction addressed.
    pub fn take_twi_traffic(&mut self) -> Vec<I2cEvent> {
        std::mem::take(&mut self.twi_traffic)
    }

    /// Log what the TWI did on the wire, and let the bus snapshot follow it
    /// so a register-file slave's pointer moves as it would on the wire.
    fn twi_record(&mut self, ev: I2cEvent) {
        self.twi_bus.note(&ev);
        self.twi_traffic.push(ev);
    }

    /// Finish a TWI operation whose SCL periods have elapsed: report the
    /// status code the operation ended with, and raise `TWINT` to say the bus
    /// is ready for the next command.
    pub(super) fn tick_twi(&mut self) {
        let Some(done) = self.twi.done else {
            return;
        };
        if self.cycles < done {
            return;
        }
        self.twi.done = None;
        match std::mem::replace(&mut self.twi.op, TwiOp::Idle) {
            TwiOp::Idle => {}
            TwiOp::Start => {
                // The first START on a bus nobody else has claimed is the
                // plain one; one that follows without a STOP in between is a
                // repeated START, which is how the Arduino core asks for a
                // second address in the middle of a transaction.
                let status = if self.twi.started {
                    TW_REP_START
                } else {
                    TW_START
                };
                self.twi.started = true;
                self.twi.address_next = true;
                self.twi.read_next = false;
                self.twi.addressed = false;
                self.set_tw_status(status);
                self.data[TWCR] = (self.data[TWCR] & !TWSTA) | TWINT;
            }
            TwiOp::Stop => {
                self.twi.started = false;
                self.twi.address_next = false;
                self.twi.read_next = false;
                if self.twi.addressed {
                    self.twi_record(I2cEvent::Stopped);
                }
                self.twi.addressed = false;
                self.data[TWCR] &= !TWSTO;
                // "Note that TWINT is not set after a STOP condition has been
                // sent" (datasheet §22.9.6, TWSTO). The sketch waits for
                // TWSTO to clear instead — which is what the Arduino core's
                // `twi_stop` does — and raising TWINT here would make its
                // `TWIE`-armed interrupt re-enter on a status that is still
                // the one that asked for the STOP.
            }
            TwiOp::Send { address, read } => {
                let status = if address {
                    // The address byte decides the whole transaction: the
                    // snapshot says whether anything out there answers to it,
                    // and that answer is this transfer's acknowledge and the
                    // one every data byte after it inherits.
                    let addr = self.data[TWDR] >> 1;
                    let ack = self.twi_bus.responds(addr);
                    self.twi.address_next = false;
                    self.twi.read_next = read;
                    self.twi.addr = addr;
                    self.twi.addressed = ack;
                    self.twi_record(I2cEvent::Addressed { addr, read, ack });
                    match (read, ack) {
                        (false, true) => TW_MT_SLA_ACK,
                        (false, false) => TW_MT_SLA_NACK,
                        (true, true) => TW_MR_SLA_ACK,
                        (true, false) => TW_MR_SLA_NACK,
                    }
                } else if self.twi.addressed {
                    // A slave that answered its address takes the bytes that
                    // follow; none of the devices modelled here can refuse
                    // one mid-transfer.
                    self.twi_record(I2cEvent::Written(self.data[TWDR]));
                    TW_MT_DATA_ACK
                } else {
                    TW_MT_DATA_NACK
                };
                self.set_tw_status(status);
                self.data[TWCR] |= TWINT;
            }
            TwiOp::Recv => {
                // With nobody addressed, nothing drives SDA: the byte clocked
                // in is all ones and the master's acknowledge has no slave to
                // answer it, which is the datasheet's point that the
                // master-receiver table only reaches the ACK code after a
                // slave acknowledged its address.
                let (byte, status) = if self.twi.addressed {
                    let byte = self.twi_bus.take_readable(self.twi.addr);
                    // TWEA is the master's own acknowledge: it leaves the bit
                    // clear on the last byte it wants, which is how the
                    // Arduino core ends a `Wire.requestFrom`.
                    let ack = self.read_data(TWCR) & TWEA != 0;
                    self.twi_traffic.push(I2cEvent::Read { byte, ack });
                    (byte, if ack { TW_MR_DATA_ACK } else { TW_MR_DATA_NACK })
                } else {
                    (TWDR_RELEASED, TW_MR_DATA_NACK)
                };
                self.data[TWDR] = byte;
                self.set_tw_status(status);
                self.data[TWCR] |= TWINT;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avr::testutil::*;

    /// The Arduino core's `Wire.begin()`: 100 kHz at 16 MHz, no prescaler,
    /// enabled with acknowledgements on. (`TWIE` is left off so the tests can
    /// read the flags without the vector taking them; the interrupt test
    /// turns it on itself.)
    fn begin_wire(avr: &mut Avr) {
        avr.write_data(TWSR, 0);
        avr.write_data(TWBR, 72);
        avr.write_data(TWCR, TWEN | TWEA);
    }

    /// One SCL period at `Wire.begin()`'s 100 kHz: 16 + 2 * 72 * 4^0 = 160
    /// cycles.
    const WIRE_PERIOD: u64 = 160;

    #[test]
    fn the_scl_period_follows_the_bit_rate_formula() {
        // "SCL frequency = F_CPU / (16 + 2*TWBR*4^TWPS)" (datasheet §22.5.2),
        // so one SCL period is that denominator in CPU cycles — which is how
        // the model keeps the divider without knowing F_CPU. The Arduino
        // core's TWBR = 72 with no prescaler is 16 + 144 = 160 cycles: the
        // 100 kHz the library asks for at 16 MHz.
        assert_eq!(scl_period(72, 0), WIRE_PERIOD);
        // A zero bit rate is still 16 cycles, and each prescaler step
        // multiplies the TWBR term by four.
        assert_eq!(scl_period(0, 0), 16);
        assert_eq!(scl_period(10, 0), 16 + 2 * 10);
        assert_eq!(scl_period(10, 1), 16 + 2 * 10 * 4);
        assert_eq!(scl_period(10, 2), 16 + 2 * 10 * 16);
        assert_eq!(scl_period(10, 3), 16 + 2 * 10 * 64);
        // Only TWPS1:TWPS0 are the prescaler; the status field above them is
        // not.
        assert_eq!(scl_period(10, 0b1111_1001), 16 + 2 * 10 * 4);
    }

    #[test]
    fn a_start_is_one_scl_period_and_a_byte_is_nine() {
        // A START and a STOP are each one SCL period on the bus; a byte is
        // nine, eight data bits plus the acknowledge bit.
        assert_eq!(TwiOp::Start.periods(), 1);
        assert_eq!(TwiOp::Stop.periods(), 1);
        assert_eq!(
            TwiOp::Send {
                address: true,
                read: false
            }
            .periods(),
            9
        );
        assert_eq!(TwiOp::Recv.periods(), 9);

        // And the same numbers through the interface, which is what a sketch
        // times: the START that opens a transaction, then an address byte.
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD - 1);
        assert_eq!(
            avr.read_data(TWCR) & TWINT,
            0,
            "the START is still going out"
        );
        avr.run(1);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_START);
        assert_eq!(
            avr.read_data(TWCR) & TWINT,
            TWINT,
            "TWINT reports it landed"
        );
        assert_eq!(
            avr.read_data(TWCR) & TWSTA,
            0,
            "the hardware consumed TWSTA"
        );

        avr.write_data(TWDR, 0xA0); // SLA+W
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD - 1);
        assert_eq!(avr.read_data(TWCR) & TWINT, 0, "the byte is still shifting");
        avr.run(1);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_MT_SLA_NACK);
    }

    #[test]
    fn a_wire_end_transmission_sequence_reports_the_nack() {
        // `Wire.endTransmission()` writes this register dance and waits for
        // the interrupt in between; here it is command by command.
        let mut avr = nops();
        begin_wire(&mut avr);

        // START: TWCR = _BV(TWINT) | _BV(TWSTA) | _BV(TWEN).
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_START);

        // The address byte: TWDR = 0x50 << 1 | TW_WRITE, then TWCR =
        // _BV(TWINT) | _BV(TWEN). Nothing answers it, so the byte comes back
        // NACKed — the datasheet's "SLA+W has been transmitted; NACK has been
        // received" (status 0x20), which is what `twi_writeTo` maps to 2.
        avr.write_data(TWDR, 0xA0);
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_MT_SLA_NACK);
        assert_eq!(avr.read_data(TWCR) & TWINT, TWINT);

        // STOP: TWCR = _BV(TWINT) | _BV(TWEN) | _BV(TWSTO).
        avr.write_data(TWCR, TWINT | TWEN | TWEA | TWSTO);
        assert_eq!(avr.read_data(TWCR) & TWSTO, TWSTO, "the STOP is on its way");
        avr.run(WIRE_PERIOD);
        assert_eq!(avr.read_data(TWCR) & TWSTO, 0, "and the bus is released");
        // "Note that TWINT is not set after a STOP condition has been sent"
        // (datasheet §22.9.6, TWSTO). The sketch watches TWSTO instead — the
        // Arduino core's `twi_stop` spins on it — and raising TWINT here would
        // re-enter the sketch's `TWIE`-armed ISR on the status that asked for
        // the STOP, over and over.
        assert_eq!(avr.read_data(TWCR) & TWINT, 0);
        assert_eq!(
            avr.read_data(TWSR) & TW_STATUS_MASK,
            TW_MT_SLA_NACK,
            "TWSR still reports the last operation that finished"
        );
    }

    #[test]
    fn a_read_attempt_is_nacked_by_the_same_missing_device() {
        // SLA+R instead of SLA+W: the R/W bit is the address byte's bit 0, and
        // its NACK is status 0x48 ("SLA+R has been transmitted; NACK has been
        // received"), which `twi_readFrom` reports as zero bytes read.
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        avr.write_data(TWDR, 0xA1); // 0x50 << 1 | TW_READ
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_MR_SLA_NACK);
        assert_eq!(avr.read_data(TWCR) & TWINT, TWINT);
    }

    /// A bus with one device on it, the way an element hands it over.
    fn bus_with(addr: u8, readable: impl IntoIterator<Item = u8>) -> I2cSnapshot {
        let mut snap = I2cSnapshot::default();
        snap.add(addr, readable);
        snap
    }

    /// The START/SLA+W/data/STOP the Arduino core's `twi_writeTo` puts out,
    /// run command by command; returns the status of each transfer that
    /// reported one.
    fn write_transaction(avr: &mut Avr, address_byte: u8, data: &[u8]) -> Vec<u8> {
        let mut seen = Vec::new();
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        seen.push(avr.read_data(TWSR) & TW_STATUS_MASK);

        avr.write_data(TWDR, address_byte);
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);
        seen.push(avr.read_data(TWSR) & TW_STATUS_MASK);

        for &b in data {
            avr.write_data(TWDR, b);
            avr.write_data(TWCR, TWINT | TWEN | TWEA);
            avr.run(9 * WIRE_PERIOD);
            seen.push(avr.read_data(TWSR) & TW_STATUS_MASK);
        }

        avr.write_data(TWCR, TWINT | TWEN | TWEA | TWSTO);
        avr.run(WIRE_PERIOD);
        seen
    }

    #[test]
    fn a_device_that_answers_its_address_acknowledges_the_bytes_that_follow() {
        // The same `Wire.endTransmission()` dance as the NACK test above, but
        // with something wired to the two pins. Every status moves to its
        // acknowledged twin, which is what makes the library return 0
        // ("success") instead of 2.
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.set_twi_bus(bus_with(0x27, []));

        let seen = write_transaction(&mut avr, 0x27 << 1, &[0x41, 0x42]);
        assert_eq!(
            seen,
            vec![TW_START, TW_MT_SLA_ACK, TW_MT_DATA_ACK, TW_MT_DATA_ACK]
        );

        // And the host gets the transaction back, in order, to hand to the
        // slave that was addressed.
        assert_eq!(
            avr.take_twi_traffic(),
            vec![
                I2cEvent::Addressed {
                    addr: 0x27,
                    read: false,
                    ack: true
                },
                I2cEvent::Written(0x41),
                I2cEvent::Written(0x42),
                I2cEvent::Stopped,
            ]
        );
        // Collecting it empties it: the next timestep starts a fresh list.
        assert!(avr.take_twi_traffic().is_empty());
    }

    #[test]
    fn only_the_address_the_device_answers_to_is_acknowledged() {
        // One device at 0x27 does not make the bus answer for 0x3F — the
        // wrong address in a sketch has to stay diagnosable.
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.set_twi_bus(bus_with(0x27, []));

        let seen = write_transaction(&mut avr, 0x3F << 1, &[0x41]);
        assert_eq!(
            seen,
            vec![TW_START, TW_MT_SLA_NACK, TW_MT_DATA_NACK],
            "an unanswered address NACKs its data too"
        );
        // The traffic still records the attempt, with the NACK on it; the bus
        // drops it because nothing was listening.
        assert_eq!(
            avr.take_twi_traffic(),
            vec![I2cEvent::Addressed {
                addr: 0x3F,
                read: false,
                ack: false
            }],
            "a byte nobody acknowledged never went anywhere"
        );
    }

    #[test]
    fn a_master_reads_the_bytes_the_device_queued() {
        // `Wire.requestFrom(0x27, 2)`: SLA+R, then one transfer per byte with
        // TWEA set for every byte but the last.
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.set_twi_bus(bus_with(0x27, [0x12, 0x34]));

        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        avr.write_data(TWDR, (0x27 << 1) | 1);
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_MR_SLA_ACK);

        // First byte, acknowledged: the master wants another.
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);
        assert_eq!(avr.read_data(TWDR), 0x12);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_MR_DATA_ACK);

        // Last byte: TWEA clear, so the master NACKs it and stops.
        avr.write_data(TWCR, TWINT | TWEN);
        avr.run(9 * WIRE_PERIOD);
        assert_eq!(avr.read_data(TWDR), 0x34);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_MR_DATA_NACK);

        assert_eq!(
            avr.take_twi_traffic(),
            vec![
                I2cEvent::Addressed {
                    addr: 0x27,
                    read: true,
                    ack: true
                },
                I2cEvent::Read {
                    byte: 0x12,
                    ack: true
                },
                I2cEvent::Read {
                    byte: 0x34,
                    ack: false
                },
            ]
        );
    }

    #[test]
    fn a_device_that_runs_out_of_bytes_reads_as_all_ones() {
        // Released SDA is pulled high, so a master that asks for more than
        // the slave queued clocks in 0xFF — the same thing an empty bus gives
        // it. The status stays the acknowledged one: the slave is still there.
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.set_twi_bus(bus_with(0x27, [0x12]));

        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        avr.write_data(TWDR, (0x27 << 1) | 1);
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);

        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);
        assert_eq!(avr.read_data(TWDR), 0x12);

        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);
        assert_eq!(avr.read_data(TWDR), TWDR_RELEASED);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_MR_DATA_ACK);
    }

    #[test]
    fn a_repeated_start_names_the_next_device_in_the_stream() {
        // A repeated START hands the bus to whatever the next address byte
        // names. The addressings are what separate the two slaves' streams —
        // `I2cBus::deliver` ends the first one there, so it cannot read the
        // second transaction's bytes as its own.
        let mut avr = nops();
        begin_wire(&mut avr);
        let mut snap = I2cSnapshot::default();
        snap.add(0x27, []);
        snap.add(0x3F, []);
        avr.set_twi_bus(snap);

        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        avr.write_data(TWDR, 0x27 << 1);
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);
        avr.write_data(TWDR, 0x41);
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);

        // Repeated START, then the other address.
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_REP_START);
        avr.write_data(TWDR, 0x3F << 1);
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);
        avr.write_data(TWDR, 0x42);
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        avr.run(9 * WIRE_PERIOD);

        // The two addressings are what separate the streams; `I2cBus::deliver`
        // routes each byte to the slave named just before it.
        assert_eq!(
            avr.take_twi_traffic(),
            vec![
                I2cEvent::Addressed {
                    addr: 0x27,
                    read: false,
                    ack: true
                },
                I2cEvent::Written(0x41),
                I2cEvent::Addressed {
                    addr: 0x3F,
                    read: false,
                    ack: true
                },
                I2cEvent::Written(0x42),
            ]
        );
    }

    #[test]
    fn a_second_start_without_a_stop_is_a_repeated_one() {
        // The two statuses exist to tell a fresh START from a repeated one:
        // without a STOP in between, the master still owns the bus.
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.write_data(TWDR, 0xA0);
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_START);

        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_REP_START);

        // After a STOP the next START is a plain one again.
        avr.write_data(TWCR, TWINT | TWEN | TWEA | TWSTO);
        avr.run(WIRE_PERIOD);
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_START);
    }

    #[test]
    fn twint_is_write_one_to_clear_and_starts_the_next_operation() {
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        assert_eq!(avr.read_data(TWCR) & TWINT, TWINT);
        // A write that leaves the bit clear is not a command and does not
        // touch the flag.
        avr.write_data(TWCR, TWEN | TWEA);
        assert_eq!(avr.read_data(TWCR) & TWINT, TWINT);
        // Writing a one clears it, and the same write is the next command.
        avr.write_data(TWDR, 0xA0);
        avr.write_data(TWCR, TWINT | TWEN | TWEA);
        assert_eq!(avr.read_data(TWCR) & TWINT, 0, "the command is under way");
        avr.run(9 * WIRE_PERIOD);
        assert_eq!(avr.read_data(TWCR) & TWINT, TWINT, "and it reported back");
    }

    #[test]
    fn writes_to_twsr_keep_the_status_field() {
        // The prescaler is the sketch's, the five bits above it are the
        // hardware's report: the Arduino core's `cbi(TWSR, TWPS0)` must not
        // erase the status a sketch is about to switch on.
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR), TW_START);
        avr.write_data(TWSR, 0b11);
        assert_eq!(avr.read_data(TWSR), TW_START | 0b11);
        avr.write_data(TWSR, 0);
        assert_eq!(
            avr.read_data(TWSR),
            TW_START,
            "the prescaler clears, the status stays"
        );
    }

    #[test]
    fn a_disabled_twi_starts_nothing() {
        // TWEN clear means the interface is off: a write of TWINT puts
        // nothing on the bus, and leaves no request latched behind it.
        let mut avr = nops();
        avr.write_data(TWBR, 72);
        avr.write_data(TWCR, TWINT | TWSTA); // no TWEN
        assert_eq!(avr.read_data(TWCR) & TWSTA, 0, "nothing was latched");
        avr.run(64 * WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_NO_INFO);
        assert_eq!(avr.read_data(TWCR) & TWINT, 0, "no operation ever finished");

        // Switching it on finds it idle, and the same command then works.
        avr.write_data(TWCR, TWINT | TWSTA | TWEN);
        avr.run(WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_START);
    }

    #[test]
    fn clearing_twen_aborts_the_operation_in_flight() {
        // "If this bit is written to zero, the TWI is switched off and all TWI
        // transmissions are terminated, regardless of any ongoing operation"
        // (datasheet §22.9.6, TWEN). Nothing is reported: there is no
        // finished operation for TWINT to announce.
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD / 2);
        avr.write_data(TWCR, TWIE | TWEA); // TWEN off
        avr.run(64 * WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_NO_INFO);
        assert_eq!(avr.read_data(TWCR) & TWINT, 0);
    }

    #[test]
    fn a_reset_drops_a_twi_operation_in_flight() {
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD / 2);
        avr.reset_cpu();
        avr.run(64 * WIRE_PERIOD);
        assert_eq!(avr.read_data(TWCR), 0, "the enable and both flags are gone");
        assert_eq!(
            avr.read_data(TWSR),
            TW_NO_INFO,
            "and the status is back to its reset value"
        );
        // A fresh transaction still works, so nothing was left armed.
        begin_wire(&mut avr);
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_START);
    }

    #[test]
    fn twi_completion_raises_its_interrupt() {
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.write_data(TWCR, TWEN | TWIE | TWEA);
        assert!(!avr.peripheral_irq(VEC_TWI), "nothing to report yet");
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWIE | TWEA);
        avr.run(WIRE_PERIOD);
        assert!(avr.peripheral_irq(VEC_TWI), "the START landed");
        avr.write_data(SREG, F_I);
        avr.run(4);
        // _VECTOR(24) is TWI: word 2 * 24 = 48.
        assert_eq!(avr.pc, 48, "the TWI vector was taken");
        assert_eq!(
            avr.read_data(TWCR) & TWINT,
            0,
            "entering the vector cleared the flag"
        );
    }
}
