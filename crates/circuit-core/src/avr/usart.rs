// SPDX-License-Identifier: GPL-2.0-or-later
//! USART0.
//!
//! The model is a frame timer, not a wire: writing `UDR0` starts a ten-bit
//! frame whose length follows the frame format in `UCSR0C` and the baud
//! divider in `UBRR0`, and the receive side hands the host one flat byte
//! queue. `RXC0`/`UDRE0`/`TXC0` are the datasheet's flags and levels, and the
//! host-facing queue is what the Uno element drains into the serial console.

use super::*;

/// USART registers, data addresses (ATmega328P).
pub const UCSR0A: usize = 0xC0;
pub const UCSR0B: usize = 0xC1;
pub const UCSR0C: usize = 0xC2;
pub const UBRR0L: usize = 0xC4;
pub const UBRR0H: usize = 0xC5;
pub const UDR0: usize = 0xC6;

/// `UCSR0A` bits.
pub(super) const RXC0: u8 = 1 << 7;
pub(super) const TXC0: u8 = 1 << 6;
pub(super) const UDRE0: u8 = 1 << 5;
pub(super) const U2X0: u8 = 1 << 1;
pub(super) const MPCM0: u8 = 1 << 0;

/// `UCSR0B` bits.
const RXCIE0: u8 = 1 << 7;
const TXCIE0: u8 = 1 << 6;
const UDRIE0: u8 = 1 << 5;
const RXEN0: u8 = 1 << 4;
const TXEN0: u8 = 1 << 3;
const UCSZ02: u8 = 1 << 2;

/// `UCSR0C` bits.
const UPM_MASK: u8 = 0b11 << 4;
const USBS0: u8 = 1 << 3;

/// How many received bytes the host may queue for the sketch.
const USART_RX_CAPACITY: usize = 64;

/// How much printed output waits for the host before the oldest is dropped.
const USART_OUT_CAPACITY: usize = 16 * 1024;

/// The USART's transmitter: the data register, the frame being shifted, and
/// the receive queue.
#[derive(Default)]
pub(super) struct UsartState {
    /// Byte in the data register, waiting for the shift register.
    tx_reg: Option<u8>,
    /// Byte being shifted out, with the cycle its frame ends.
    tx_shift: Option<(u8, u64)>,
    /// Cycles a frame takes, latched when the shift started.
    frame_cycles: u64,
    /// Bytes the sketch has printed, waiting for the host.
    out: Vec<u8>,
    /// The same bytes, waiting for the board to put them on its TX line
    /// ([`crate::uart`]).
    sent: Vec<u8>,
    /// Bytes the host has fed in, waiting for the sketch to read.
    pub(super) rx: Vec<u8>,
    /// TxD is low: a start bit or a 0 data bit is on the wire.
    txd_low: bool,
    /// The frame's level changes still to come on TxD: (cycle, low).
    txd_edges: std::collections::VecDeque<(u64, bool)>,
}

impl Avr {
    /// The bytes the sketch has written to the serial port since the last
    /// [`Avr::take_serial`].
    pub fn serial_output(&self) -> &[u8] {
        &self.usart.out
    }

    /// Collect the sketch's serial output and empty the buffer. A console
    /// front-end calls this once a frame and appends what it gets.
    pub fn take_serial(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.usart.out)
    }

    /// Feed bytes to the sketch as if they had arrived on the serial port.
    /// They queue for `Serial.read()`, and the receive interrupt fires when
    /// the sketch enabled it.
    pub fn serial_write_in(&mut self, bytes: &[u8]) {
        if self.read_data(UCSR0B) & RXEN0 == 0 {
            return; // the receiver is off: nothing arrives
        }
        for &b in bytes {
            if self.usart.rx.len() >= USART_RX_CAPACITY {
                break;
            }
            self.usart.rx.push(b);
        }
        if !self.usart.rx.is_empty() {
            self.data[UDR0] = self.usart.rx[0];
            self.data[UCSR0A] |= RXC0;
        }
    }

    /// Writing the data register starts a frame, if the transmitter is on
    /// and the register is free. The data register hands the byte to the
    /// shift register as soon as that is idle, which is what frees `UDRE0`
    /// for the next byte — the two-deep pipeline the Arduino core relies on.
    pub(super) fn write_udr(&mut self, value: u8) {
        if self.read_data(UCSR0B) & TXEN0 == 0 || self.usart.tx_reg.is_some() {
            return; // the transmitter is off, or the register is still full
        }
        self.usart.tx_reg = Some(value);
        self.data[UCSR0A] &= !(UDRE0 | TXC0);
        self.shift_if_idle();
    }

    /// Move the data register into the shift register when it is free.
    fn shift_if_idle(&mut self) {
        if self.usart.tx_shift.is_some() {
            return;
        }
        if let Some(b) = self.usart.tx_reg.take() {
            self.usart.frame_cycles = self.usart_frame_cycles();
            self.usart.tx_shift = Some((b, self.cycles + self.usart.frame_cycles));
            self.data[UCSR0A] |= UDRE0; // the register is free again
            self.lay_out_frame(b);
        }
    }

    /// Schedule the frame's bits on TxD: a start bit, the data bits least
    /// significant first, the parity bit if one is set, and the stop bits,
    /// one bit period each from now.
    fn lay_out_frame(&mut self, byte: u8) {
        let c = self.read_data(UCSR0C);
        let data_bits = u32::from(self.usart_frame_bits())
            - 2
            - u32::from(c & UPM_MASK != 0)
            - u32::from(c & USBS0 != 0);
        let mut levels = vec![false];
        for i in 0..data_bits.min(8) {
            levels.push(byte >> i & 1 != 0);
        }
        if c & UPM_MASK != 0 {
            // UPM0 set is odd parity.
            let ones = (byte & ((1u16 << data_bits.min(8)) - 1) as u8).count_ones();
            levels.push((ones % 2 == 1) ^ (c & (1 << 4) != 0));
        }
        levels.push(true);
        let bit = self.usart.frame_cycles / u64::from(self.usart_frame_bits());
        let start = self.cycles;
        let mut high = !self.usart.txd_low;
        for (i, &level) in levels.iter().enumerate() {
            if level != high {
                self.usart
                    .txd_edges
                    .push_back((start + i as u64 * bit, !level));
                high = level;
            }
        }
        self.update_txd();
    }

    /// Move TxD along its scheduled edges up to now.
    fn update_txd(&mut self) {
        let mut changed = false;
        while let Some(&(at, low)) = self.usart.txd_edges.front() {
            if at > self.cycles {
                break;
            }
            self.usart.txd_low = low;
            self.usart.txd_edges.pop_front();
            changed = true;
        }
        if changed {
            self.note_pins();
        }
    }

    /// TxD's level while the transmitter drives it: high when idle.
    pub(super) fn txd_level(&self) -> Option<bool> {
        (self.read_data(UCSR0B) & TXEN0 != 0).then_some(!self.usart.txd_low)
    }

    /// The direction bits of `port` as the pins see them: the transmitter
    /// makes TxD (PD1) an output and the receiver makes RxD (PD0) an input,
    /// whatever `DDRD` says (datasheet 20.6.1 and 20.7).
    pub fn pin_ddr(&self, port: usize) -> u8 {
        let mut ddr = self.read_data(DATA_DDR[port]);
        if port == 2 {
            let b = self.read_data(UCSR0B);
            if b & TXEN0 != 0 {
                ddr |= 1 << 1;
            }
            if b & RXEN0 != 0 {
                ddr &= !1;
            }
        }
        ddr
    }

    /// The bytes finished on the wire since the last call, for a board to
    /// post on its TX line.
    pub fn take_sent(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.usart.sent)
    }

    /// Bits a second at the current `UBRR0`/`U2X0` on an `f_cpu` clock.
    pub fn usart_baud(&self, f_cpu: u64) -> f64 {
        let ubrr = u64::from(self.read_data(UBRR0L)) | (u64::from(self.read_data(UBRR0H)) << 8);
        let div = if self.read_data(UCSR0A) & U2X0 != 0 {
            8
        } else {
            16
        };
        f_cpu as f64 / (div * (ubrr + 1)) as f64
    }

    /// Whether the receiver is on.
    pub fn usart_receiving(&self) -> bool {
        self.read_data(UCSR0B) & RXEN0 != 0
    }

    /// Cycles on the wire for one frame: ten for the Arduino core's 8N1
    /// (start, eight data, stop), scaled by whatever `UCSR0C` selects. The
    /// bit period comes from `UBRR0`, so the model needs no CPU frequency.
    fn usart_frame_cycles(&self) -> u64 {
        let ubrr = u64::from(self.read_data(UBRR0L)) | (u64::from(self.read_data(UBRR0H)) << 8);
        let div = if self.read_data(UCSR0A) & U2X0 != 0 {
            8
        } else {
            16
        };
        div * (ubrr + 1) * u64::from(self.usart_frame_bits())
    }

    /// Bits per frame: start, data, parity and stop.
    fn usart_frame_bits(&self) -> u8 {
        let c = self.read_data(UCSR0C);
        let data = if self.read_data(UCSR0B) & UCSZ02 != 0 {
            9
        } else {
            match (c >> 1) & 3 {
                0 => 5,
                1 => 6,
                2 => 7,
                _ => 8,
            }
        };
        let parity = u8::from(c & UPM_MASK != 0);
        let stop = if c & USBS0 != 0 { 2 } else { 1 };
        1 + data + parity + stop
    }

    /// The USART's three lines. Receive-complete and data-register-empty are
    /// levels the sketch resolves by reading or writing `UDR0`; transmit
    /// complete is a flag.
    pub(super) fn usart_irq(&self, v: u32) -> bool {
        let a = self.read_data(UCSR0A);
        let b = self.read_data(UCSR0B);
        match v {
            VEC_USART_RX => a & RXC0 != 0 && b & RXCIE0 != 0,
            VEC_USART_UDRE => a & UDRE0 != 0 && b & UDRIE0 != 0,
            VEC_USART_TX => a & TXC0 != 0 && b & TXCIE0 != 0,
            _ => false,
        }
    }

    /// A reset drops whatever frame the transmitter was shifting. The receive
    /// queue is the host's, so a byte waiting there stays waiting; `UDRE0`
    /// comes back and `RXC0` describes the queue.
    pub(super) fn reset_usart(&mut self) {
        self.usart.tx_reg = None;
        self.usart.tx_shift = None;
        self.usart.txd_edges.clear();
        self.usart.txd_low = false;
        self.data[UCSR0A] = UDRE0 | if self.usart.rx.is_empty() { 0 } else { RXC0 };
    }

    /// Finish a serial frame whose ten bit times have elapsed, hand the byte
    /// to the host, and move the next byte into the shift register.
    pub(super) fn tick_usart(&mut self) {
        if !self.usart.txd_edges.is_empty() {
            self.update_txd();
        }
        let Some((byte, done)) = self.usart.tx_shift else {
            return;
        };
        if self.cycles < done {
            return;
        }
        // A sketch can print without bound, so keep the newest output: a
        // console that never drains must not grow the heap forever.
        if self.usart.out.len() >= USART_OUT_CAPACITY {
            self.usart.out.drain(..USART_OUT_CAPACITY / 2);
        }
        self.usart.out.push(byte);
        if self.usart.sent.len() < USART_OUT_CAPACITY {
            self.usart.sent.push(byte);
        }
        self.usart.tx_shift = None;
        self.shift_if_idle();
        if self.usart.tx_shift.is_none() {
            self.data[UCSR0A] |= TXC0; // nothing left shifting: idle
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avr::testutil::*;

    /// What `Serial.begin(9600)` programs on a 16 MHz Uno: double speed,
    /// UBRR = 208, 8N1, both directions on. One bit is 8 * 209 = 1672
    /// cycles, so a frame is 16_720.
    fn begin_serial(avr: &mut Avr) {
        avr.write_data(UCSR0A, U2X0);
        avr.write_data(UBRR0H, 0);
        avr.write_data(UBRR0L, 208);
        avr.write_data(UCSR0C, 0b0000_0110); // 8 data bits, no parity, 1 stop
        avr.write_data(UCSR0B, RXEN0 | TXEN0);
    }

    #[test]
    fn a_serial_byte_takes_ten_bit_times_and_then_frees_the_register() {
        let mut avr = nops();
        begin_serial(&mut avr);
        avr.write_data(UDR0, b'A');
        // The byte goes straight to the shift register, which frees the data
        // register at once — that is the two-deep pipeline in action.
        assert_eq!(
            avr.read_data(UCSR0A) & UDRE0,
            UDRE0,
            "the register is free again"
        );
        assert_eq!(
            avr.read_data(UCSR0A) & TXC0,
            0,
            "but a frame is on the wire"
        );
        avr.run(16_719);
        assert!(
            avr.serial_output().is_empty(),
            "one cycle short of ten bit times"
        );
        avr.run(1);
        assert_eq!(avr.serial_output(), b"A");
        assert_eq!(
            avr.read_data(UCSR0A) & TXC0,
            TXC0,
            "the transmitter is idle"
        );
    }

    #[test]
    fn the_data_register_holds_exactly_one_queued_byte() {
        let mut avr = nops();
        begin_serial(&mut avr);
        avr.write_data(UDR0, b'A'); // into the shift register
        avr.write_data(UDR0, b'B'); // into the data register behind it
        avr.write_data(UDR0, b'C'); // dropped: two deep is the hardware's limit
        avr.run(16_720);
        assert_eq!(avr.serial_output(), b"A");
        avr.run(16_720);
        assert_eq!(avr.serial_output(), b"AB", "C was never accepted");
    }

    #[test]
    fn writing_the_data_register_with_the_transmitter_off_is_ignored() {
        let mut avr = nops();
        begin_serial(&mut avr);
        avr.write_data(UCSR0B, RXEN0); // TXEN0 off
        avr.write_data(UDR0, b'A');
        avr.run(20_000);
        assert!(avr.serial_output().is_empty());
        assert_eq!(
            avr.read_data(UCSR0A) & UDRE0,
            UDRE0,
            "the register stays free"
        );
    }

    #[test]
    fn the_data_register_empty_interrupt_is_a_level_the_handler_resolves() {
        // The Arduino core sends the first byte through the fast path and
        // queues the rest behind UDRIE0. The line stays asserted until the
        // handler has nothing left to write and disables it, because writing
        // UDR0 frees the register again immediately.
        let mut avr = nops();
        begin_serial(&mut avr);
        avr.write_data(UDR0, b'H');
        avr.write_data(UCSR0B, RXEN0 | TXEN0 | UDRIE0);
        assert!(
            avr.peripheral_irq(VEC_USART_UDRE),
            "the register is free: send more"
        );
        avr.run(16_720);
        assert_eq!(avr.serial_output(), b"H");
        avr.write_data(UDR0, b'i'); // what the handler does
        assert!(
            avr.peripheral_irq(VEC_USART_UDRE),
            "still free, still asking"
        );
        // The handler's own buffer ran dry, so it turns the line off.
        avr.write_data(UCSR0B, RXEN0 | TXEN0);
        assert!(!avr.peripheral_irq(VEC_USART_UDRE));
        // The queued byte still goes out, and TXC0 marks the end of it —
        // which is exactly what `Serial.flush()` waits for.
        assert_eq!(avr.read_data(UCSR0A) & TXC0, 0, "still shifting");
        avr.run(16_720);
        assert_eq!(avr.serial_output(), b"Hi");
        assert_eq!(
            avr.read_data(UCSR0A) & TXC0,
            TXC0,
            "and now the line is idle"
        );
    }

    #[test]
    fn a_received_byte_raises_rxc_and_a_program_read_consumes_it() {
        let mut avr = nops();
        begin_serial(&mut avr);
        avr.write_data(UCSR0B, RXEN0 | TXEN0 | RXCIE0);
        avr.serial_write_in(b"ok");
        assert_eq!(avr.read_data(UCSR0A) & RXC0, RXC0, "a byte is waiting");
        assert!(
            avr.peripheral_irq(VEC_USART_RX),
            "so the receiver asks for service"
        );
        // `lds r16, UDR0` is the handler's read: it consumes the byte.
        let lds = rd(LDS, 16);
        avr.flash[0] = lds;
        avr.flash[1] = UDR0 as u16;
        avr.run(2);
        assert_eq!(avr.reg(16), b'o');
        assert_eq!(
            avr.read_data(UCSR0A) & RXC0,
            RXC0,
            "another byte is still queued"
        );
        avr.flash[2] = lds;
        avr.flash[3] = UDR0 as u16;
        avr.run(2);
        assert_eq!(avr.reg(16), b'k');
        assert_eq!(avr.read_data(UCSR0A) & RXC0, 0, "the buffer is empty now");
        assert!(!avr.peripheral_irq(VEC_USART_RX));
    }

    #[test]
    fn the_receiver_has_to_be_enabled_for_input_to_arrive() {
        let mut avr = nops();
        avr.serial_write_in(b"x");
        assert_eq!(avr.read_data(UCSR0A) & RXC0, 0, "RXEN0 is still clear");
        begin_serial(&mut avr);
        avr.serial_write_in(b"x");
        assert_eq!(avr.read_data(UCSR0A) & RXC0, RXC0);
    }

    #[test]
    fn the_frame_length_follows_ucsr0c() {
        let mut avr = nops();
        begin_serial(&mut avr);
        avr.write_data(UCSR0C, 0b0000_1110); // 8 data bits, two stop bits
        avr.write_data(UDR0, b'x');
        avr.run(18_391); // 8 * 209 * 11 = 18_392
        assert!(avr.serial_output().is_empty());
        avr.run(1);
        assert_eq!(avr.serial_output(), b"x");
    }

    #[test]
    fn writing_ucsr0a_clears_txc_without_disturbing_the_other_flags() {
        let mut avr = nops();
        begin_serial(&mut avr);
        avr.write_data(UDR0, b'z');
        avr.run(16_720);
        assert_eq!(avr.read_data(UCSR0A) & TXC0, TXC0);
        // The core's idiom, which must not clobber UDRE0 or RXC0.
        let a = avr.read_data(UCSR0A);
        avr.write_data(UCSR0A, (a & (U2X0 | MPCM0)) | TXC0);
        assert_eq!(
            avr.read_data(UCSR0A) & TXC0,
            0,
            "TXC0 is write-one-to-clear"
        );
        assert_eq!(avr.read_data(UCSR0A) & UDRE0, UDRE0, "UDRE0 is read-only");
        assert_eq!(avr.read_data(UCSR0A) & U2X0, U2X0, "U2X0 survives");
    }

    /// PD1's level changes in the pin log, as (cycle, high).
    fn txd_edges(avr: &Avr) -> Vec<(u64, bool)> {
        let mut last = None;
        let mut out = Vec::new();
        for c in avr.pin_changes().iter().filter(|c| c.port == 2) {
            let high = c.level & 2 != 0;
            if last != Some(high) {
                out.push((c.cycle, high));
                last = Some(high);
            }
        }
        out
    }

    #[test]
    fn the_transmitter_takes_over_txd_and_idles_it_high() {
        let mut avr = nops();
        assert!(!avr.pin_level(2, 1));
        begin_serial(&mut avr);
        // Datasheet 20.6: "the Transmitter will override normal port
        // operation for the TxD pin" and the receiver makes RxD an input.
        assert_eq!(avr.pin_ddr(2) & 3, 2);
        assert!(avr.pin_level(2, 1), "the idle line is high");
    }

    #[test]
    fn a_frame_goes_out_on_txd_bit_by_bit() {
        let mut avr = nops();
        begin_serial(&mut avr);
        avr.run(1);
        avr.take_pin_changes();
        let c0 = avr.cycle_stamp();
        avr.write_data(UDR0, b'A');
        avr.run(16_720);
        // 'A' is 0x41: start 0, then bits 0..7 LSB first 1,0,0,0,0,0,1,0,
        // then stop 1; 1672 cycles a bit. An edge lands within an
        // instruction (a NOP here, one cycle) of its bit boundary.
        let b = 1672;
        let want = [
            (c0, false),
            (c0 + b, true),
            (c0 + 2 * b, false),
            (c0 + 7 * b, true),
            (c0 + 8 * b, false),
            (c0 + 9 * b, true),
        ];
        let got = txd_edges(&avr);
        assert_eq!(got.len(), want.len(), "{got:?}");
        for ((gc, gh), (wc, wh)) in got.iter().zip(want) {
            assert_eq!(*gh, wh);
            assert!(
                (wc..=wc + 1).contains(gc),
                "edge at {gc}, bit boundary {wc}"
            );
        }
        assert_eq!(avr.take_sent(), b"A");
        assert_eq!(avr.serial_output(), b"A", "the console still sees it");
    }

    #[test]
    fn the_baud_rate_follows_ubrr_and_u2x() {
        let mut avr = nops();
        begin_serial(&mut avr);
        // 16 MHz / (8 × 209) = 9569 baud: the Uno's "9600".
        assert!((avr.usart_baud(16_000_000) - 9569.4).abs() < 0.1);
    }
}
