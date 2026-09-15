// SPDX-License-Identifier: GPL-2.0-or-later
//! An AVR (ATmega328P-class) CPU core: instruction decoder, memory map and
//! interrupt plumbing, plus the Intel HEX loader firmware arrives through and
//! the base64 packaging the circuit file stores it in.
//!
//! This is **not** a port of CircuitJS1: the reference simulator has no
//! microcontroller element. The normative sources are the Atmel AVR
//! Instruction Set Manual (DOC0856: opcode encodings, operand layouts and
//! flag behaviour) and the ATmega328P datasheet (memory map, vector table,
//! per-instruction cycle counts). Undefined opcodes execute as `nop`, as the
//! hardware does, which also makes erased flash (`0xFFFF`) harmless.
//!
//! # Reproducibility
//!
//! The core is a pure state machine over integer arithmetic: no clock, no
//! randomness, no floating point. Given the same flash image and the same
//! sampled inputs it executes the same instruction sequence on every
//! platform, like the rest of the port.
//!
//! # Interaction
//!
//! The core owns only bytes. The direction of a pin and the level the outside
//! world drives into `PINx` are pushed in and pulled out by the element at
//! each timestep boundary ([`Avr::run`] never sees a solver): inputs are
//! written straight into the `PINx` data bytes, and [`Avr::write_data`]
//! ignores writes to those bytes, so a program storing to a PIN register
//! reads back the sampled level, exactly like the hardware.

use std::collections::BTreeMap;
use std::fmt;

// ---------------------------------------------------------------------------
// Data-space layout (ATmega328P)
// ---------------------------------------------------------------------------

/// I/O registers live at data address `io + 0x20`; the window covers
/// data `0x20..=0x5F`.
pub const IO_BASE: usize = 0x20;
/// First SRAM address; SRAM is `0x100..=0x8FF` (2 KiB).
pub const SRAM_BASE: usize = 0x100;
/// One past the last byte of the emulated data space.
pub const DATA_END: usize = 0x900;

/// SREG: I/O 0x3F.
pub const SREG: usize = 0x5F;
/// SPL/SPH: I/O 0x3D/0x3E.
pub const SPL: usize = 0x5D;
pub const SPH: usize = 0x5E;

/// I/O-space addresses of the three ports, for callers that name registers.
pub const IO_PIN: [usize; 3] = [0x03, 0x06, 0x09];
pub const IO_DDR: [usize; 3] = [0x04, 0x07, 0x0A];
pub const IO_PORT: [usize; 3] = [0x05, 0x08, 0x0B];

/// The same three ports in data space (I/O + 0x20): B, C, D.
pub const DATA_PIN: [usize; 3] = [0x23, 0x26, 0x29];
pub const DATA_DDR: [usize; 3] = [0x24, 0x27, 0x2A];
pub const DATA_PORT: [usize; 3] = [0x25, 0x28, 0x2B];

/// SREG bit masks.
pub const F_C: u8 = 1 << 0;
pub const F_Z: u8 = 1 << 1;
pub const F_N: u8 = 1 << 2;
pub const F_V: u8 = 1 << 3;
pub const F_S: u8 = 1 << 4;
pub const F_H: u8 = 1 << 5;
pub const F_T: u8 = 1 << 6;
pub const F_I: u8 = 1 << 7;

/// 32 Ki words of program memory, as on the ATmega328P.
pub const FLASH_WORDS: usize = 32 * 1024;

/// `avr-libc`'s `_VECTOR(k)` — and with it the datasheet's vector table,
/// where slot 0 is RESET and slot 1 is INT0 — puts vector `k` at byte `4 * k`,
/// i.e. word `2 * k`: each slot is one `jmp`. `TIMER0_OVF` is `_VECTOR(16)`
/// and therefore word 0x20, which is exactly where `__vector_16` lands in a
/// sketch linked by the real toolchain (byte 0x40 of blink.ino.elf).
pub const VECTOR_STRIDE_WORDS: u16 = 2;

/// Vector numbers, as `avr-libc`'s `_VECTOR(n)` and the datasheet table
/// number them (1 = RESET).
pub const VEC_INT0: u32 = 1;
pub const VEC_INT1: u32 = 2;
pub const VEC_TIMER2_COMPA: u32 = 7;
pub const VEC_TIMER2_COMPB: u32 = 8;
pub const VEC_TIMER2_OVF: u32 = 9;
pub const VEC_TIMER1_CAPT: u32 = 10;
pub const VEC_TIMER1_COMPA: u32 = 11;
pub const VEC_TIMER1_COMPB: u32 = 12;
pub const VEC_TIMER1_OVF: u32 = 13;
pub const VEC_TIMER0_COMPA: u32 = 14;
pub const VEC_TIMER0_COMPB: u32 = 15;
pub const VEC_TIMER0_OVF: u32 = 16;
pub const VEC_SPI_STC: u32 = 17;
pub const VEC_USART_RX: u32 = 18;
pub const VEC_USART_UDRE: u32 = 19;
pub const VEC_USART_TX: u32 = 20;
pub const VEC_ADC: u32 = 21;
pub const VEC_EE_READY: u32 = 22;
pub const VEC_ANALOG_COMP: u32 = 23;
pub const VEC_TWI: u32 = 24;
pub const VEC_SPM_READY: u32 = 25;
pub const VEC_PCINT0: u32 = 3;
pub const VEC_PCINT1: u32 = 4;
pub const VEC_PCINT2: u32 = 5;

/// Power-on stack pointer: the top of SRAM.
pub const SP_RESET: usize = DATA_END - 1;

// ---------------------------------------------------------------------------
// The core
// ---------------------------------------------------------------------------

/// One emulated AVR core.
pub struct Avr {
    /// Program memory as 16-bit instruction words.
    flash: Vec<u16>,
    /// Register file + I/O + SRAM in one byte array laid out exactly like the
    /// chip's data space: `0x00..0x1F` registers, `0x20..0x5F` I/O,
    /// `0x100..0x8FF` SRAM. A flat array makes `LD`/`ST`/`IN`/`OUT`/`PUSH`
    /// share one path and needs no `unsafe`.
    data: [u8; DATA_END],
    /// Program counter, in **words**.
    pub pc: u16,
    /// Total cycles executed since the core was constructed or reset.
    pub cycles: u64,
    /// One bit per interrupt source currently requesting service, indexed by
    /// the datasheet's vector number. Peripheral models inside the core set
    /// their own flags instead (see [`Avr::interrupt_vector`]); this mask is
    /// for lines the host drives with [`Avr::irq_raise`].
    pending: u32,
    /// The two 8-bit timer/counters and the 16-bit one.
    t0: TimerState,
    t1: TimerState,
    t2: TimerState,
    /// The analog-to-digital conversion in flight, if any.
    adc: AdcState,
    /// Voltages the host presents to the ADC: AVcc, the AREF pin, and the
    /// eight single-ended channels. The element refreshes them every
    /// timestep, the same way `sync_pins` refreshes the digital inputs.
    adc_vcc: f64,
    adc_aref: f64,
    adc_pins: [f64; 8],
    /// The EEPROM array (1 KiB on the 328P) and the write in flight. The
    /// contents survive a reset, as on the chip; only `Avr::new` starts them
    /// at the erased value.
    eeprom: [u8; EEPROM_SIZE],
    ee: EepromState,
    /// The USART's transmitter, receive queue and the bytes the sketch has
    /// printed for the host to collect.
    usart: UsartState,
    /// The SPI transfer in flight, if any.
    spi: SpiState,
    /// The TWI operation in flight, if any, and where the bus stands.
    twi: TwiState,
}

impl Default for Avr {
    fn default() -> Self {
        Self::new()
    }
}

impl Avr {
    pub fn new() -> Self {
        let mut avr = Avr {
            flash: vec![0xFFFF; FLASH_WORDS],
            data: [0; DATA_END],
            pc: 0,
            cycles: 0,
            pending: 0,
            t0: TimerState::initial(),
            t1: TimerState::initial(),
            t2: TimerState::initial(),
            adc: AdcState::default(),
            adc_vcc: DEFAULT_AVCC,
            adc_aref: DEFAULT_AVCC,
            adc_pins: [0.0; 8],
            eeprom: [0xFF; EEPROM_SIZE], // erased parts read 0xFF
            ee: EepromState::default(),
            usart: UsartState::default(),
            spi: SpiState::default(),
            twi: TwiState::default(),
        };
        // The data register starts empty, as it does coming out of reset.
        avr.data[UCSR0A] = UDRE0;
        // TWSR's status field comes up as 0xF8, "no relevant state information
        // available" — the register's documented reset value. The datasheet
        // also gives it that code whenever TWINT is clear; this model keeps
        // the last operation's status there until the next one reports. No
        // firmware can tell the two apart: the Arduino core reads the register
        // only inside its interrupt handler, with TWINT set.
        avr.data[TWSR] = TW_NO_INFO;
        avr
    }

    /// Power-on reset: clear the register file, point at the reset vector,
    /// and park the stack pointer at the top of SRAM.
    pub fn reset_cpu(&mut self) {
        self.data = [0; DATA_END];
        self.pending = 0;
        self.pc = 0;
        self.cycles = 0;
        self.set_sp(SP_RESET);
        self.t0 = TimerState::initial();
        self.t1 = TimerState::initial();
        self.t2 = TimerState::initial();
        self.adc = AdcState::default();
        // A reset aborts a write in flight but keeps what was written.
        self.ee = EepromState::default();
        self.data[EECR] = 0;
        // The transmitter drops whatever frame it was shifting; the receive
        // queue is the host's, so a byte waiting there stays waiting.
        self.usart.tx_reg = None;
        self.usart.tx_shift = None;
        self.data[UCSR0A] = UDRE0 | if self.usart.rx.is_empty() { 0 } else { RXC0 };
        // A reset drops a transfer in flight; the shift register stops where
        // the clock did, so nothing is received and no flag is raised.
        self.spi = SpiState::default();
        // Likewise a TWI operation, which leaves the bus mid-byte; the status
        // field goes back to its 0xF8 reset value.
        self.twi = TwiState::default();
        self.data[TWSR] = TW_NO_INFO;
    }

    pub fn flash(&self) -> &[u16] {
        &self.flash
    }

    /// Program word `w`; fetching past the end wraps like a truncated
    /// address bus.
    fn fetch_word(&self, w: usize) -> u16 {
        self.flash[w & (FLASH_WORDS - 1)]
    }

    /// One program-memory **byte**; unwritten flash reads `0xFF`, like erased
    /// memory.
    pub fn flash_byte(&self, addr: usize) -> u8 {
        (self.fetch_word(addr >> 1) >> (8 * (addr & 1))) as u8
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn sreg(&self) -> u8 {
        self.data[SREG]
    }

    /// Record the levels the outside world drives into one port's pins,
    /// bypassing the write-ignore rule that applies to *program* stores.
    /// The element calls this once per timestep with its sampled solver
    /// voltages; `IN`/`LDS`/bit-tests then observe them.
    pub fn sync_pins(&mut self, port: usize, bits: u8) {
        let group = port & 3;
        let addr = DATA_PIN[group];
        let changed = self.data[addr] ^ bits;
        if changed != 0 {
            // A pin-change group's flag is raised by any pin that moves and
            // is enabled in its mask; the mask gates the flag, the group
            // enable only gates the interrupt.
            if changed & self.read_data(PCMSK[group]) != 0 {
                self.data[PCIFR] |= 1 << group;
            }
            // INT0 and INT1 watch port D, bits 2 and 3.
            if group == 2 {
                self.note_int_edge(0, changed, bits);
                self.note_int_edge(1, changed, bits);
            }
            // Timer1's input capture watches port B, bit 0 (ICP1 = D8).
            if group == 0 {
                self.note_capture_edge(changed, bits);
            }
        }
        self.data[addr] = bits;
    }

    /// Capture the counter into `ICR1` when ICP1 moves the way `ICES1`
    /// selects. The noise canceller (`ICNC1`) is not modelled: this core sees
    /// one pin sample per timestep, orders of magnitude coarser than the four
    /// samples it filters over, so there is nothing left for it to reject.
    fn note_capture_edge(&mut self, changed: u8, bits: u8) {
        const ICP1: u8 = 1 << 0;
        if changed & ICP1 == 0 {
            return;
        }
        let rising = bits & ICP1 != 0;
        let wants_rising = self.read_data(TIMER1.tccr_b) & ICES1 != 0;
        if rising != wants_rising {
            return; // the edge went the other way
        }
        let tcnt = rd16(&self.data, TIMER1.tcnt_l);
        wr16(&mut self.data, TIMER1.icr_l, tcnt);
        self.data[TIMER1.tifr] |= TIFR_ICF;
    }

    /// Raise `INTFn` when PD2/PD3 moves the way `ISCn` selects. Low-level
    /// mode has no flag at all: there the request *is* the pin's level, which
    /// [`Avr::ext_irq`] reads directly (and which an ISR cannot clear).
    fn note_int_edge(&mut self, index: usize, changed: u8, bits: u8) {
        let bit = 1 << (2 + index);
        if changed & bit == 0 {
            return;
        }
        let high = bits & bit != 0;
        let triggered = match (self.read_data(EICRA) >> (2 * index)) & 3 {
            1 => true,      // any edge
            2 => !high,     // falling edge
            3 => high,      // rising edge
            _ => false,     // low level: no flag to raise
        };
        if triggered {
            self.data[EIFR] |= 1 << index;
        }
    }

    /// Record the voltages the outside world presents to the ADC: AVcc, the
    /// AREF pin, and channels 0..7 (A0..A5 on the Uno; 6 and 7 are not
    /// bonded). The element calls this once per timestep alongside
    /// [`Avr::sync_pins`].
    pub fn set_adc_inputs(&mut self, vcc: f64, aref: f64, pins: [f64; 8]) {
        self.adc_vcc = vcc;
        self.adc_aref = aref;
        self.adc_pins = pins;
    }

    /// The reference voltage `ADMUX` selects: the AREF pin, AVcc, or the
    /// internal 1.1 V bandgap.
    fn adc_reference(&self, admux: u8) -> f64 {
        match admux & REFS_MASK {
            0x00 => self.adc_aref,
            0x40 => self.adc_vcc,
            _ => BANDGAP_V, // 0b11 is the bandgap; 0b10 is reserved on this part
        }
    }

    /// The voltage on the channel `ADMUX` selects. The reserved channels read
    /// as ground.
    fn adc_channel_volts(&self, admux: u8) -> f64 {
        match admux & MUX_MASK {
            0..=7 => self.adc_pins[(admux & MUX_MASK) as usize],
            0x08 => TEMP_SENSOR_V, // the on-chip sensor, at its nominal reading
            0x0E => BANDGAP_V,     // the 1.1 V bandgap can measure itself
            _ => 0.0,              // GND, and the channels this model does not sample
        }
    }

    /// Latch everything a conversion needs when it starts: the cycle it
    /// began, the voltage the sample-and-hold takes, and the reference and
    /// result format the firmware had selected — the hardware fixes all of
    /// those at the start, not at the end.
    fn latched_conversion(&self) -> AdcState {
        let admux = self.read_data(ADMUX);
        AdcState {
            conv_start: Some(self.cycles),
            sample: self.adc_channel_volts(admux),
            vref: self.adc_reference(admux),
            adlar: admux & ADLAR != 0,
        }
    }

    pub fn flag(&self, bit: u8) -> bool {
        self.data[SREG] & bit != 0
    }

    /// `SPL`/`SPH` are live bytes of `data` on the real part (reading SREG
    /// through `IN` sees whatever was written); the stack pointer is simply
    /// that little-endian pair.
    pub fn sp(&self) -> usize {
        u16::from_le_bytes([self.data[SPL], self.data[SPH]]) as usize
    }

    pub fn set_sp(&mut self, sp: usize) {
        let b = (sp as u16).to_le_bytes();
        self.data[SPL] = b[0];
        self.data[SPH] = b[1];
    }

    pub fn irq_raise(&mut self, vector: u32) {
        self.pending |= 1u32 << vector;
    }

    pub fn irq_clear(&mut self, vector: u32) {
        self.pending &= !(1u32 << vector);
    }

    pub fn irq_pending(&self) -> u32 {
        self.pending
    }

    // ---- data-space access ------------------------------------------------

    /// Data-space read. Addresses past the emulated space read as 0.
    pub fn read_data(&self, addr: usize) -> u8 {
        self.data.get(addr).copied().unwrap_or(0)
    }

    /// A data-space read the *program* performs. Almost every address is
    /// plain memory; reading the USART data register also consumes a
    /// received byte, and clears `RXC0` once the receive buffer empties.
    /// The SPI's flags go the same way: reading `SPSR` arms the
    /// datasheet's clearing sequence, and the `SPDR` access that follows
    /// ends it.
    fn load(&mut self, addr: usize) -> u8 {
        if addr == UDR0 && !self.usart.rx.is_empty() {
            let v = self.usart.rx.remove(0);
            if self.usart.rx.is_empty() {
                self.data[UCSR0A] &= !RXC0;
            }
            self.data[UDR0] = v;
        }
        if addr == SPSR {
            self.spi.spsr_read = true;
        } else if addr == SPDR && self.spi.spsr_read {
            self.data[SPSR] &= !(SPIF | WCOL);
            self.spi.spsr_read = false;
        }
        self.read_data(addr)
    }

    /// Data-space write. Writes to a `PINx` register are ignored: those bits
    /// are driven by the outside world, refreshed by the element at every
    /// timestep boundary, so the program's own stores never masquerade as
    /// pin state — exactly the hardware behaviour.
    pub fn write_data(&mut self, addr: usize, value: u8) {
        if addr == DATA_PIN[0] || addr == DATA_PIN[1] || addr == DATA_PIN[2] {
            return;
        }
        // Timer interrupt flags are write-one-to-clear.
        if addr == TIMER0.tifr || addr == TIMER1.tifr || addr == TIMER2.tifr {
            self.data[addr] &= !value;
            return;
        }
        if addr == EECR {
            self.write_eecr(value);
            return;
        }
        if addr == UDR0 {
            self.write_udr(value);
            return;
        }
        if addr == SPDR {
            self.write_spdr(value);
            return;
        }
        if addr == SPSR {
            // Only the double-speed bit takes a value; SPIF and WCOL are
            // flags, cleared through the `SPSR`/`SPDR` read sequence.
            self.data[SPSR] = (self.data[SPSR] & !SPI2X) | (value & SPI2X);
            return;
        }
        if addr == TWCR {
            self.write_twcr(value);
            return;
        }
        if addr == TWSR {
            // The prescaler belongs to the sketch; the status field above it
            // is the hardware's report of the last operation and ignores
            // writes. (The sketch writes TWSR for the prescaler alone, and the
            // Arduino core does so while a status is sitting there.)
            self.data[TWSR] = (self.data[TWSR] & TW_STATUS_MASK) | (value & TWPS_MASK);
            return;
        }
        if addr == UCSR0A {
            // UCSR0A is mostly read-only flags: only U2X0 and MPCM0 take a
            // value, TXC0 is write-one-to-clear, and the sketch's
            // `*_ucsra = (*_ucsra & (U2X0|MPCM0)) | TXC0` must not disturb
            // RXC0/UDRE0.
            let writable = U2X0 | MPCM0;
            let mut cur = (self.data[UCSR0A] & !writable) | (value & writable);
            if value & TXC0 != 0 {
                cur &= !TXC0;
            }
            self.data[UCSR0A] = cur;
            return;
        }
        if addr == UBRR0H {
            self.data[UBRR0H] = value & 0x0F; // twelve baud-rate bits in all
            return;
        }
        if addr == EEARH {
            // Only the low two bits are address bits; the rest read zero.
            self.data[EEARH] = value & EEARH_MASK;
            return;
        }
        // The interrupt flag registers are write-one-to-clear.
        if addr == EIFR || addr == PCIFR {
            self.data[addr] &= !value;
            return;
        }
        // ADCSRA mixes plain bits, a write-one-to-clear flag and the ADSC
        // start request, which stays set until the conversion finishes.
        if addr == ADCSRA {
            let plain = ADEN | ADATE | ADIE | ADPS_MASK;
            let mut cur = (self.data[ADCSRA] & !plain) | (value & plain);
            if value & ADIF != 0 {
                cur &= !ADIF;
            }
            if self.adc.conv_start.is_some() {
                cur |= ADSC; // a start request while busy is ignored
            } else if value & ADSC != 0 && cur & ADEN != 0 {
                self.adc = self.latched_conversion();
                cur |= ADSC;
            } else {
                cur &= !ADSC;
            }
            self.data[ADCSRA] = cur;
            return;
        }
        // The 16-bit timer's registers are written high byte first; the value
        // takes effect when the low byte arrives, as on the chip.
        if addr == TIMER1.tcnt_h || addr == TIMER1.ocr_a_h || addr == TIMER1.ocr_b_h
            || addr == TIMER1.icr_h
        {
            self.t1.hi_temp = value;
            return;
        }
        if addr == TIMER1.tcnt_l || addr == TIMER1.ocr_a_l || addr == TIMER1.ocr_b_l
            || addr == TIMER1.icr_l
        {
            if let Some(slot) = self.data.get_mut(addr) {
                *slot = value;
            }
            if let Some(slot) = self.data.get_mut(addr + 1) {
                *slot = self.t1.hi_temp;
            }
            return;
        }
        // Re-selecting the clock source restarts the prescaler on the chip, so
        // the next tick is a whole prescaler period away.
        if addr == TIMER0.tccr_b || addr == TIMER2.tccr_b || addr == TIMER1.tccr_b {
            let now = self.cycles;
            if addr == TIMER0.tccr_b {
                self.t0.last_tick = now;
            } else if addr == TIMER2.tccr_b {
                self.t2.last_tick = now;
            } else {
                self.t1.last_tick = now;
            }
        }
        if let Some(slot) = self.data.get_mut(addr) {
            *slot = value;
        }
    }

    /// `EECR` is mostly strobes: `EERE` starts a read (the hardware clears it
    /// when `EEDR` is loaded, which this model does immediately), `EEMPE`
    /// opens a four-cycle window, and `EEPE` starts the write — but only
    /// inside that window. That pairing is how the silicon guards against a
    /// stray store starting an erase.
    fn write_eecr(&mut self, value: u8) {
        let plain = EERIE | EEPM_MASK;
        let busy = self.ee.write_done.is_some();
        let mut cur = (self.data[EECR] & !plain) | (value & plain);
        if value & EEMPE != 0 {
            self.ee.eempe_until = self.cycles + EEMPE_WINDOW;
        }
        if busy {
            cur |= EEPE; // the write runs on; further strobes are ignored
        } else if value & EEPE != 0 && self.cycles < self.ee.eempe_until {
            self.ee.addr = self.ee_address();
            self.ee.value = self.data[EEDR];
            self.ee.write_done = Some(self.cycles + ee_write_cycles(value));
            self.ee.eempe_until = 0; // the window is consumed
            cur |= EEPE;
        }
        if !busy && value & EERE != 0 {
            let addr = self.ee_address();
            self.data[EEDR] = self.eeprom[addr];
        }
        self.data[EECR] = cur;
    }

    fn ee_address(&self) -> usize {
        (usize::from(self.data[EEARH]) << 8 | usize::from(self.data[EEARL])) & (EEPROM_SIZE - 1)
    }

    /// The EEPROM contents. They survive a reset, as on the chip.
    pub fn eeprom(&self) -> &[u8; EEPROM_SIZE] {
        &self.eeprom
    }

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
    fn write_udr(&mut self, value: u8) {
        if self.read_data(UCSR0B) & TXEN0 == 0 || self.usart.tx_reg.is_some() {
            return; // the transmitter is off, or the register is still full
        }
        self.usart.tx_reg = Some(value);
        self.data[UCSR0A] &= !(UDRE0 | TXC0);
        self.shift_if_idle();
    }

    /// Writing the SPI data register starts a transfer in master mode. With
    /// the SPI disabled — or as a slave, whose clock comes from outside —
    /// the byte just sits in the register. A write while the shift register
    /// is still busy collides: the byte is dropped and `WCOL` is raised, the
    /// collision the Arduino core's `transfer()` never provokes because it
    /// waits for `SPIF` first.
    fn write_spdr(&mut self, value: u8) {
        if self.spi.done.is_some() {
            self.data[SPSR] |= WCOL;
            return;
        }
        self.data[SPDR] = value;
        // Writing the data register clears the completion flag (datasheet
        // §19.5.2), which is what lets a streaming sketch reuse the register
        // without reading the status first.
        self.data[SPSR] &= !SPIF;
        let spcr = self.read_data(SPCR);
        if spcr & SPE != 0 && spcr & MSTR != 0 {
            let div = spi_clock_div(spcr, self.read_data(SPSR));
            self.spi.done = Some(self.cycles + 8 * div);
        }
    }

    /// `TWCR` is the whole interface in one register, so this is where the
    /// datasheet's command sequence lives. Writing a one to `TWINT` clears it,
    /// and that same write is the command: `TWSTA` puts a START on the bus,
    /// `TWSTO` a STOP, and with neither the interface shifts `TWDR` out — or
    /// shifts a byte in if the address just sent was an address to read from.
    /// The interface is idle when `twi.done` is `None`, which is the same
    /// thing as `TWINT` being set apart from inside an ISR (this core clears
    /// the flag on the way into the vector, as it does for every peripheral's
    /// flag, so the flag alone cannot say whether a command would land).
    fn write_twcr(&mut self, value: u8) {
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

    /// Move the data register into the shift register when it is free.
    fn shift_if_idle(&mut self) {
        if self.usart.tx_shift.is_some() {
            return;
        }
        if let Some(b) = self.usart.tx_reg.take() {
            self.usart.frame_cycles = self.usart_frame_cycles();
            self.usart.tx_shift = Some((b, self.cycles + self.usart.frame_cycles));
            self.data[UCSR0A] |= UDRE0; // the register is free again
        }
    }

    /// Cycles on the wire for one frame: ten for the Arduino core's 8N1
    /// (start, eight data, stop), scaled by whatever `UCSR0C` selects. The
    /// bit period comes from `UBRR0`, so the model needs no CPU frequency.
    fn usart_frame_cycles(&self) -> u64 {
        let ubrr = u64::from(self.read_data(UBRR0L)) | (u64::from(self.read_data(UBRR0H)) << 8);
        let div = if self.read_data(UCSR0A) & U2X0 != 0 { 8 } else { 16 };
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

    /// The register file (data `0x00..=0x1F`), borrowed out for the element's
    /// per-step synchronisation.
    pub fn reg(&self, n: usize) -> u8 {
        self.data[n & 0x1F]
    }

    pub fn set_reg(&mut self, n: usize, v: u8) {
        self.data[n & 0x1F] = v;
    }

    // ---- instruction helpers ----------------------------------------------

    fn reg16(&self, lo: usize) -> u16 {
        u16::from_le_bytes([self.reg(lo), self.reg(lo + 1)])
    }

    fn set_reg16(&mut self, lo: usize, v: u16) {
        let b = v.to_le_bytes();
        self.set_reg(lo, b[0]);
        self.set_reg(lo + 1, b[1]);
    }

    fn push16(&mut self, v: u16) {
        let sp = self.sp();
        let b = v.to_le_bytes();
        self.write_data(sp, b[0]);
        self.write_data(sp.wrapping_sub(1), b[1]);
        self.set_sp(sp.wrapping_sub(2));
    }

    /// Recompute `S = N xor V` from the flags currently in SREG.
    fn fix_s(&mut self) {
        let s = self.data[SREG];
        let bit = if (s & (F_N | F_V)).count_ones() == 1 {
            F_S
        } else {
            0
        };
        self.data[SREG] = (s & !F_S) | bit;
    }

    /// ADD/ADC: store `a + b + carry_in` in `Rd` and set all flags.
    fn alu_add(&mut self, dst: usize, a: u8, b: u8, c_in: u8) {
        let sum = a as u16 + b as u16 + c_in as u16;
        let res = sum as u8;
        self.set_reg(dst, res);
        let h = (((a & b) | (b & !res) | (!res & a)) >> 3) & 1;
        let v = ((a ^ !b) & (a ^ res)) >> 7;
        self.data[SREG] = (self.data[SREG] & (F_T | F_I))
            | if res == 0 { F_Z } else { 0 }
            | if res & 0x80 != 0 { F_N } else { 0 }
            | (v << 3)
            | (h << 5)
            | if sum > 0xFF { F_C } else { 0 };
        self.fix_s();
    }

    /// SUB/SBC/SUBI/SBCI (store, `dst = Some`), CP/CPI/CPSE-style compare and
    /// CPC (`dst = None`); `z_chain` selects CPC's "Z only ever clears" rule.
    fn alu_sub(&mut self, dst: Option<usize>, a: u8, b: u8, c_in: u8, z_chain: bool) {
        let sub = b as u16 + c_in as u16;
        let res = (a as u16).wrapping_sub(sub) as u8;
        if let Some(d) = dst {
            self.set_reg(d, res);
        }
        let h = (((!a & b) | (b & res) | (res & !a)) >> 3) & 1;
        let v = ((a ^ b) & (a ^ res)) >> 7;
        let prev = self.data[SREG];
        let z = if z_chain {
            res == 0 && prev & F_Z != 0
        } else {
            res == 0
        };
        let c = if z_chain && b as u16 + c_in as u16 == a as u16 && c_in == 0 {
            prev & F_C != 0 // equal operands leave the borrow chain alone
        } else {
            sub > a as u16
        };
        self.data[SREG] = (prev & (F_T | F_I))
            | if z { F_Z } else { 0 }
            | if res & 0x80 != 0 { F_N } else { 0 }
            | (v << 3)
            | (h << 5)
            | if c { F_C } else { 0 };
        self.fix_s();
    }

    /// Z/N/V/S for AND/OR/EOR/COM and their immediate forms: V is the odd
    /// parity of the result; C is left for the caller to clear (or set).
    fn flags_logic(&mut self, res: u8) {
        let v = (res.count_ones() & 1) as u8;
        self.data[SREG] = (self.data[SREG] & (F_T | F_I | F_C))
            | if res == 0 { F_Z } else { 0 }
            | if res & 0x80 != 0 { F_N } else { 0 }
            | (v << 3);
        self.fix_s();
    }

    /// Shared flag write for the shifts and rotates: C/Z/N/V/S from the
    /// result and the outgoing bit.
    fn flags_shift(&mut self, res: u8, c_out: u8) {
        let n = res >> 7;
        let v = (c_out ^ n) & 1;
        self.data[SREG] = (self.data[SREG] & (F_T | F_I))
            | if res == 0 { F_Z } else { 0 }
            | if res & 0x80 != 0 { F_N } else { 0 }
            | (v << 3)
            | if c_out != 0 { F_C } else { 0 };
        self.fix_s();
    }

    /// True for the four multi-word instructions a skip must step over in two
    /// words instead of one.
    fn is_two_word(op: u16) -> bool {
        matches!(op & 0xfe0f, 0x9000 | 0x9200) // LDS, STS
            || matches!(op & 0xfe0e, 0x940c | 0x940e) // JMP, CALL
    }

    /// The 6-bit displacement of the LDD/STD family: bits `[2:0]`, `[11:10]`
    /// and `[13:12]`.
    fn ld_disp(op: u16) -> usize {
        ((op & 7) | ((op >> 7) & 0x38) | ((op >> 8) & 0x20)) as usize
    }

    /// Skip the next instruction: one base cycle plus one per word of the
    /// skipped instruction (two words for `LDS`/`STS`/`CALL`/`JMP`).
    fn skip(&self, pc: &mut usize) -> u32 {
        let next = self.fetch_word(*pc);
        let extra = usize::from(Self::is_two_word(next));
        *pc += 1 + extra;
        2 + extra as u32
    }

    // ---- the decoder --------------------------------------------------------

    /// Execute one instruction; returns the cycles it consumed.
    ///
    /// `pc` convention: the opcode is fetched, then the *local* `pc` starts
    /// one word past it; multi-word operands are consumed from there, jumps
    /// write an absolute or relative value, and the local is stored back at
    /// the end. This keeps every arm's arithmetic in one place.
    fn step(&mut self) -> u32 {
        let op = self.fetch_word(self.pc as usize);
        let mut pc = (self.pc as usize + 1) & (FLASH_WORDS - 1);
        // The two register fields every arithmetic form splits into:
        // `d` = bits `[8:4]` (Rd, or Rr for the ST/OUT directions),
        // `r` = bits `[3:0]` | bit 9.
        let d = ((op >> 4) & 0x1F) as usize;
        let r = ((op & 0xF) | ((op >> 5) & 0x10)) as usize;
        // The immediate half of the LDI family: K = bits [7:4],[3:0] around
        // the register field.
        let k8 = ((op >> 4) & 0xF0 | (op & 0x0F)) as u8;
        let dd = ((op >> 4) & 0x0F) as usize + 16;
        // A 6-bit I/O register address embedded in IN/OUT.
        let io = (((op >> 5) & 0x30) | (op & 0x0F)) as usize + IO_BASE;
        // A 5-bit I/O address plus bit number in the SB*/CB*/BIT* group.
        let io5 = ((op >> 3) & 0x1F) as usize + IO_BASE;
        let bit = (op & 7) as u8;
        // A 12-bit signed word offset (RJMP/RCALL/BR*.
        let k12 = ((op as i16) << 4 >> 4) as i32;
        let k7 = ((op >> 3) & 0x3F) as i32 - if op & 0x200 != 0 { 64 } else { 0 };
        // Displacement vs. auto-increment split of the 10q0 qq.. family:
        // oo = 1 post-increment, 2 pre-decrement.
        let mode = op & 3;

        let cycles = if (op & 0xfc00) == 0x1c00 {
            /* ADC  0001 11rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            self.alu_add(d, a, b, u8::from(self.flag(F_C)));
            1
        } else if (op & 0xfc00) == 0x0c00 {
            /* ADD  0000 11rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            self.alu_add(d, a, b, 0);
            1
        } else if (op & 0xff00) == 0x9600 {
            /* ADIW  1001 0110 KKdd KKKK */
            let lo = 2 * ((op >> 4) & 0x3) as usize + 24;
            let a = self.reg16(lo);
            let k = (op >> 2) & 0x30 | (op & 0x0F);
            let res = a.wrapping_add(k);
            self.set_reg16(lo, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & (F_T | F_I | F_H))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x8000 != 0 { F_N } else { 0 }
                | if !a & res & 0x8000 != 0 { F_V } else { 0 }
                | if !res & a & 0x8000 != 0 { F_C } else { 0 };
            self.fix_s();
            2
        } else if (op & 0xfc00) == 0x2000 {
            /* AND  0010 00rd dddd rrrr */
            let res = self.reg(d) & self.reg(r);
            self.set_reg(d, res);
            self.flags_logic(res);
            self.data[SREG] &= !F_C;
            1
        } else if (op & 0xf000) == 0x7000 {
            /* ANDI 0111 KKKK dddd KKKK */
            let res = self.reg(dd) & k8;
            self.set_reg(dd, res);
            self.flags_logic(res);
            self.data[SREG] &= !F_C;
            1
        } else if (op & 0xfe0f) == 0x9405 {
            /* ASR  1001 010d dddd 0101 */
            let a = self.reg(d);
            let res = (a >> 1) | (a & 0x80);
            self.set_reg(d, res);
            self.flags_shift(res, a & 1);
            1
        } else if (op & 0xff8f) == 0x9488 {
            /* BCLR 1001 0100 1sss 1000 */
            self.data[SREG] &= !(1u8 << ((op >> 4) & 7));
            1
        } else if (op & 0xfe08) == 0xf800 {
            /* BLD  1111 100d dddd 0bbb */
            let t = (self.data[SREG] >> 6) & 1;
            let v = (self.reg(d) & !(1u8 << bit)) | (t << bit);
            self.set_reg(d, v);
            1
        } else if (op & 0xfc00) == 0xf400 {
            /* BRBC 1111 01kk kkkk ksss */
            let set = self.flag(1 << (op & 7));
            if set {
                1
            } else {
                pc = (pc as i32 + k7) as usize & (FLASH_WORDS - 1);
                2
            }
        } else if (op & 0xfc00) == 0xf000 {
            /* BRBS 1111 00kk kkkk ksss */
            let set = self.flag(1 << (op & 7));
            if set {
                pc = (pc as i32 + k7) as usize & (FLASH_WORDS - 1);
                2
            } else {
                1
            }
        } else if (op & 0xff8f) == 0x9408 {
            /* BSET 1001 0100 0sss 1000 */
            self.data[SREG] |= 1u8 << ((op >> 4) & 7);
            1
        } else if (op & 0xfe08) == 0xfa00 {
            /* BST  1111 101d dddd 0bbb */
            let t = (self.reg(d) >> bit) & 1;
            self.data[SREG] = (self.data[SREG] & !F_T) | (t << 6);
            1
        } else if (op & 0xfe0f) == 0x940f {
            /* ROL  1001 010d dddd 1111 — must be matched before CALL: its
               low bits are a subset of CALL's `...111k` shape, and avr-gcc
               never emits a CALL whose k15/k16 bits would mimic ROL (the
               addresses do not exist on a 328P). */
            let a = self.reg(d);
            let c_in = u8::from(self.flag(F_C));
            let res = (a << 1) | c_in;
            self.set_reg(d, res);
            self.flags_shift(res, a >> 7);
            1
        } else if (op & 0xfe0e) == 0x940e {
            /* CALL k, 2 words: 1001 010k kkkk 111k */
            let word1 = self.fetch_word(pc);
            let k = (word1 as u32) | ((op as u32 & 1) << 16) | ((op as u32 & 0x1F0) << 13);
            self.push16((pc + 1) as u16);
            pc = k as usize & (FLASH_WORDS - 1);
            4
        } else if (op & 0xff00) == 0x9800 {
            /* CBI  1001 1000 AAAA Abbb */
            let v = self.load(io5) & !(1u8 << bit);
            self.write_data(io5, v);
            1
        } else if (op & 0xfe0f) == 0x9400 {
            /* COM  1001 010d dddd 0000 */
            let res = !self.reg(d);
            self.set_reg(d, res);
            self.flags_logic(res);
            self.data[SREG] |= F_C;
            1
        } else if (op & 0xfc00) == 0x1400 {
            /* CP   0001 01rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            self.alu_sub(None, a, b, 0, false);
            1
        } else if (op & 0xfc00) == 0x0400 {
            /* CPC  0000 01rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            let c = u8::from(self.flag(F_C));
            self.alu_sub(None, a, b, c, true);
            1
        } else if (op & 0xf000) == 0x3000 {
            /* CPI  0011 KKKK dddd KKKK */
            let (a, b) = (self.reg(dd), k8);
            self.alu_sub(None, a, b, 0, false);
            1
        } else if (op & 0xfc00) == 0x1000 {
            /* CPSE 0001 00rd dddd rrrr */
            if self.reg(d) == self.reg(r) {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if (op & 0xfe0f) == 0x940a {
            /* DEC  1001 010d dddd 1010 */
            let a = self.reg(d);
            let res = a.wrapping_sub(1);
            self.set_reg(d, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & (F_C | F_T | F_I))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x80 != 0 { F_N } else { 0 }
                | if a == 0x80 { F_V } else { 0 };
            self.fix_s();
            1
        } else if op == 0x9519 {
            /* EICALL 1001 0101 0001 1001 (reserved on the 328P, decoded anyway) */
            self.push16(pc as u16);
            let eind = self.load(0x5C) as u32;
            pc = ((eind << 16) | self.reg16(30) as u32) as usize & (FLASH_WORDS - 1);
            4
        } else if op == 0x9419 {
            /* EIJMP */
            let eind = self.load(0x5C) as u32;
            pc = ((eind << 16) | self.reg16(30) as u32) as usize & (FLASH_WORDS - 1);
            2
        } else if op == 0x95d8 || matches!(op & 0xfe0f, 0x9006 | 0x9007) {
            /* ELPM Rd, (Z) / (Z+)  1001 0101 1101 1000 / 1001 000d dddd 011o */
            let rampz = self.load(0x5B) as usize;
            let z = (rampz << 16) | self.reg16(30) as usize;
            let v = self.flash_byte(z);
            let dst = if op == 0x95d8 { 0 } else { d };
            self.set_reg(dst, v);
            if op & 1 != 0 {
                let z16 = (z as u16).wrapping_add(1);
                self.set_reg16(30, z16);
                if z16 == 0 {
                    self.write_data(0x5B, (rampz.wrapping_add(1)) as u8);
                }
            }
            3
        } else if (op & 0xfc00) == 0x2400 {
            /* EOR  0010 01rd dddd rrrr */
            let res = self.reg(d) ^ self.reg(r);
            self.set_reg(d, res);
            self.flags_logic(res);
            self.data[SREG] &= !F_C;
            1
        } else if (op & 0xff88) == 0x0308 {
            /* FMUL 0000 0011 0ddd 1rrr */
            let a = self.reg(16 + ((op >> 4) & 7) as usize);
            let b = self.reg(16 + (op & 7) as usize);
            let prod = u32::from(a) * u32::from(b);
            let res = ((prod << 1) & 0xFFFF) as u16;
            self.set_reg16(0, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if res == 0 { F_Z } else { 0 }
                | if prod & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if (op & 0xff88) == 0x0380 {
            /* FMULS */
            let a = self.reg(16 + ((op >> 4) & 7) as usize) as i8 as i32;
            let b = self.reg(16 + (op & 7) as usize) as i8 as i32;
            let prod = a * b;
            self.set_reg16(0, (prod << 1) as u16);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if prod << 1 & 0xFFFF == 0 { F_Z } else { 0 }
                | if prod & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if (op & 0xff88) == 0x0388 {
            /* FMULSU */
            let a = self.reg(16 + ((op >> 4) & 7) as usize) as i8 as i32;
            let b = self.reg(16 + (op & 7) as usize) as i32;
            let prod = a * b;
            self.set_reg16(0, (prod << 1) as u16);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if prod << 1 & 0xFFFF == 0 { F_Z } else { 0 }
                | if prod & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if op == 0x9509 {
            /* ICALL 1001 0101 0000 1001 */
            self.push16(pc as u16);
            pc = self.reg16(30) as usize;
            4
        } else if op == 0x9409 {
            /* IJMP 1001 0100 0000 1001 */
            pc = self.reg16(30) as usize;
            2
        } else if (op & 0xf800) == 0xb000 {
            /* IN   1011 0AAd dddd AAAA */
            let v = self.load(io);
            self.set_reg(d, v);
            1
        } else if (op & 0xfe0f) == 0x9403 {
            /* INC  1001 010d dddd 0011 (carry untouched) */
            let a = self.reg(d);
            let res = a.wrapping_add(1);
            self.set_reg(d, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & (F_C | F_T | F_I))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x80 != 0 { F_N } else { 0 }
                | if a == 0x7F { F_V } else { 0 };
            self.fix_s();
            1
        } else if (op & 0xfe0e) == 0x940c {
            /* JMP k, 3 words: 1001 010k kkkk 110k */
            let word1 = self.fetch_word(pc);
            let k = (word1 as u32) | ((op as u32 & 1) << 16) | ((op as u32 & 0x1F0) << 13);
            pc = k as usize & (FLASH_WORDS - 1);
            3
        } else if matches!(op & 0xfe0f, 0x9204..=0x9207) {
            /* XCH / LAS / LAC / LAT (atomic read-modify-write at Z; a single
               core cannot interleave, so plain RMW implements them exactly) */
            let z = self.reg16(30) as usize;
            let v = self.load(z);
            let rr = self.reg(d);
            let wrote = match op & 0xfe0f {
                0x9204 => rr,          // XCH
                0x9205 => v | rr,      // LAS
                0x9206 => v & !rr,     // LAC
                _ => v ^ rr,           // LAT
            };
            self.write_data(z, wrote);
            self.set_reg(d, v);
            2
        } else if (op & 0xf000) == 0xe000 {
            /* LDI  1110 KKKK dddd KKKK */
            self.set_reg(dd, k8);
            1
        } else if (op & 0xfe0f) == 0x9000 {
            /* LDS Rd, k  1001 000d dddd 0000 + address word */
            let addr = self.fetch_word(pc) as usize;
            pc = (pc + 1) & (FLASH_WORDS - 1);
            let v = self.load(addr);
            self.set_reg(d, v);
            2
        } else if matches!(op & 0xfe0f, 0x900C..=0x900E) {
            /* LD Rd, X / X+ / -X */
            let x = self.reg16(26) as usize;
            let (addr, nx) = match mode {
                1 => (x, x + 1),
                2 => (x.wrapping_sub(1), x.wrapping_sub(1)),
                _ => (x, x),
            };
            let v = self.load(addr);
            self.set_reg(d, v);
            if mode != 0 {
                self.set_reg16(26, nx as u16);
            }
            2
        } else if matches!(op & 0xfe0f, 0x8008 | 0x9009 | 0x900a) {
            /* LD Rd, Y / Y+ / -Y */
            let y = self.reg16(28) as usize;
            let (addr, ny) = match mode {
                1 => (y, y + 1),
                2 => (y.wrapping_sub(1), y.wrapping_sub(1)),
                _ => (y, y),
            };
            let v = self.load(addr);
            self.set_reg(d, v);
            if op & 0xfe0f != 0x8008 {
                self.set_reg16(28, ny as u16);
            }
            2
        } else if (op & 0xd208) == 0x8008 && Self::ld_disp(op) != 0 {
            /* LDD Rd, Y+q */
            let y = self.reg16(28) as usize;
            let v = self.load(y + Self::ld_disp(op));
            self.set_reg(d, v);
            2
        } else if (op & 0xfe0f) == 0x8000 {
            /* LD Rd, Z */
            let z = self.reg16(30) as usize;
            let v = self.load(z);
            self.set_reg(d, v);
            2
        } else if matches!(op & 0xfe0f, 0x9001 | 0x9002) {
            /* LD Rd, Z+ / -Z */
            let z = self.reg16(30) as usize;
            let (addr, nz) = if mode == 1 {
                (z, z + 1)
            } else {
                (z.wrapping_sub(1), z.wrapping_sub(1))
            };
            let v = self.load(addr);
            self.set_reg(d, v);
            self.set_reg16(30, nz as u16);
            2
        } else if (op & 0xd208) == 0x8000 && Self::ld_disp(op) != 0 {
            /* LDD Rd, Z+q */
            let z = self.reg16(30) as usize;
            let v = self.load(z + Self::ld_disp(op));
            self.set_reg(d, v);
            2
        } else if matches!(op & 0xfe0f, 0x9004 | 0x9005) || op == 0x95c8 {
            /* LPM Rd, (Z) / (Z+), and the classic `lpm` (into r0, no +) */
            let z = self.reg16(30) as usize;
            let v = self.flash_byte(z);
            if op == 0x95c8 {
                self.set_reg(0, v);
            } else {
                self.set_reg(d, v);
                if op & 1 != 0 {
                    self.set_reg16(30, (z as u16).wrapping_add(1));
                }
            }
            3
        } else if (op & 0xfe0f) == 0x9406 {
            /* LSR  1001 010d dddd 0110 */
            let a = self.reg(d);
            let res = a >> 1;
            self.set_reg(d, res);
            self.flags_shift(res, a & 1);
            1
        } else if (op & 0xfc00) == 0x2c00 {
            /* MOV  0010 11rd dddd rrrr */
            let v = self.reg(r);
            self.set_reg(d, v);
            1
        } else if (op & 0xff00) == 0x0100 {
            /* MOVW 0000 0001 dddd rrrr */
            let v = self.reg16(2 * (op & 0xF) as usize);
            self.set_reg16(2 * ((op >> 4) & 0xF) as usize, v);
            1
        } else if (op & 0xfc00) == 0x9c00 {
            /* MUL  1001 11rd dddd rrrr */
            let prod = self.reg(d) as u16 * self.reg(r) as u16;
            self.set_reg16(0, prod);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if prod == 0 { F_Z } else { 0 }
                | if prod & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if (op & 0xff00) == 0x0200 {
            /* MULS 0000 0010 dddd rrrr */
            let a = self.reg(16 + ((op >> 4) & 0xF) as usize) as i8 as i16;
            let b = self.reg(16 + (op & 0xF) as usize) as i8 as i16;
            let res = (a * b) as u16;
            self.set_reg16(0, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if (op & 0xff88) == 0x0300 {
            /* MULSU 0000 0011 0ddd 0rrr */
            let a = self.reg(16 + ((op >> 4) & 7) as usize) as i8 as i16;
            let b = self.reg(16 + (op & 7) as usize) as i16;
            let res = (a * b) as u16;
            self.set_reg16(0, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if (op & 0xfe0f) == 0x9401 {
            /* NEG  1001 010d dddd 0001 */
            let a = self.reg(d);
            let res = 0u8.wrapping_sub(a);
            self.set_reg(d, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & (F_T | F_I))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x80 != 0 { F_N } else { 0 }
                | if res == 0x80 { F_V } else { 0 }
                | if res != 0 { F_C } else { 0 }
                | if ((res >> 3) | (a >> 3)) & 1 != 0 { F_H } else { 0 };
            self.fix_s();
            2
        } else if op == 0x0000 {
            /* NOP */
            1
        } else if (op & 0xfc00) == 0x2800 {
            /* OR   0010 10rd dddd rrrr */
            let res = self.reg(d) | self.reg(r);
            self.set_reg(d, res);
            self.flags_logic(res);
            self.data[SREG] &= !F_C;
            1
        } else if (op & 0xf000) == 0x6000 {
            /* ORI / SBR  0110 KKKK dddd KKKK */
            let res = self.reg(dd) | k8;
            self.set_reg(dd, res);
            self.flags_logic(res);
            self.data[SREG] &= !F_C;
            1
        } else if (op & 0xf800) == 0xb800 {
            /* OUT  1011 1AAr rrrr AAAA — the source is the bits-[8:4] field */
            let v = self.reg(d);
            self.write_data(io, v);
            1
        } else if (op & 0xfe0f) == 0x900f {
            /* POP  1001 000d dddd 1111 */
            let sp = self.sp() + 1;
            self.set_sp(sp);
            let v = self.load(sp);
            self.set_reg(d, v);
            2
        } else if (op & 0xfe0f) == 0x920f {
            /* PUSH 1001 001d dddd 1111 */
            let sp = self.sp();
            let v = self.reg(d);
            self.write_data(sp, v);
            self.set_sp(sp.wrapping_sub(1));
            2
        } else if (op & 0xf000) == 0xd000 {
            /* RCALL k  1101 kkkk kkkk kkkk */
            self.push16(pc as u16);
            pc = (pc as i32 + k12) as usize & (FLASH_WORDS - 1);
            4
        } else if op == 0x9508 || op == 0x9518 {
            /* RET / RETI */
            let sp = self.sp() + 2;
            self.set_sp(sp);
            pc = u16::from_le_bytes([self.load(sp), self.load(sp - 1)]) as usize;
            if op == 0x9518 {
                self.data[SREG] |= F_I;
            }
            4
        } else if (op & 0xf000) == 0xc000 {
            /* RJMP k  1100 kkkk kkkk kkkk */
            pc = (pc as i32 + k12) as usize & (FLASH_WORDS - 1);
            2
        } else if (op & 0xfe0f) == 0x9407 {
            /* ROR  1001 010d dddd 0111 */
            let a = self.reg(d);
            let c_in = u16::from(self.flag(F_C)) as u8;
            let res = (a >> 1) | (c_in << 7);
            self.set_reg(d, res);
            self.flags_shift(res, a & 1);
            1
        } else if (op & 0xfc00) == 0x0800 {
            /* SBC  0000 10rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            let c = u8::from(self.flag(F_C));
            self.alu_sub(Some(d), a, b, c, false);
            1
        } else if (op & 0xf000) == 0x4000 {
            /* SBCI 0100 KKKK dddd KKKK */
            let (a, b) = (self.reg(dd), k8);
            let c = u8::from(self.flag(F_C));
            self.alu_sub(Some(dd), a, b, c, false);
            1
        } else if (op & 0xff00) == 0x9a00 {
            /* SBI  1001 1010 AAAA Abbb */
            let v = self.load(io5) | (1u8 << bit);
            self.write_data(io5, v);
            1
        } else if (op & 0xff00) == 0x9900 {
            /* SBIC 1001 1001 AAAA Abbb */
            if self.load(io5) & (1 << bit) == 0 {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if (op & 0xff00) == 0x9b00 {
            /* SBIS 1001 1011 AAAA Abbb */
            if self.load(io5) & (1 << bit) != 0 {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if (op & 0xff00) == 0x9700 {
            /* SBIW 1001 0111 KKdd KKKK */
            let lo = 2 * ((op >> 4) & 0x3) as usize + 24;
            let a = self.reg16(lo);
            let k = (op >> 2) & 0x30 | (op & 0x0F);
            let res = a.wrapping_sub(k);
            self.set_reg16(lo, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & (F_T | F_I | F_H))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x8000 != 0 { F_N } else { 0 }
                | if a & !res & 0x8000 != 0 { F_V } else { 0 }
                | if k > a { F_C } else { 0 };
            self.fix_s();
            2
        } else if (op & 0xfe08) == 0xfc00 {
            /* SBRC 1111 110d dddd 0bbb */
            if self.reg(d) & (1 << bit) == 0 {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if (op & 0xfe08) == 0xfe00 {
            /* SBRS 1111 111d dddd 0bbb */
            if self.reg(d) & (1 << bit) != 0 {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if op == 0x9588 {
            /* SLEEP — no power states to model; it simply takes its cycle. */
            1
        } else if op == 0x95e8 || op == 0x95f8 {
            /* SPM — self-programming is not modelled; flash is read-only. */
            1
        } else if (op & 0xfe0f) == 0x9200 {
            /* STS k, Rr  1001 001d dddd 0000 + address word */
            let addr = self.fetch_word(pc) as usize;
            pc = (pc + 1) & (FLASH_WORDS - 1);
            let v = self.reg(d);
            self.write_data(addr, v);
            2
        } else if matches!(op & 0xfe0f, 0x920C..=0x920E) {
            /* ST X / X+ / -X, Rr (Rr is the bits-[8:4] field here) */
            let x = self.reg16(26) as usize;
            let (addr, nx) = match mode {
                1 => (x, x + 1),
                2 => (x.wrapping_sub(1), x.wrapping_sub(1)),
                _ => (x, x),
            };
            let v = self.reg(d);
            self.write_data(addr, v);
            if mode != 0 {
                self.set_reg16(26, nx as u16);
            }
            2
        } else if matches!(op & 0xfe0f, 0x8208 | 0x9209 | 0x920a) {
            /* ST Y / Y+ / -Y */
            let y = self.reg16(28) as usize;
            let (addr, ny) = match mode {
                1 => (y, y + 1),
                2 => (y.wrapping_sub(1), y.wrapping_sub(1)),
                _ => (y, y),
            };
            let v = self.reg(d);
            self.write_data(addr, v);
            if op & 0xfe0f != 0x8208 {
                self.set_reg16(28, ny as u16);
            }
            2
        } else if (op & 0xd208) == 0x8208 && Self::ld_disp(op) != 0 {
            /* STD Y+q */
            let y = self.reg16(28) as usize;
            let v = self.reg(d);
            self.write_data(y + Self::ld_disp(op), v);
            2
        } else if (op & 0xfe0f) == 0x8200 || matches!(op & 0xfe0f, 0x9201 | 0x9202) {
            /* ST Z / Z+ / -Z */
            let z = self.reg16(30) as usize;
            let (addr, nz) = match mode {
                1 => (z, z + 1),
                2 => (z.wrapping_sub(1), z.wrapping_sub(1)),
                _ => (z, z),
            };
            let v = self.reg(d);
            self.write_data(addr, v);
            if op & 0xfe0f != 0x8200 {
                self.set_reg16(30, nz as u16);
            }
            2
        } else if (op & 0xd208) == 0x8200 && Self::ld_disp(op) != 0 {
            /* STD Z+q */
            let z = self.reg16(30) as usize;
            let v = self.reg(d);
            self.write_data(z + Self::ld_disp(op), v);
            2
        } else if (op & 0xfc00) == 0x1800 {
            /* SUB  0001 10rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            self.alu_sub(Some(d), a, b, 0, false);
            1
        } else if (op & 0xf000) == 0x5000 {
            /* SUBI 0101 KKKK dddd KKKK */
            let (a, b) = (self.reg(dd), k8);
            self.alu_sub(Some(dd), a, b, 0, false);
            1
        } else if (op & 0xfe0f) == 0x9402 {
            /* SWAP 1001 010d dddd 0010 */
            let a = self.reg(d);
            self.set_reg(d, a.rotate_left(4));
            1
        } else if op == 0x95a8 {
            /* WDR — no watchdog model yet; the cycle still passes. */
            1
        } else {
            /* Undefined on the ATmega328P (including erased flash 0xFFFF):
               the hardware executes it as a nop. */
            1
        };

        self.pc = pc as u16;
        self.cycles += cycles as u64;
        self.tick_peripherals();
        cycles
    }

    // ---- run loop -----------------------------------------------------------

    /// Execute instructions until `budget` cycles have passed, servicing a
    /// pending interrupt (four cycles: push, clear `I`, vector fetch) before
    /// each instruction whenever the global enable is set. Returns the cycles
    /// actually consumed, which can exceed the budget by one instruction.
    ///
    /// A caller emulating the RESET line simply stops calling this while the
    /// pin is low.
    pub fn run(&mut self, budget: u64) -> u64 {
        let mut used = 0u64;
        while used < budget {
            if self.flag(F_I) {
                if let Some(vector) = self.interrupt_vector() {
                    self.clear_irq_source(vector);
                    self.push16(self.pc);
                    self.data[SREG] &= !F_I;
                    self.pc = (vector as u16).wrapping_mul(VECTOR_STRIDE_WORDS);
                    used += 4;
                    continue;
                }
            }
            used += u64::from(self.step());
        }
        used
    }

    /// The pending interrupt with the highest priority, which on the AVR is
    /// simply the lowest vector number. Peripheral sources are level-based —
    /// a timer's flag stays set until something clears it — so this re-reads
    /// the flags rather than latching anything.
    fn interrupt_vector(&self) -> Option<u32> {
        (1..=N_VECTORS).find(|&v| self.pending & (1 << v) != 0 || self.peripheral_irq(v))
    }

    /// Is the peripheral watching vector `v` asserting (flag set and
    /// enabled)? Peripherals are level-based: a flag stays set until
    /// something clears it, so this re-reads the registers instead of
    /// latching anything.
    fn peripheral_irq(&self, v: u32) -> bool {
        self.timer_irq(v)
            || self.adc_irq(v)
            || self.ext_irq(v)
            || self.pcint_irq(v)
            || self.ee_ready_irq(v)
            || self.usart_irq(v)
            || self.spi_irq(v)
            || self.twi_irq(v)
    }

    /// The TWI's completion line: `TWINT` tells the sketch the bus is ready
    /// for its next command, and `TWIE` decides whether that is an interrupt.
    fn twi_irq(&self, v: u32) -> bool {
        let c = self.read_data(TWCR);
        v == VEC_TWI && c & TWINT != 0 && c & TWIE != 0
    }

    /// The SPI's completion line is a plain flag plus its enable bit; the
    /// sketch clears `SPIF` by reading the status and data registers.
    fn spi_irq(&self, v: u32) -> bool {
        v == VEC_SPI_STC
            && self.read_data(SPSR) & SPIF != 0
            && self.read_data(SPCR) & SPIE != 0
    }

    /// The USART's three lines. Receive-complete and data-register-empty are
    /// levels the sketch resolves by reading or writing `UDR0`; transmit
    /// complete is a flag.
    fn usart_irq(&self, v: u32) -> bool {
        let a = self.read_data(UCSR0A);
        let b = self.read_data(UCSR0B);
        match v {
            VEC_USART_RX => a & RXC0 != 0 && b & RXCIE0 != 0,
            VEC_USART_UDRE => a & UDRE0 != 0 && b & UDRIE0 != 0,
            VEC_USART_TX => a & TXC0 != 0 && b & TXCIE0 != 0,
            _ => false,
        }
    }

    /// The EEPROM-ready interrupt is a level, not a flag: it asks for service
    /// whenever the EEPROM is idle and the interrupt is enabled, exactly as
    /// the datasheet describes it ("the interrupt will trigger as long as the
    /// interrupt condition is present").
    fn ee_ready_irq(&self, v: u32) -> bool {
        v == VEC_EE_READY
            && self.read_data(EECR) & EERIE != 0
            && self.read_data(EECR) & EEPE == 0
    }

    /// The two external-interrupt lines. An edge-triggered request is a flag
    /// plus its enable bit; a low-level request (`ISCn` = 0) is the pin being
    /// low, which stays asserted until the ISR changes the pin.
    fn ext_irq(&self, v: u32) -> bool {
        let Some(index) = int_index(v) else {
            return false;
        };
        if self.read_data(EIMSK) & (1 << index) == 0 {
            return false;
        }
        if (self.read_data(EICRA) >> (2 * index)) & 3 == 0 {
            self.read_data(DATA_PIN[2]) & (1 << (2 + index)) == 0
        } else {
            self.read_data(EIFR) & (1 << index) != 0
        }
    }

    /// A pin-change group requests service when any enabled pin has moved
    /// since the flag was last cleared.
    fn pcint_irq(&self, v: u32) -> bool {
        let Some(group) = pcint_group(v) else {
            return false;
        };
        self.read_data(PCIFR) & (1 << group) != 0 && self.read_data(PCICR) & (1 << group) != 0
    }

    /// Is the timer line watching vector `v` asserting (flag set and enabled)?
    fn timer_irq(&self, v: u32) -> bool {
        let Some((tifr, timsk, mask)) = timer_irq_flag(v) else {
            return false;
        };
        self.read_data(tifr) & mask != 0 && self.read_data(timsk) & mask != 0
    }

    /// The ADC requests service when its conversion-complete flag is set and
    /// the firmware enabled the interrupt.
    fn adc_irq(&self, v: u32) -> bool {
        v == VEC_ADC && {
            let sra = self.read_data(ADCSRA);
            sra & ADIF != 0 && sra & ADIE != 0
        }
    }

    /// Entering a peripheral vector clears the flag that raised it, as the
    /// hardware does; an externally raised line comes out of the mask.
    fn clear_irq_source(&mut self, v: u32) {
        if let Some((tifr, _, mask)) = timer_irq_flag(v) {
            self.write_data(tifr, mask);
        }
        // ADIF is write-one-to-clear; entering the vector clears it for us.
        if v == VEC_ADC {
            self.data[ADCSRA] &= !ADIF;
        }
        // Edge-triggered external interrupts and pin-change groups work the
        // same way. A low-level external request is not a flag: it survives.
        if let Some(index) = int_index(v) {
            self.data[EIFR] &= !(1 << index);
        }
        if let Some(group) = pcint_group(v) {
            self.data[PCIFR] &= !(1 << group);
        }
        // The transmit-complete flag; RX and UDRE are levels the ISR itself
        // resolves by reading or writing the data register.
        if v == VEC_USART_TX {
            self.data[UCSR0A] &= !TXC0;
        }
        if v == VEC_SPI_STC {
            self.data[SPSR] &= !SPIF;
        }
        // Entering the TWI vector drops TWINT, by this file's convention for
        // every peripheral's flag. The chip is the odd one out here ("this
        // flag is not automatically cleared by hardware when executing the
        // interrupt routine", datasheet §22.9.6), but a sketch starts its next
        // command by writing TWINT anyway, so the ISR's own write is what
        // moves the interface on either way.
        if v == VEC_TWI {
            self.data[TWCR] &= !TWINT;
        }
        self.pending &= !(1u32 << v);
    }

    /// Advance every peripheral that runs off the CPU clock over the cycles
    /// the last instruction consumed.
    fn tick_peripherals(&mut self) {
        let now = self.cycles;
        tick8(&mut self.data, &mut self.t0, &TIMER0, now);
        tick16(&mut self.data, &mut self.t1, &TIMER1, now);
        tick8(&mut self.data, &mut self.t2, &TIMER2, now);
        self.tick_adc();
        self.tick_eeprom();
        self.tick_usart();
        self.tick_spi();
        self.tick_twi();
    }

    /// Finish an SPI transfer whose eight bit times have elapsed. The byte
    /// received is the byte sent: the model has no external slave, so the
    /// shift register's input is its own output — the MOSI-to-MISO jumper of
    /// a bench loopback, and the one wiring that makes a master's transfers
    /// observable. `SPDR` therefore already holds the received byte.
    fn tick_spi(&mut self) {
        let Some(done) = self.spi.done else {
            return;
        };
        if self.cycles < done {
            return;
        }
        self.spi.done = None;
        self.data[SPSR] |= SPIF;
    }

    /// Finish a TWI operation whose SCL periods have elapsed: report the
    /// status code the operation ended with, and raise `TWINT` to say the bus
    /// is ready for the next command.
    fn tick_twi(&mut self) {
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
                self.set_tw_status(status);
                self.data[TWCR] = (self.data[TWCR] & !TWSTA) | TWINT;
            }
            TwiOp::Stop => {
                self.twi.started = false;
                self.twi.address_next = false;
                self.twi.read_next = false;
                self.data[TWCR] &= !TWSTO;
                // "Note that TWINT is not set after a STOP condition has been
                // sent" (datasheet §22.9.6, TWSTO). The sketch waits for
                // TWSTO to clear instead — which is what the Arduino core's
                // `twi_stop` does — and raising TWINT here would make its
                // `TWIE`-armed interrupt re-enter on a status that is still
                // the one that asked for the STOP.
            }
            TwiOp::Send { address, read } => {
                let status = match (address, read) {
                    (true, false) => TW_MT_SLA_NACK,
                    (true, true) => TW_MR_SLA_NACK,
                    (false, false) => TW_MT_DATA_NACK,
                    (false, true) => TW_MR_DATA_NACK,
                };
                if address {
                    self.twi.address_next = false;
                    self.twi.read_next = read;
                }
                self.set_tw_status(status);
                self.data[TWCR] |= TWINT;
            }
            TwiOp::Recv => {
                // Nothing drives SDA, so the byte clocked in is all ones, and
                // the master's acknowledge has no slave to answer it: the
                // datasheet's master-receiver table only reaches the ACK code
                // after a slave acknowledged its address.
                self.data[TWDR] = TWDR_RELEASED;
                self.set_tw_status(TW_MR_DATA_NACK);
                self.data[TWCR] |= TWINT;
            }
        }
    }

    /// Finish a serial frame whose ten bit times have elapsed, hand the byte
    /// to the host, and move the next byte into the shift register.
    fn tick_usart(&mut self) {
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
        self.usart.tx_shift = None;
        self.shift_if_idle();
        if self.usart.tx_shift.is_none() {
            self.data[UCSR0A] |= TXC0; // nothing left shifting: idle
        }
    }

    /// Complete an EEPROM write whose erase+write time has elapsed.
    fn tick_eeprom(&mut self) {
        if self.cycles >= self.ee.eempe_until {
            self.ee.eempe_until = 0; // the EEMPE window has closed
        }
        if let Some(done) = self.ee.write_done {
            if self.cycles >= done {
                self.eeprom[self.ee.addr] = self.ee.value;
                self.ee.write_done = None;
                self.data[EECR] &= !EEPE;
            }
        }
    }

    /// Finish an ADC conversion whose thirteen ADC clocks have elapsed.
    fn tick_adc(&mut self) {
        let Some(start) = self.adc.conv_start else {
            return;
        };
        // ADPS selects the ADC clock: the datasheet's table is 2, 2, 4, 8,
        // 16, 32, 64, 128 for values 0..7. Thirteen clocks per conversion.
        let div = match self.read_data(ADCSRA) & ADPS_MASK {
            0 | 1 => 2,
            2 => 4,
            3 => 8,
            4 => 16,
            5 => 32,
            6 => 64,
            _ => 128,
        };
        if self.cycles.wrapping_sub(start) < ADC_CLOCKS * div {
            return;
        }
        // The datasheet's transfer function: Vin = (code + 0.5) / 1024 *
        // Vref, so code = floor(Vin / Vref * 1024), saturating at full
        // scale. An absent reference cannot convert anything.
        let code = if self.adc.vref < MIN_VREF {
            0
        } else {
            ((self.adc.sample / self.adc.vref) * 1024.0).clamp(0.0, 1023.0) as u16
        };
        if self.adc.adlar {
            self.data[ADCL] = (code << 6) as u8; // left adjusted: bits 9:2 in ADCH
            self.data[ADCH] = (code >> 2) as u8;
        } else {
            self.data[ADCL] = code as u8;
            self.data[ADCH] = (code >> 8) as u8;
        }
        self.data[ADCSRA] = (self.data[ADCSRA] & !ADSC) | ADIF;
        self.adc.conv_start = None;
    }

    /// The level a pin is actually driven to, port latch or timer compare
    /// output. A front-end uses this instead of reading `PORTx` so PWM shows
    /// up on the wire.
    pub fn pin_level(&self, port: usize, bit: u8) -> bool {
        match self.timer_pin_level(port, bit) {
            Some(level) => level,
            None => self.read_data(DATA_PORT[port]) & (1 << bit) != 0,
        }
    }

    /// The compare unit's level for a pin, when it reaches that pin at all: a
    /// timer only drives a pin that is an output and whose channel has a
    /// non-zero `COMnx` setting.
    fn timer_pin_level(&self, port: usize, bit: u8) -> Option<bool> {
        if self.read_data(DATA_DDR[port]) & (1 << bit) == 0 {
            return None;
        }
        let (com, level) = match (port, bit) {
            (2, 5) => (self.read_data(TIMER0.tccr_a) >> 4 & 3, self.t0.pin_b), // D5  OC0B
            (2, 6) => (self.read_data(TIMER0.tccr_a) >> 6 & 3, self.t0.pin_a), // D6  OC0A
            (0, 1) => (self.read_data(TIMER1.tccr_a) >> 6 & 3, self.t1.pin_a), // D9  OC1A
            (0, 2) => (self.read_data(TIMER1.tccr_a) >> 4 & 3, self.t1.pin_b), // D10 OC1B
            (0, 3) => (self.read_data(TIMER2.tccr_a) >> 6 & 3, self.t2.pin_a), // D11 OC2A
            (2, 3) => (self.read_data(TIMER2.tccr_a) >> 4 & 3, self.t2.pin_b), // D3  OC2B
            _ => return None,
        };
        if com == 0 {
            None
        } else {
            Some(level)
        }
    }
}

// ---------------------------------------------------------------------------
// Timer/counters (Timer0, Timer1, Timer2)
// ---------------------------------------------------------------------------

/// Highest vector number this core knows (SPM_READY on the 328P).
pub const N_VECTORS: u32 = 25;

/// Addresses and vectors of an 8-bit timer.
#[derive(Clone, Copy)]
struct TimerRegs8 {
    tccr_a: usize,
    tccr_b: usize,
    tcnt: usize,
    ocr_a: usize,
    ocr_b: usize,
    timsk: usize,
    tifr: usize,
}

const TIMER0: TimerRegs8 = TimerRegs8 {
    tccr_a: 0x44,
    tccr_b: 0x45,
    tcnt: 0x46,
    ocr_a: 0x47,
    ocr_b: 0x48,
    timsk: 0x6E,
    tifr: 0x35,
};

const TIMER2: TimerRegs8 = TimerRegs8 {
    tccr_a: 0xB0,
    tccr_b: 0xB1,
    tcnt: 0xB2,
    ocr_a: 0xB3,
    ocr_b: 0xB4,
    timsk: 0x70,
    tifr: 0x37,
};

/// Addresses and vectors of the 16-bit timer.
#[derive(Clone, Copy)]
struct TimerRegs16 {
    tccr_a: usize,
    tccr_b: usize,
    tcnt_l: usize,
    tcnt_h: usize,
    ocr_a_l: usize,
    ocr_a_h: usize,
    ocr_b_l: usize,
    ocr_b_h: usize,
    icr_l: usize,
    icr_h: usize,
    timsk: usize,
    tifr: usize,
}

const TIMER1: TimerRegs16 = TimerRegs16 {
    tccr_a: 0x80,
    tccr_b: 0x81,
    tcnt_l: 0x84,
    tcnt_h: 0x85,
    icr_l: 0x86,
    icr_h: 0x87,
    ocr_a_l: 0x88,
    ocr_a_h: 0x89,
    ocr_b_l: 0x8A,
    ocr_b_h: 0x8B,
    timsk: 0x6F,
    tifr: 0x36,
};

// TIFR/TIMSK bit positions, the same for all three timers.
const TIFR_TOV: u8 = 1 << 0;
const TIFR_OCF_A: u8 = 1 << 1;
const TIFR_OCF_B: u8 = 1 << 2;
const TIFR_ICF: u8 = 1 << 5;

/// `TCCR1B`'s capture-edge select: zero captures on a falling edge, one on a
/// rising edge. (Bit 7, `ICNC1`, enables the noise canceller; the model has
/// none to enable, and sampling coarse enough that it would not matter.)
const ICES1: u8 = 1 << 6;

/// Per-timer state that is not a plain SFR byte.
#[derive(Clone, Copy, Default)]
struct TimerState {
    /// Absolute CPU cycle of the last processed prescaler tick.
    last_tick: u64,
    /// Compare-output pin levels: OCnA and OCnB.
    pin_a: bool,
    pin_b: bool,
    /// Phase-correct counting direction.
    up: bool,
    /// High byte staged by a 16-bit register write, committed by the low byte.
    hi_temp: u8,
}

impl TimerState {
    /// Phase-correct PWM starts counting up.
    fn initial() -> Self {
        TimerState {
            up: true,
            ..TimerState::default()
        }
    }
}

/// Which timer flag (address, mask) an interrupt vector watches.
fn timer_irq_flag(v: u32) -> Option<(usize, usize, u8)> {
    Some(match v {
        VEC_TIMER2_COMPA => (TIMER2.tifr, TIMER2.timsk, TIFR_OCF_A),
        VEC_TIMER2_COMPB => (TIMER2.tifr, TIMER2.timsk, TIFR_OCF_B),
        VEC_TIMER2_OVF => (TIMER2.tifr, TIMER2.timsk, TIFR_TOV),
        VEC_TIMER1_COMPA => (TIMER1.tifr, TIMER1.timsk, TIFR_OCF_A),
        VEC_TIMER1_COMPB => (TIMER1.tifr, TIMER1.timsk, TIFR_OCF_B),
        VEC_TIMER1_OVF => (TIMER1.tifr, TIMER1.timsk, TIFR_TOV),
        VEC_TIMER1_CAPT => (TIMER1.tifr, TIMER1.timsk, TIFR_ICF),
        VEC_TIMER0_COMPA => (TIMER0.tifr, TIMER0.timsk, TIFR_OCF_A),
        VEC_TIMER0_COMPB => (TIMER0.tifr, TIMER0.timsk, TIFR_OCF_B),
        VEC_TIMER0_OVF => (TIMER0.tifr, TIMER0.timsk, TIFR_TOV),
        _ => return None,
    })
}

/// `CSn[2:0]` to a prescaler divisor; 0 means the timer is stopped.
fn prescaler(cs: u8) -> u64 {
    match cs & 7 {
        1 => 1,
        2 => 8,
        3 => 64,
        4 => 256,
        5 => 1024,
        // 6 and 7 clock from the T0/T1 pins, which the model does not sample:
        // treat them as stopped rather than inventing edges.
        _ => 0,
    }
}

fn rd16(data: &[u8; DATA_END], lo: usize) -> u16 {
    u16::from(data[lo]) | (u16::from(data[lo + 1]) << 8)
}

fn wr16(data: &mut [u8; DATA_END], lo: usize, v: u16) {
    data[lo] = v as u8;
    data[lo + 1] = (v >> 8) as u8;
}

/// The level a PWM compare unit puts on its pin at counter value `tcnt`:
/// non-inverting (2) is high below the match, inverting (3) at or above it.
/// 0 disconnects the pin and 1 (toggle) has no meaning in the PWM modes.
fn pwm_pin(com: u8, tcnt: u8, ocr: u8) -> Option<bool> {
    match com {
        2 => Some(tcnt < ocr),
        3 => Some(tcnt >= ocr),
        _ => None,
    }
}

/// One prescaled tick of an 8-bit timer: counter, flags and compare outputs.
fn tick8(data: &mut [u8; DATA_END], st: &mut TimerState, r: &TimerRegs8, now: u64) {
    let p = prescaler(data[r.tccr_b]);
    if p == 0 {
        st.last_tick = now;
        return;
    }
    let ticks = now / p - st.last_tick / p;
    st.last_tick += ticks * p;
    if ticks == 0 {
        return;
    }
    // A sketch that leaves a timer alone for a long stretch must not stall the
    // core; only the last period matters for the flags and the pin.
    let ticks = ticks.min(4096);

    let tccr_a = data[r.tccr_a];
    let com_a = (tccr_a >> 6) & 3;
    let com_b = (tccr_a >> 4) & 3;
    let wgm = (tccr_a & 3) | ((data[r.tccr_b] >> 1) & 4);
    let ocr_a = data[r.ocr_a];
    let ocr_b = data[r.ocr_b];
    let mut tcnt = data[r.tcnt];
    let mut tifr = data[r.tifr];

    for _ in 0..ticks {
        match wgm {
            // Normal: count to 0xFF and wrap; TOV at the wrap. (4 and 6 are
            // reserved on the 8-bit timers.)
            0 | 4 | 6 => {
                tcnt = tcnt.wrapping_add(1);
                if tcnt == 0 {
                    tifr |= TIFR_TOV;
                }
                if tcnt == ocr_a {
                    tifr |= TIFR_OCF_A;
                    match com_a {
                        1 => st.pin_a = !st.pin_a,
                        2 => st.pin_a = false,
                        3 => st.pin_a = true,
                        _ => {}
                    }
                }
                if tcnt == ocr_b {
                    tifr |= TIFR_OCF_B;
                    if com_b == 1 {
                        st.pin_b = !st.pin_b;
                    }
                }
            }
            // CTC: TOP = OCRnA; the match clears the counter, so the period is
            // OCRnA + 1 ticks (OCRnA = 0 gives one tick).
            2 => {
                if tcnt >= ocr_a {
                    tcnt = 0;
                    tifr |= TIFR_OCF_A;
                    if com_a == 1 {
                        st.pin_a = !st.pin_a;
                    }
                } else {
                    tcnt += 1;
                    if tcnt == ocr_b {
                        tifr |= TIFR_OCF_B;
                        if com_b == 1 {
                            st.pin_b = !st.pin_b;
                        }
                    }
                }
            }
            // Fast PWM: TOP = 0xFF (3) or OCRnA (7); TOV at BOTTOM. The pin
            // follows the counter rather than latching at events, so a TCNT
            // or OCR write mid-period cannot leave it inverted.
            3 | 7 => {
                let top = if wgm == 3 { 0xFF } else { ocr_a };
                if tcnt >= top {
                    tcnt = 0;
                    tifr |= TIFR_TOV;
                } else {
                    tcnt += 1;
                }
                if tcnt == ocr_a {
                    tifr |= TIFR_OCF_A;
                }
                if tcnt == ocr_b {
                    tifr |= TIFR_OCF_B;
                }
                if let Some(v) = pwm_pin(com_a, tcnt, ocr_a) {
                    st.pin_a = v;
                }
                if let Some(v) = pwm_pin(com_b, tcnt, ocr_b) {
                    st.pin_b = v;
                }
            }
            // Phase correct: up then down, TOP = 0xFF (1) or OCRnA (5); the
            // overflow flag is set at BOTTOM.
            _ => {
                let top = if wgm == 1 { 0xFF } else { ocr_a };
                if st.up {
                    if tcnt >= top {
                        st.up = false;
                        tcnt = tcnt.saturating_sub(1);
                    } else {
                        tcnt += 1;
                    }
                } else if tcnt == 0 {
                    st.up = true;
                    tcnt = 1;
                    tifr |= TIFR_TOV;
                } else {
                    tcnt -= 1;
                }
                if tcnt == ocr_a {
                    tifr |= TIFR_OCF_A;
                }
                if tcnt == ocr_b {
                    tifr |= TIFR_OCF_B;
                }
                if let Some(v) = pwm_pin(com_a, tcnt, ocr_a) {
                    st.pin_a = v;
                }
                if let Some(v) = pwm_pin(com_b, tcnt, ocr_b) {
                    st.pin_b = v;
                }
            }
        }
    }
    data[r.tcnt] = tcnt;
    data[r.tifr] = tifr;
}

/// One prescaled tick of the 16-bit timer.
fn tick16(data: &mut [u8; DATA_END], st: &mut TimerState, r: &TimerRegs16, now: u64) {
    let p = prescaler(data[r.tccr_b]);
    if p == 0 {
        st.last_tick = now;
        return;
    }
    let ticks = now / p - st.last_tick / p;
    st.last_tick += ticks * p;
    if ticks == 0 {
        return;
    }
    let ticks = ticks.min(4096);

    let tccr_a = data[r.tccr_a];
    let com_a = (tccr_a >> 6) & 3;
    let com_b = (tccr_a >> 4) & 3;
    // WGM13:12 live in TCCR1B bits 4 and 3.
    let wgm = (tccr_a & 3) | ((data[r.tccr_b] >> 1) & 0x0C);
    let ocr_a = rd16(data, r.ocr_a_l);
    let ocr_b = rd16(data, r.ocr_b_l);
    let icr = rd16(data, r.icr_l);
    let top: u16 = match wgm {
        1 | 5 => 0x00FF,
        2 | 6 => 0x01FF,
        3 | 7 => 0x03FF,
        4 | 9 | 11 | 15 => ocr_a,
        8 | 10 | 12 | 14 => icr,
        _ => 0xFFFF,
    };
    let phase = matches!(wgm, 1 | 2 | 3 | 8 | 9 | 10 | 11);
    let pwm = matches!(wgm, 1 | 2 | 3 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 14 | 15);
    let ctc = wgm == 4 || wgm == 12;
    let mut tcnt = rd16(data, r.tcnt_l);
    let mut tifr = data[r.tifr];

    for _ in 0..ticks {
        if phase {
            if st.up {
                if tcnt >= top {
                    st.up = false;
                    tcnt = tcnt.saturating_sub(1);
                } else {
                    tcnt += 1;
                }
            } else if tcnt == 0 {
                st.up = true;
                tcnt = 1;
                tifr |= TIFR_TOV;
            } else {
                tcnt -= 1;
            }
            if tcnt == ocr_a {
                tifr |= TIFR_OCF_A;
            }
            if tcnt == ocr_b {
                tifr |= TIFR_OCF_B;
            }
            if wgm == 12 && tcnt == icr {
                tifr |= TIFR_ICF;
            }
            if let Some(v) = pwm_pin(com_a, tcnt as u8, ocr_a as u8) {
                st.pin_a = v;
            }
            if let Some(v) = pwm_pin(com_b, tcnt as u8, ocr_b as u8) {
                st.pin_b = v;
            }
        } else if pwm {
            if tcnt >= top {
                tcnt = 0;
                tifr |= TIFR_TOV;
            } else {
                tcnt += 1;
            }
            if tcnt == ocr_a {
                tifr |= TIFR_OCF_A;
            }
            if tcnt == ocr_b {
                tifr |= TIFR_OCF_B;
            }
            if let Some(v) = pwm_pin(com_a, tcnt as u8, ocr_a as u8) {
                st.pin_a = v;
            }
            if let Some(v) = pwm_pin(com_b, tcnt as u8, ocr_b as u8) {
                st.pin_b = v;
            }
        } else if ctc {
            if tcnt >= top {
                tcnt = 0;
                if wgm == 12 {
                    tifr |= TIFR_ICF;
                }
            } else {
                tcnt += 1;
                if tcnt == ocr_a {
                    tifr |= TIFR_OCF_A;
                    if com_a == 1 {
                        st.pin_a = !st.pin_a;
                    }
                }
                if tcnt == ocr_b {
                    tifr |= TIFR_OCF_B;
                    if com_b == 1 {
                        st.pin_b = !st.pin_b;
                    }
                }
            }
        } else {
            tcnt = tcnt.wrapping_add(1);
            if tcnt == 0 {
                tifr |= TIFR_TOV;
            }
            if tcnt == ocr_a {
                tifr |= TIFR_OCF_A;
                match com_a {
                    1 => st.pin_a = !st.pin_a,
                    2 => st.pin_a = false,
                    3 => st.pin_a = true,
                    _ => {}
                }
            }
            if tcnt == ocr_b {
                tifr |= TIFR_OCF_B;
                if com_b == 1 {
                    st.pin_b = !st.pin_b;
                }
            }
        }
    }
    wr16(data, r.tcnt_l, tcnt);
    data[r.tifr] = tifr;
}

// ---------------------------------------------------------------------------
// USART0
// ---------------------------------------------------------------------------

/// USART registers, data addresses (ATmega328P).
pub const UCSR0A: usize = 0xC0;
pub const UCSR0B: usize = 0xC1;
pub const UCSR0C: usize = 0xC2;
pub const UBRR0L: usize = 0xC4;
pub const UBRR0H: usize = 0xC5;
pub const UDR0: usize = 0xC6;

/// `UCSR0A` bits.
const RXC0: u8 = 1 << 7;
const TXC0: u8 = 1 << 6;
const UDRE0: u8 = 1 << 5;
const U2X0: u8 = 1 << 1;
const MPCM0: u8 = 1 << 0;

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
struct UsartState {
    /// Byte in the data register, waiting for the shift register.
    tx_reg: Option<u8>,
    /// Byte being shifted out, with the cycle its frame ends.
    tx_shift: Option<(u8, u64)>,
    /// Cycles a frame takes, latched when the shift started.
    frame_cycles: u64,
    /// Bytes the sketch has printed, waiting for the host.
    out: Vec<u8>,
    /// Bytes the host has fed in, waiting for the sketch to read.
    rx: Vec<u8>,
}

// ---------------------------------------------------------------------------
// SPI (master)
// ---------------------------------------------------------------------------

/// SPI registers, data addresses (ATmega328P).
pub const SPCR: usize = 0x4C;
pub const SPSR: usize = 0x4D;
pub const SPDR: usize = 0x4E;

/// `SPCR` bits.
const SPR0: u8 = 1 << 0;
const SPR1: u8 = 1 << 1;
const MSTR: u8 = 1 << 4;
const SPE: u8 = 1 << 6;
const SPIE: u8 = 1 << 7;

/// `SPSR` bits.
const SPI2X: u8 = 1 << 0;
const WCOL: u8 = 1 << 6;
const SPIF: u8 = 1 << 7;

/// CPU cycles per SCK period, from the datasheet's divider table: `SPI2X`
/// halves whatever `SPR1:SPR0` selects (4, 16, 64, 128).
fn spi_clock_div(spcr: u8, spsr: u8) -> u64 {
    let base = match spcr & (SPR1 | SPR0) {
        0 => 4,
        SPR0 => 16,
        SPR1 => 64,
        _ => 128,
    };
    if spsr & SPI2X != 0 {
        base / 2
    } else {
        base
    }
}

/// The transfer in flight, and the state of the datasheet's flag-clearing
/// sequence (read `SPSR`, then access `SPDR`).
#[derive(Clone, Copy, Default)]
struct SpiState {
    /// Cycle the transfer in flight finishes at; the divider was latched when
    /// it started, so this is the whole of what it needs.
    done: Option<u64>,
    /// A program read `SPSR` and has not touched `SPDR` since.
    spsr_read: bool,
}

// ---------------------------------------------------------------------------
// TWI (master)
// ---------------------------------------------------------------------------
//
// A master-only two-wire interface, modelled the way the datasheet presents it
// to firmware: the sketch loads `TWDR` with an address byte or data and writes
// `TWINT` to run the command it wants in `TWCR`, and the hardware answers with
// a status code in `TWSR` and `TWINT` set when it is done. Neither arbitration
// nor `TWWC` is modelled — this is the only master, and a `TWDR` write here
// always lands — and `TWAR`/`TWAMR` are stored but never consulted, since
// there is no slave role for them to configure.
//
// **There is no slave on the bus, and the model does not invent one.** Every
// address byte put on the wire is answered with a NACK, which the chip reports
// as `TW_MT_SLA_NACK` (0x20) for a write and `TW_MR_SLA_NACK` (0x48) for a
// read; a data byte sent after that is NACKed as well (0x30), and a byte
// clocked in off a bus nobody drives reads as all ones (0xFF) with a NACK
// returned (0x58). That is exactly what firmware sees when the chip it wants
// is missing — the Arduino core's `Wire.endTransmission()` returns 2, "address
// send, NACK received" — and it is as far as a bus with no device can go: the
// statuses for an acknowledged address, acknowledged data and lost arbitration
// are unreachable here and are not defined.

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
const TWINT: u8 = 1 << 7;

/// `TWSR`: `TWPS1`/`TWPS0` are the sketch's prescaler; the five bits above
/// them are the status the hardware reports.
const TWPS_MASK: u8 = 0b11;
const TW_STATUS_MASK: u8 = 0b11111 << 3;

/// TWI status codes, named as the datasheet's tables and `util/twi.h` name
/// them (the Arduino library switches on exactly these).
const TW_START: u8 = 0x08; // START has been transmitted
const TW_REP_START: u8 = 0x10; // repeated START has been transmitted
const TW_MT_SLA_NACK: u8 = 0x20; // SLA+W transmitted, NACK received
const TW_MT_DATA_NACK: u8 = 0x30; // data byte transmitted, NACK received
const TW_MR_SLA_NACK: u8 = 0x48; // SLA+R transmitted, NACK received
const TW_MR_DATA_NACK: u8 = 0x58; // byte received, NACK returned
const TW_NO_INFO: u8 = 0xF8; // no operation to report: TWINT is clear (TWSR's reset value)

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
    Send { address: bool, read: bool },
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
struct TwiState {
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
}

// ---------------------------------------------------------------------------
// EEPROM
// ---------------------------------------------------------------------------

/// EEPROM registers, data addresses (ATmega328P).
pub const EECR: usize = 0x3F;
pub const EEDR: usize = 0x40;
pub const EEARL: usize = 0x41;
pub const EEARH: usize = 0x42;

/// 1 KiB of EEPROM on the 328P.
pub const EEPROM_SIZE: usize = 1024;

/// `EECR` bits.
const EERE: u8 = 1 << 0;
const EEPE: u8 = 1 << 1;
const EEMPE: u8 = 1 << 2;
const EERIE: u8 = 1 << 3;
const EEPM_MASK: u8 = 0b11 << 4;

/// `EEARH` carries the address bits above `EEARL`; the rest read zero.
const EEARH_MASK: u8 = 0x03;

/// `EEMPE` must be followed by `EEPE` within four CPU cycles.
const EEMPE_WINDOW: u64 = 4;

/// Write timing from the datasheet, in CPU cycles at 16 MHz: 3.4 ms for the
/// atomic erase-and-write mode, 1.8 ms for either half. This is real time,
/// not CPU time, so a sketch's `while (EECR & (1 << EEPE))` waits it out.
const EE_ERASE_WRITE_CYCLES: u64 = 54_400;
const EE_HALF_CYCLES: u64 = 28_800;

/// How long a write started with these `EEPM` bits takes.
fn ee_write_cycles(value: u8) -> u64 {
    match (value >> 4) & 3 {
        0 => EE_ERASE_WRITE_CYCLES, // erase and write, atomically
        _ => EE_HALF_CYCLES,        // erase only, or write only
    }
}

/// The write in flight and the `EEMPE` window.
#[derive(Clone, Copy, Default)]
struct EepromState {
    /// Cycle the `EEMPE` window closes at; zero when it is not open.
    eempe_until: u64,
    /// Cycle a running write finishes at.
    write_done: Option<u64>,
    /// Address and value latched when the write started.
    addr: usize,
    value: u8,
}

// ---------------------------------------------------------------------------
// External and pin-change interrupts
// ---------------------------------------------------------------------------

/// External-interrupt registers, data addresses (ATmega328P).
pub const EIFR: usize = 0x3C;
pub const EIMSK: usize = 0x3D;
pub const EICRA: usize = 0x69;

/// Pin-change interrupt registers: `PCIFR`/`PCICR` bits 0..2 are the three
/// groups, each with a mask register over its port's pins.
pub const PCIFR: usize = 0x3B;
pub const PCICR: usize = 0x68;
pub const PCMSK: [usize; 3] = [0x6B, 0x6C, 0x6D];

/// `EIFR`/`EIMSK` bit for each vector.
fn int_index(v: u32) -> Option<usize> {
    match v {
        VEC_INT0 => Some(0),
        VEC_INT1 => Some(1),
        _ => None,
    }
}

/// Which pin-change group (which port) a vector belongs to.
fn pcint_group(v: u32) -> Option<usize> {
    match v {
        VEC_PCINT0 => Some(0),
        VEC_PCINT1 => Some(1),
        VEC_PCINT2 => Some(2),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Analog-to-digital converter
// ---------------------------------------------------------------------------

/// ADC registers, data addresses (ATmega328P).
pub const ADCL: usize = 0x78;
pub const ADCH: usize = 0x79;
pub const ADCSRA: usize = 0x7A;
pub const ADMUX: usize = 0x7C;

/// `ADCSRA` bits.
const ADEN: u8 = 1 << 7;
const ADSC: u8 = 1 << 6;
const ADATE: u8 = 1 << 5;
const ADIF: u8 = 1 << 4;
const ADIE: u8 = 1 << 3;
const ADPS_MASK: u8 = 0x07;

/// `ADMUX` bits.
const REFS_MASK: u8 = 0xC0;
const ADLAR: u8 = 1 << 5;
const MUX_MASK: u8 = 0x0F;

/// One conversion takes thirteen ADC clocks; `ADPS` divides the CPU clock
/// down to the ADC clock. (The first conversion after ADEN takes 25, which
/// no sketch measures; the model always uses 13.)
const ADC_CLOCKS: u64 = 13;

/// Below this a reference is treated as unpowered: dividing by it would be
/// meaningless and a real converter would produce garbage.
const MIN_VREF: f64 = 0.05;

/// Default AVcc/AREF when no host has spoken: the board's logic level.
const DEFAULT_AVCC: f64 = 5.0;

/// The internal reference and bandgap channel, 1.1 V on the 328P.
const BANDGAP_V: f64 = 1.1;

/// The on-chip temperature sensor: the datasheet's nominal 1 mV/°C slope
/// against the 25 °C offset. The core has no thermal state to read, so it
/// always sits at room temperature, and the offsets are chip-specific anyway
/// — a firmware built by `analogRead`ing it should treat this as a sign of
/// life, not a thermometer.
const TEMP_SENSOR_V: f64 = 0.314;

/// The conversion in flight and the state the hardware latched at its start.
#[derive(Clone, Copy, Default)]
struct AdcState {
    /// CPU cycle the running conversion began, if one is in flight.
    conv_start: Option<u64>,
    /// Voltage held by the sample-and-hold.
    sample: f64,
    /// Reference selected at the start.
    vref: f64,
    /// Whether the result is left adjusted (`ADLAR`).
    adlar: bool,
}

// ---------------------------------------------------------------------------
// Intel HEX
// ---------------------------------------------------------------------------

/// A program image: `bytes` loaded so that byte `n` lands at flash byte
/// address `start + n`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HexImage {
    pub start: u32,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AvrError {
    /// A line does not start with `:`, or its length disagrees with the
    /// record body.
    BadRecord(usize),
    /// A non-hex digit inside a record.
    BadDigit(usize),
    /// A record whose checksum does not add up.
    BadChecksum(usize),
    /// A record type this loader does not know.
    UnsupportedType(usize, u8),
    /// Program data beyond the emulated flash.
    OutOfFlash(usize, u32),
}

impl fmt::Display for AvrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AvrError::BadRecord(l) => write!(f, "line {l}: malformed record"),
            AvrError::BadDigit(l) => write!(f, "line {l}: non-hex digit"),
            AvrError::BadChecksum(l) => write!(f, "line {l}: bad checksum"),
            AvrError::UnsupportedType(l, t) => {
                write!(f, "line {l}: unsupported record type {t:02X}")
            }
            AvrError::OutOfFlash(l, a) => {
                write!(f, "line {l}: address {a:#06x} is beyond the emulated flash")
            }
        }
    }
}

impl std::error::Error for AvrError {}

fn hex_val(c: u8) -> Option<u32> {
    match c {
        b'0'..=b'9' => Some((c - b'0') as u32),
        b'a'..=b'f' => Some((c - b'a' + 10) as u32),
        b'A'..=b'F' => Some((c - b'A' + 10) as u32),
        _ => None,
    }
}

fn hexn(s: &str) -> Option<u32> {
    let mut v = 0u32;
    for c in s.bytes() {
        v = v * 16 + hex_val(c)?;
    }
    Some(v)
}

fn hex2(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    Some(hex_val(b[0])? * 16 + hex_val(b[1])?)
}

/// Parse an Intel HEX file into one contiguous image.
///
/// Supports the record types the Arduino toolchain emits: `00` data, `01`
/// end-of-file, `02` extended segment address and `04` extended linear
/// address. Start-address records (`03`/`05`) are skipped: the reset vector
/// is fixed on the AVR, and avr-objcopy only emits them for bootloaders.
///
/// Gaps between records are filled with `0xFF`, the erased-flash level, so a
/// program image round-trips through [`b64_encode`] and [`load_image`]
/// unchanged.
pub fn parse_hex(text: &str) -> Result<HexImage, AvrError> {
    let mut mem: BTreeMap<u32, u8> = BTreeMap::new();
    let mut base: u32 = 0;
    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let body = match line.strip_prefix(':') {
            Some(b) => b,
            None => return Err(AvrError::BadRecord(line_no)),
        };
        if body.len() < 10 || body.len() % 2 != 0 {
            return Err(AvrError::BadRecord(line_no));
        }
        let count = hex2(&body[0..2]).ok_or(AvrError::BadDigit(line_no))? as usize;
        let addr = hexn(&body[2..6]).ok_or(AvrError::BadDigit(line_no))?;
        let rectype = hex2(&body[6..8]).ok_or(AvrError::BadDigit(line_no))? as u8;
        if body.len() != 10 + count * 2 {
            return Err(AvrError::BadRecord(line_no));
        }
        let mut sum: u32 = count as u32 + (addr & 0xFF) + (addr >> 8)
            + u32::from(rectype);
        let mut data = Vec::with_capacity(count);
        for i in 0..count {
            let v = hex2(&body[8 + i * 2..10 + i * 2]).ok_or(AvrError::BadDigit(line_no))?;
            sum += v;
            data.push(v as u8);
        }
        let check = hex2(&body[8 + count * 2..10 + count * 2]).ok_or(AvrError::BadDigit(line_no))?;
        if (sum + check) & 0xFF != 0 {
            return Err(AvrError::BadChecksum(line_no));
        }
        match rectype {
            0x00 => {
                let full = base + addr;
                for (i, b) in data.iter().enumerate() {
                    mem.insert(full + i as u32, *b);
                }
            }
            0x01 => break,
            0x02 => base = ((data[0] as u32) << 8 | data[1] as u32) << 4,
            0x04 => base = (data[0] as u32) << 24 | (data[1] as u32) << 16,
            0x03 | 0x05 => {}
            _ => return Err(AvrError::UnsupportedType(line_no, rectype)),
        }
    }
    let flash_bytes = (FLASH_WORDS * 2) as u32;
    let (start, end) = match (mem.keys().next(), mem.keys().next_back()) {
        (Some(&lo), Some(&hi)) => {
            if hi >= flash_bytes {
                return Err(AvrError::OutOfFlash(0, hi));
            }
            (lo, hi + 1)
        }
        // A file with no data records loads nothing; the empty image is a
        // legitimate state ("no firmware"), not an error.
        _ => return Ok(HexImage::default()),
    };
    let start = start & !1; // word-align: the AVR fetches words
    let mut bytes = vec![0xFFu8; (end - start) as usize];
    for (a, v) in &mem {
        bytes[(*a - start) as usize] = *v;
    }
    Ok(HexImage { start, bytes })
}

/// Copy an image into the core's flash ([`Avr::load_image`]).
pub fn load_image(avr: &mut Avr, image: &HexImage) {
    avr.load_image(image);
}

impl Avr {
    /// Copy a program image into flash, byte-aligned at `image.start`.
    pub fn load_image(&mut self, image: &HexImage) {
        for (i, b) in image.bytes.iter().enumerate() {
            let addr = image.start as usize + i;
            let word = addr >> 1;
            if word < FLASH_WORDS {
                let old = self.flash[word];
                self.flash[word] = if addr & 1 == 0 {
                    (old & 0xFF00) | u16::from(*b)
                } else {
                    (old & 0x00FF) | (u16::from(*b) << 8)
                };
            }
        }
    }

    /// Replace the whole flash with an image (erasing everything else), then
    /// reset the core so the new firmware runs from its reset vector. Used
    /// when firmware is loaded or swapped; the circuit file restore path goes
    /// through [`Avr::load_image`] on fresh zeroed-out flash instead.
    pub fn load_program(&mut self, image: &HexImage) {
        self.flash.iter_mut().for_each(|w| *w = 0xFFFF);
        self.load_image(image);
        self.reset_cpu();
    }
}

// ---------------------------------------------------------------------------
// base64 (the firmware carrier inside the circuit file)
// ---------------------------------------------------------------------------

/// The URL-safe alphabet (`-` and `_` in place of `+` and `/`).
///
/// The circuit-file tokenizer splits on `" +\t\n\r\f"` — the same
/// delimiter set Java's `StringTokenizer` used everywhere in the original —
/// and `+` is in that set. Standard base64 would therefore chop firmware
/// tokens apart at every `+`; the URL-safe variant cannot. `b64_decode`
/// accepts both alphabets.
const B64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64 (URL-safe alphabet) with `=` padding — a token that survives the
/// circuit-file tokenizer unchanged.
pub fn b64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        out.push(B64_CHARS[(n >> 18) as usize & 63] as char);
        out.push(B64_CHARS[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64_CHARS[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_CHARS[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Decode standard base64 (with or without padding); `None` on anything that
/// is not valid base64.
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return Some(vec![]);
    }
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'-' | b'+' => Some(62),
            b'_' | b'/' => Some(63),
            _ => None,
        }
    };
    let mut acc = 0u32;
    let mut bits = 0u32;
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3 + 3);
    for &c in bytes {
        if c == b'=' {
            break;
        }
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Assemble instruction words into flash from word 0, with the core reset.
    fn prog(words: &[u16]) -> Avr {
        let mut avr = Avr::new();
        avr.reset_cpu();
        for (i, w) in words.iter().enumerate() {
            avr.flash[i] = *w;
        }
        avr
    }

    // Instruction builders, straight from the datasheet layouts.

    /// `LDI Rd, K` — Rd in 16..=31.
    fn ldi(rd: u16, k: u16) -> u16 {
        0xE000 | ((k & 0xF0) << 4) | (((rd - 16) & 0xF) << 4) | (k & 0x0F)
    }
    /// `SUBI Rd, K`.
    fn subi(rd: u16, k: u16) -> u16 {
        0x5000 | ((k & 0xF0) << 4) | (((rd - 16) & 0xF) << 4) | (k & 0x0F)
    }
    /// Two-register forms with the `rd dddd rrrr` split.
    fn rr(op: u16, d: u16, r: u16) -> u16 {
        op | ((d & 0x1F) << 4) | (r & 0xF) | ((r & 0x10) << 5)
    }
    /// Single-register forms in the `1001 010d dddd ....` block.
    fn rd(op: u16, d: u16) -> u16 {
        op | ((d & 0x1F) << 4)
    }
    /// `BRBS s, +1` / `-1` (bit set branches); `BRBC` is the `f400` twin.
    fn brbs(flag: u16, k: i16) -> u16 {
        let k = k as u16 & 0x7F; // 7-bit signed word offset
        0xF000 | ((k & 0x3F) << 3) | ((k >> 5 & 1) << 9) | (flag & 7)
    }
    const Z_FLAG: u16 = 1;

    const ADD: u16 = 0x0C00;
    const ADC: u16 = 0x1C00;
    const CP: u16 = 0x1400;
    const CPC: u16 = 0x0400;
    const CPSE: u16 = 0x1000;
    const MOV: u16 = 0x2C00;
    const EOR: u16 = 0x2400;
    const OR: u16 = 0x2800;
    const INC: u16 = 0x9403;
    const DEC: u16 = 0x940A;
    const LSR: u16 = 0x9406;
    const ROR: u16 = 0x9407;
    const ROL: u16 = 0x940F;
    const COM: u16 = 0x9400;
    const NEG: u16 = 0x9401;
    const SWAP: u16 = 0x9402;
    const ASR: u16 = 0x9405;
    const SEI: u16 = 0x9478;
    const RET: u16 = 0x9508;
    const RETI: u16 = 0x9518;
    const LDS: u16 = 0x9000;
    const STS: u16 = 0x9200;
    const PUSH: u16 = 0x920F;
    const POP: u16 = 0x900F;

    #[test]
    fn reset_leaves_the_stack_at_the_top_of_sram() {
        let mut avr = Avr::new();
        avr.data[0x200] = 7;
        avr.reset_cpu();
        assert_eq!(avr.sp(), SP_RESET);
        assert_eq!(avr.pc, 0);
        assert_eq!(avr.cycles, 0);
        assert_eq!(avr.read_data(0x200), 0, "the data space clears too");
    }

    #[test]
    fn add_sets_carry_and_half_carry() {
        // 200 + 100 = 300: low byte 44, C = 1. Signed this is -56 + 100 =
        // +44: no overflow and no sign bit, so V = N = S = 0.
        let mut avr = prog(&[ldi(16, 200), ldi(17, 100), rr(ADD, 16, 17)]);
        avr.run(3);
        assert_eq!(avr.reg(16), 44);
        assert_eq!(avr.sreg() & (F_C | F_Z | F_N | F_V), F_C, "carry only");
        // 8 + 8: the carry out of bit 3 raises H.
        let mut avr = prog(&[ldi(16, 8), ldi(17, 8), rr(ADD, 16, 17)]);
        avr.run(3);
        assert_eq!(avr.reg(16), 16);
        assert!(avr.flag(F_H));
    }

    #[test]
    fn adc_chains_the_carry() {
        // 0xFF + 1 clears the result and sets carry; `ADC r16, r16` then
        // gives 0 + 0 + 1 = 1 with the carry spent.
        let mut avr = prog(&[ldi(16, 0xFF), ldi(17, 1), rr(ADD, 16, 17), rr(ADC, 16, 16)]);
        avr.run(3);
        assert!(avr.flag(F_C) && avr.flag(F_Z));
        avr.run(1);
        assert_eq!(avr.reg(16), 1);
        assert!(!avr.flag(F_C));
    }

    #[test]
    fn subi_borrow_sets_carry_not_overflow() {
        // 5 - 6 = -1: C = 1, N = 1, V = 0 (no signed overflow), Z = 0.
        let mut avr = prog(&[ldi(16, 5), subi(16, 6)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0xFF);
        assert_eq!(avr.sreg() & (F_C | F_Z | F_N | F_V), F_C | F_N);
    }

    #[test]
    fn inc_sets_v_at_the_signed_wrap() {
        // 0x7F + 1 = 0x80: V = 1, N = 1, S = 0. Carry must survive the INC.
        let mut avr = prog(&[ldi(17, 0), subi(17, 1), ldi(16, 0x7F), rd(INC, 16)]);
        avr.run(4);
        assert_eq!(avr.reg(16), 0x80);
        assert_eq!(avr.sreg() & (F_V | F_N | F_S), F_V | F_N);
        assert!(avr.flag(F_C), "INC leaves the carry alone");
    }

    #[test]
    fn dec_sets_v_when_the_operand_was_0x80() {
        let mut avr = prog(&[ldi(16, 0x80), rd(DEC, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0x7F);
        assert_eq!(avr.sreg() & (F_V | F_N | F_S), F_V | F_S, "V=1, N=0, S=1");
    }

    #[test]
    fn eor_sets_parity_overflow() {
        // 0xFF ^ 0x0F = 0xF0: N = 1, and V is the odd parity of the result —
        // four bits are set, so V = 0 and S = N.
        let mut avr = prog(&[ldi(16, 0xFF), ldi(17, 0x0F), rr(EOR, 16, 17)]);
        avr.run(3);
        assert_eq!(avr.reg(16), 0xF0);
        // 0xF0: N = 1, even parity -> V = 0, S = N^V = 1, C cleared.
        assert_eq!(avr.sreg() & (F_Z | F_N | F_V | F_C | F_S), F_N | F_S);
    }

    #[test]
    fn com_sets_carry() {
        // ~0xF0 = 0x0F: N = 0, C = 1.
        let mut avr = prog(&[ldi(16, 0xF0), rd(COM, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0x0F);
        assert!(avr.flag(F_C) && !avr.flag(F_N));
    }

    #[test]
    fn neg_flags_follow_the_datasheet() {
        // NEG 0x80 -> 0x80: the one value where V = 1; C = "result != 0".
        let mut avr = prog(&[ldi(16, 0x80), rd(NEG, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0x80);
        assert_eq!(avr.sreg() & (F_C | F_V | F_N), F_C | F_V | F_N);
        // NEG 0 -> 0: Z = 1, C = 0.
        let mut avr = prog(&[ldi(16, 0), rd(NEG, 16)]);
        avr.run(2);
        assert!(avr.flag(F_Z) && !avr.flag(F_C));
    }

    #[test]
    fn lsr_and_asr_push_bit_zero_into_the_carry() {
        // LSR 0x01: result 0, C = 1, Z = 1.
        let mut avr = prog(&[ldi(16, 1), rd(LSR, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0);
        assert!(avr.flag(F_C) && avr.flag(F_Z));
        // ASR 0x81: sign is kept -> 0xC0, C = 1.
        let mut avr = prog(&[ldi(16, 0x81), rd(ASR, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0xC0);
        assert!(avr.flag(F_C) && avr.flag(F_N));
    }

    #[test]
    fn ror_and_rol_thread_the_carry_through() {
        // LSR r17 = 0xFF -> 0x7F with C = 1; ROR r16 = 0x00 -> 0x80.
        let mut avr = prog(&[ldi(16, 0), ldi(17, 0xFF), rd(LSR, 17), rd(ROR, 16)]);
        avr.run(4);
        assert_eq!(avr.reg(16), 0x80);
        assert!(!avr.flag(F_C), "the outgoing bit of 0x00 is 0");
        assert!(avr.flag(F_N));
        // ROL 0x80 with C = 0: out 1, in 0 -> 0x00 with C = 1.
        let mut avr = prog(&[ldi(16, 0x80), rd(ROL, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0);
        assert!(avr.flag(F_C) && avr.flag(F_Z));
    }

    #[test]
    fn swap_exchanges_nibbles() {
        let mut avr = prog(&[ldi(16, 0xA5), rd(SWAP, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0x5A);
    }

    #[test]
    fn mov_and_movw_copy() {
        let mut avr = prog(&[ldi(16, 0xA5), rr(MOV, 20, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(20), 0xA5);
        // MOVW r12, r24: pair numbers are encoded halved: d = 6, r = 12.
        let movw = 0x0100u16 | (6 << 4) | 12;
        let mut avr = prog(&[ldi(24, 0x34), ldi(25, 0x12), movw]);
        avr.run(3);
        assert_eq!(avr.reg16(12), 0x1234);
    }

    #[test]
    fn cp_then_cpc_chain_a_two_byte_compare() {
        // r17:r16 == r19:r18 must leave C = 0 and Z = 1 after CP+CPC.
        let mut avr = prog(&[
            ldi(16, 0x12),
            ldi(17, 0x34),
            ldi(18, 0x12),
            ldi(19, 0x34),
            rr(CP, 16, 18),
            rr(CPC, 17, 19),
        ]);
        avr.run(6);
        assert!(avr.flag(F_Z), "low bytes equal keep Z");
        assert!(!avr.flag(F_C), "high bytes equal without a borrow");
        // r17:r16 = 0x3411 vs 0x3412: low compare borrows, high equal, the
        // borrow propagates -> C = 1, Z = 0.
        let mut avr = prog(&[
            ldi(16, 0x11),
            ldi(17, 0x34),
            ldi(18, 0x12),
            ldi(19, 0x34),
            rr(CP, 16, 18),
            rr(CPC, 17, 19),
        ]);
        avr.run(6);
        assert!(avr.flag(F_C), "the borrow from the low byte persists");
        assert!(!avr.flag(F_Z));
    }

    #[test]
    fn lds_sts_reach_sram() {
        let sts = rd(STS, 16);
        let lds = rd(LDS, 17);
        let mut avr = prog(&[ldi(16, 42), sts, 0x0200, lds, 0x0200]);
        avr.run(1 + 2 + 2);
        assert_eq!(avr.reg(17), 42);
        assert_eq!(avr.read_data(0x0200), 42);
        assert_eq!(avr.pc, 5, "the operand words were consumed");
    }

    #[test]
    fn ld_st_walk_sram_with_x_y_z() {
        // X = 0x0100; ld r16, X+ twice walks the two bytes stored by a
        // separate ST Z+, q.
        let st_z_inc = rd(STS, 17) | 0x01; // 1001 001r rrrr 0001
        let ld_x_inc = rd(LDS, 16) | 0x0D; // 1001 000d dddd 1101
        let mut avr = prog(&[st_z_inc, st_z_inc, ld_x_inc, ld_x_inc]);
        avr.set_reg16(30, 0x0100);
        avr.set_reg16(26, 0x0100);
        avr.set_reg(17, 0x2A);
        avr.run(2); // ST r17, Z+ stores 0x2A at 0x0100
        avr.set_reg(17, 0x2B);
        avr.run(2); // ST r17, Z+ stores 0x2B at 0x0101
        assert_eq!(avr.reg16(30), 0x0102);
        avr.run(2); // LD r16, X+ reads 0x2A
        assert_eq!(avr.reg(16), 0x2A);
        avr.run(2); // LD r16, X+ reads 0x2B
        assert_eq!(avr.reg(16), 0x2B);
        assert_eq!(avr.reg16(26), 0x0102);
    }

    /// `LDD Rd, Z+q` (or `STD Z+q, Rd` when `store`), with `y` selecting the
    /// Y pointer. The layout is the assembler's: `avr-as` emits `std Z+q, r0`
    /// as `0x8200 | (q & 0x20) << 8 | (q & 0x18) << 7 | (q & 7)`, so the
    /// displacement's bit 3 is opcode bit 10.
    fn ldd_std(store: bool, y: bool, rd: u16, q: u16) -> u16 {
        0x8000
            | if y { 0x0008 } else { 0 }
            | ((q & 0x20) << 8)
            | ((q & 0x18) << 7)
            | if store { 0x0200 } else { 0 }
            | (rd << 4)
            | (q & 0x07)
    }

    #[test]
    fn ldd_and_std_reach_the_whole_six_bit_displacement() {
        // Every third of the range: low bits only, the first displacement
        // with bit 3 set, and the largest ones. A dropped bit 3 reads or
        // writes eight bytes short of where the compiler meant.
        let offsets = [0u16, 1, 7, 8, 15, 24, 31, 56, 63];
        let mut words = Vec::new();
        for &q in &offsets {
            words.push(ldd_std(false, false, 16, q)); // ldd r16, Z+q
            words.push(ldd_std(true, false, 16, q)); // std Z+q, r16
        }
        let mut avr = prog(&words);
        avr.set_reg16(30, 0x0100);
        for &q in &offsets {
            avr.write_data(0x0100 + q as usize, 0x11);
            avr.run(2);
            assert_eq!(avr.reg(16), 0x11, "ldd r16, Z+{q} read the wrong byte");
            avr.set_reg(16, 0x22);
            avr.run(2);
            assert_eq!(avr.read_data(0x0100 + q as usize), 0x22, "std Z+{q}, r16");
        }
        assert_eq!(avr.reg16(30), 0x0100, "the pointer is untouched");
    }

    #[test]
    fn ldd_and_std_also_work_through_y() {
        let mut avr = prog(&[ldd_std(false, true, 16, 24), ldd_std(true, true, 16, 24)]);
        avr.set_reg16(28, 0x0200);
        avr.write_data(0x0218, 0x33);
        avr.run(2);
        assert_eq!(avr.reg(16), 0x33, "ldd r16, Y+24");
        avr.set_reg(16, 0x44);
        avr.run(2);
        assert_eq!(avr.read_data(0x0218), 0x44, "std Y+24, r16");
        assert_eq!(avr.reg16(28), 0x0200);
    }

    #[test]
    fn call_ret_and_stack() {
        // rcall +2 at word 0 lands on the `ret` at word 3 and returns to 1.
        let rcall_to_3 = 0xD000u16 | 2;
        let words = [rcall_to_3, ldi(16, 7), ldi(17, 8), RET, ldi(18, 9)];
        let mut avr = prog(&words);
        avr.run(4);
        assert_eq!(avr.pc, 3, "called into the subroutine");
        assert_eq!(avr.sp(), SP_RESET - 2, "one return address on the stack");
        avr.run(4);
        assert_eq!(avr.pc, 1, "returned to the word after the rcall");
        assert_eq!(avr.sp(), SP_RESET, "and popped it");
        avr.run(2); // the two ldi instructions after the return
        assert_eq!(avr.reg(16), 7);
        assert_eq!(avr.reg(17), 8);
    }

    #[test]
    fn jmp_reaches_high_addresses() {
        // k = 0x1234 words: word1 holds k15..0, k16..k21 live in word0.
        let k: u32 = 0x1234;
        let word0 = 0x940Cu16 | (((k >> 16) & 0x1F) as u16) << 4 | (((k >> 21) & 1) as u16);
        let mut avr = prog(&[0x0000, word0, k as u16]);
        avr.run(1);
        avr.run(3);
        assert_eq!(avr.pc, 0x1234);
    }

    #[test]
    fn ijmp_goes_through_z() {
        let mut avr = prog(&[0x9409, 0x0000, 0x0000]);
        avr.set_reg16(30, 2);
        avr.run(2);
        assert_eq!(avr.pc, 2);
    }

    #[test]
    fn push_pop_round_trip() {
        let mut avr = prog(&[
            ldi(16, 0x5A),
            rd(PUSH, 16),
            ldi(16, 0),
            rd(POP, 17),
        ]);
        avr.run(1 + 2 + 1 + 2);
        assert_eq!(avr.reg(17), 0x5A);
        assert_eq!(avr.reg(16), 0);
        assert_eq!(avr.sp(), SP_RESET, "the stack is balanced again");
    }

    #[test]
    fn rjmp_loops_count_two_cycles() {
        let mut avr = prog(&[0xCFFF]); // rjmp .-1
        let used = avr.run(10);
        assert_eq!(used, 10);
        assert_eq!(avr.pc, 0);
        assert_eq!(avr.cycles, 10);
    }

    #[test]
    fn branches_take_and_fall_through() {
        // OR r16, r16 with r16 = 0 sets Z; BREQ +1 skips one word.
        let mut avr = prog(&[ldi(16, 0), rr(OR, 16, 16), brbs(Z_FLAG, 1), ldi(17, 9), ldi(17, 5)]);
        avr.run(1 + 1); // ldi, or
        assert!(avr.flag(F_Z));
        let c = avr.run(2);
        assert_eq!(c, 2, "a taken branch costs two");
        assert_eq!(avr.pc, 4, "landed after the skipped word");
        avr.run(1);
        assert_eq!(avr.reg(17), 5, "the skipped ldi never ran");
        // With N instead (never set here) the branch is not taken.
        let mut avr = prog(&[ldi(16, 3), rr(OR, 16, 16), brbs(Z_FLAG, 1), ldi(16, 4)]);
        avr.run(1 + 1 + 1);
        assert!(!avr.flag(F_Z));
        assert_eq!(avr.pc, 3, "a not-taken branch falls through");
        avr.run(1);
        assert_eq!(avr.reg(16), 4);
    }

    #[test]
    fn branch_offsets_sign_extend() {
        // BREQ -1 at word 1 spins forever once Z is set.
        let mut avr = prog(&[0x2C00 /* mov r0,r0 doesn't set flags */, ldi(16, 0), rr(OR, 16, 16), brbs(Z_FLAG, -1)]);
        avr.run(3); // ldi16? wait word0 is mov; run to word 2
        // word0 mov(1), word1 ldi(1), word2 or(1) -> Z set, pc = 3.
        assert_eq!(avr.pc, 3);
        avr.run(2); // taken
        assert_eq!(avr.pc, 3, "breq -1 loops onto itself");
    }

    #[test]
    fn skips_handle_two_word_instructions() {
        // CPSE r16, r17 equal skips the following STS (two words): three
        // cycles total, pc three words ahead.
        let cpse = rr(CPSE, 16, 17);
        let sts = rd(STS, 16);
        let mut avr = prog(&[cpse, sts, 0x0300, ldi(16, 0)]);
        avr.set_reg(16, 0);
        avr.set_reg(17, 0);
        let used = avr.step();
        assert_eq!(used, 3);
        assert_eq!(avr.pc, 3);
        // A one-word skip target costs two.
        let mut avr = prog(&[cpse, ldi(16, 1), ldi(17, 2)]);
        avr.set_reg(16, 0);
        avr.set_reg(17, 0);
        let used = avr.step();
        assert_eq!(used, 2);
        assert_eq!(avr.pc, 2);
    }

    #[test]
    fn sbic_skips_on_a_cleared_io_bit() {
        // SBIC PORTD, bit 3; skip the following ldi if the bit is 0.
        let sbic = 0x9900u16 | (0x0B << 3) | 3; // A = PORTD(0x0B), bit 3
        let mut avr = prog(&[sbic, ldi(16, 9), ldi(16, 5)]);
        avr.write_data(DATA_PORT[2], 0x00);
        avr.run(3); // skip (2 cycles) + the surviving ldi
        assert_eq!(avr.reg(16), 5, "the skip happened");
        let mut avr = prog(&[sbic, ldi(16, 9), ldi(16, 5)]);
        avr.write_data(DATA_PORT[2], 0x08);
        avr.run(2); // sbic + ldi r16, 9
        assert_eq!(avr.reg(16), 9, "bit set: no skip");
    }

    #[test]
    fn sbis_sbrc_sbrs_skip_the_right_way() {
        // SBIS PORTB bit 0:
        let sbis = 0x9B00u16 | (0x05 << 3);
        let mut avr = prog(&[sbis, ldi(16, 1), ldi(16, 2)]);
        avr.write_data(DATA_PORT[0], 1);
        avr.run(3); // skip (2) + surviving ldi
        assert_eq!(avr.reg(16), 2);
        // SBRC r16, 2: skip when bit 2 is clear.
        let sbrc = 0xFC00u16 | (16 << 4) | 2;
        let mut avr = prog(&[sbrc, ldi(16, 1), ldi(16, 2)]);
        avr.set_reg(16, 0);
        avr.run(3);
        assert_eq!(avr.reg(16), 2);
    }

    #[test]
    fn sbrc_and_sbrs_name_the_register_in_bits_eight_to_four() {
        // `avr-as` puts the register of `SBRC`/`SBRS` in bits [8:4] — the
        // same field as every other single-operand instruction. The `r` of
        // the datasheet's `1111 111r rrrr 0bbb` is a register, not the
        // second-register nibble: `sbrs r0, 7` assembles to 0xFE07 and
        // `sbrs r23, 7` to 0xFF77. Reading the wrong field is invisible on
        // r16..r31 and breaks r0..r15, which is where a real sketch's
        // `while (!(SPSR & _BV(SPIF)))` puts its status byte.
        for &(op, comment) in &[(0xFE07u16, "sbrs r0, 7"), (0xFF77, "sbrs r23, 7")] {
            // bit set: the following ldi is skipped
            let mut avr = prog(&[op, ldi(16, 1), ldi(16, 2)]);
            avr.set_reg(0, 0x80);
            avr.set_reg(23, 0x80);
            avr.run(3);
            assert_eq!(avr.reg(16), 2, "{comment} with the bit set must skip");
            // bit clear: it is not
            let mut avr = prog(&[op, ldi(16, 1), ldi(16, 2)]);
            avr.run(2);
            assert_eq!(avr.reg(16), 1, "{comment} with the bit clear must not skip");
        }
        for &(op, comment) in &[(0xFC07u16, "sbrc r0, 7"), (0xFD77, "sbrc r23, 7")] {
            let mut avr = prog(&[op, ldi(16, 1), ldi(16, 2)]);
            avr.set_reg(0, 0x00);
            avr.set_reg(23, 0x00);
            avr.run(3);
            assert_eq!(avr.reg(16), 2, "{comment} with the bit clear must skip");
            let mut avr = prog(&[op, ldi(16, 1), ldi(16, 2)]);
            avr.set_reg(0, 0x80);
            avr.set_reg(23, 0x80);
            avr.run(2);
            assert_eq!(avr.reg(16), 1, "{comment} with the bit set must not skip");
        }
    }

    #[test]
    fn adiw_sbiw_operate_on_pointer_pairs() {
        // ADIW Z, 10 then SBIW Z, 3.
        // `ADIW Z, 10` then `SBIW Z, 3`: Z = R30:R31, pair field dd = 3.
        let adiw = 0x9600u16 | (3 << 4) | 10;
        let sbiw = 0x9700u16 | (3 << 4) | 3;
        let mut avr = prog(&[adiw, sbiw]);
        avr.set_reg16(30, 100);
        avr.run(2 + 2);
        assert_eq!(avr.reg16(30), 107);
        assert!(!avr.flag(F_C) && !avr.flag(F_Z));
        // `SBIW Z, 63` from 50 borrows: C = 1.
        let k: u16 = 63;
        let sbiw_big = 0x9700u16 | (3 << 4) | ((k & 0x30) << 2) | (k & 0x0F);
        let mut avr = prog(&[sbiw_big]);
        avr.set_reg16(30, 50);
        avr.run(2);
        assert!(avr.flag(F_C), "63 > 50 borrows out");
        assert_eq!(avr.reg16(30), 50u16.wrapping_sub(63));
    }

    #[test]
    fn in_out_move_io_bytes() {
        // OUT PORTD, r16 ; IN r17, PORTD.
        let out = 0xB800u16 | (16 << 4) | 0x0B;
        let inp = 0xB000u16 | (17 << 4) | 0x0B;
        let mut avr = prog(&[ldi(16, 0x5A), out, ldi(17, 0), inp]);
        avr.run(4);
        assert_eq!(avr.read_data(DATA_PORT[2]), 0x5A);
        assert_eq!(avr.reg(17), 0x5A);
    }

    #[test]
    fn sbi_cbi_touch_single_io_bits() {
        let sbi = 0x9A00u16 | (0x0B << 3); // PORTD bit 0
        let cbi = 0x9800u16 | (0x0B << 3) | 1; // PORTD bit 1
        let mut avr = prog(&[sbi, cbi]);
        avr.write_data(DATA_PORT[2], 0b0010);
        avr.run(2);
        assert_eq!(avr.read_data(DATA_PORT[2]), 0b0001);
    }

    #[test]
    fn bst_bld_round_trip_a_bit() {
        // BST r16 bit 5 -> BLD r17 bit 1.
        let mut avr = prog(&[
            ldi(16, 0b0010_0000),
            0xFA00u16 | (16 << 4) | 5, // BST
            ldi(17, 0),
            0xF800u16 | (17 << 4) | 1, // BLD r17, 1
        ]);
        avr.run(4);
        assert_eq!(avr.reg(17), 0b0000_0010);
    }

    #[test]
    fn pinx_writes_are_ignored_but_port_writes_stick() {
        let mut avr = Avr::new();
        avr.reset_cpu();
        avr.write_data(DATA_PIN[2], 0b1010);
        assert_eq!(avr.read_data(DATA_PIN[2]), 0);
        avr.write_data(DATA_PORT[2], 0b1010);
        assert_eq!(avr.read_data(DATA_PORT[2]), 0b1010);
    }

    #[test]
    fn interrupts_need_the_enable_flag_and_reach_their_vector() {
        let mut avr = prog(&[SEI, 0xCFFF]); // sei, then rjmp .-1 forever
        avr.run(1);
        assert!(avr.flag(F_I));
        avr.irq_raise(2); // INT1 pending
        avr.run(4); // taken before the next instruction fetch
        assert_eq!(avr.pc, 4, "INT1 (_VECTOR(2)) -> word 2*2");
        assert!(!avr.flag(F_I), "taking an interrupt clears I");
        assert_eq!(avr.sp(), SP_RESET - 2, "the return address was pushed");
        // With I clear, pending lines wait and the (erased-flash) nops run.
        avr.irq_raise(3);
        avr.run(4);
        assert_eq!(avr.pc, 8, "four nops executed while I was clear");
        assert_eq!(avr.irq_pending() & (1 << 3), 1 << 3, "the line stays pending");
        // RETI re-enables and returns into the loop.
        avr.flash[8] = RETI;
        avr.run(4);
        assert!(avr.flag(F_I), "RETI re-enabled interrupts");
        assert_eq!(avr.pc, 1, "returned into the rjmp loop");
        // Stop looping, then let the still-pending line vector.
        avr.flash[1] = 0x0000;
        avr.run(4); // taken immediately: I is enabled again
        assert_eq!(avr.pc, 6, "vector 3 -> word 2*3");
        assert_eq!(avr.irq_pending(), 0, "the line was cleared when taken");
    }

    #[test]
    fn lpm_reads_program_memory() {
        let mut avr = Avr::new();
        avr.reset_cpu();
        load_image(
            &mut avr,
            &HexImage {
                start: 10,
                bytes: vec![0xCD, 0xAB],
            },
        );
        // LPM r16, Z at Z = 11 reads the high byte of word 5.
        let lpm = 0x9000u16 | (16 << 4) | 4;
        avr.flash[0] = lpm;
        avr.set_reg16(30, 11);
        avr.run(3);
        assert_eq!(avr.reg(16), 0xAB);
        // LPM r16, Z+ increments.
        avr.pc = 0;
        avr.set_reg16(30, 10);
        let lpm_inc = 0x9000u16 | (16 << 4) | 5;
        avr.flash[0] = lpm_inc;
        avr.run(3);
        assert_eq!(avr.reg(16), 0xCD);
        assert_eq!(avr.reg16(30), 11);
    }

    #[test]
    fn erased_flash_and_reserved_opcodes_execute_as_nop() {
        let mut avr = Avr::new();
        avr.reset_cpu(); // all 0xFFFF
        let used = avr.run(3);
        assert_eq!(used, 3);
        assert_eq!(avr.pc, 3);
    }

    // ---- timer/counters ----------------------------------------------------

    /// NOPs to burn cycles with.
    fn nops() -> Avr {
        prog(&[0x0000; 8])
    }

    #[test]
    fn timer0_counts_one_tick_per_cpu_cycle_when_unprescaled() {
        let mut avr = nops();
        avr.write_data(TIMER0.tccr_b, 1); // CS = 1: /1
        avr.run(10);
        assert_eq!(avr.read_data(TIMER0.tcnt), 10);
    }

    #[test]
    fn timer0_prescaler_divides_the_cpu_clock() {
        let mut avr = prog(&[0x0000; 300]);
        avr.write_data(TIMER0.tccr_b, 3); // CS = 3: /64
        avr.run(192);
        // 192 CPU cycles are 3 prescaler ticks; the counter only sees those.
        assert_eq!(avr.read_data(TIMER0.tcnt), 3);
    }

    #[test]
    fn timer0_overflow_fires_vector_16_after_a_whole_period() {
        // /64 and an 8-bit counter: one overflow every 256 * 64 = 16384
        // cycles, exactly the period the Arduino core relies on for millis().
        let mut avr = prog(&[0x0000; 8]);
        avr.write_data(TIMER0.tccr_b, 3);
        avr.write_data(TIMER0.timsk, TIFR_TOV);
        avr.write_data(SREG, F_I);
        avr.run(16_383);
        assert_eq!(avr.read_data(TIMER0.tcnt), 255, "one tick short of the wrap");
        assert_eq!(avr.read_data(TIMER0.tifr) & TIFR_TOV, 0, "no overflow yet");
        avr.run(1);
        assert_eq!(avr.read_data(TIMER0.tifr) & TIFR_TOV, TIFR_TOV, "TOV0 set");
        // The interrupt is taken before the next instruction fetch; entering
        // the vector at word (16-1)*2 = 30 clears the flag, as the chip does.
        avr.run(4);
        assert_eq!(avr.pc, 32, "TIMER0_OVF (_VECTOR(16)) -> word 2*16");
        assert!(!avr.flag(F_I), "the vector clears the global enable");
        assert_eq!(avr.read_data(TIMER0.tifr) & TIFR_TOV, 0, "flag cleared on entry");
    }

    #[test]
    fn timer0_compare_match_interrupt_fires_earlier_than_the_overflow() {
        // The counter passes OCR0A at tick 100 and the overflow only at tick
        // 256, so the compare match is the interrupt that comes first.
        let mut avr = prog(&[0x0000; 8]);
        avr.write_data(TIMER0.ocr_a, 100);
        avr.write_data(TIMER0.tccr_b, 1); // /1
        avr.write_data(TIMER0.timsk, TIFR_OCF_A);
        avr.write_data(SREG, F_I);
        avr.run(99);
        assert_eq!(avr.read_data(TIMER0.tifr) & TIFR_OCF_A, 0, "not yet at 99 ticks");
        avr.run(1);
        assert_eq!(avr.read_data(TIMER0.tifr) & TIFR_OCF_A, TIFR_OCF_A, "match at 100");
        avr.run(4);
        // TIMER0_COMPA is _VECTOR(14), so word 2*14 = 28.
        assert_eq!(avr.pc, 28, "TIMER0_COMPA (_VECTOR(14)) -> word 28");
    }

    #[test]
    fn ctc_resets_the_counter_on_the_match_and_toggles_the_pin() {
        let mut avr = nops();
        // WGM = 2 (CTC, TOP = OCR0A), COM0A = 1 (toggle OC0A on match).
        avr.write_data(TIMER0.tccr_a, 0x02 | 0x40);
        avr.write_data(TIMER0.tccr_b, 1);
        avr.write_data(TIMER0.ocr_a, 9);
        avr.write_data(DATA_DDR[2], 1 << 6); // D6 = OC0A is an output
        avr.run(9);
        assert_eq!(avr.read_data(TIMER0.tcnt), 9);
        assert!(!avr.pin_level(2, 6), "no toggle before the match");
        avr.run(1); // the tenth tick reaches TOP
        assert_eq!(avr.read_data(TIMER0.tcnt), 0, "CTC clears the counter");
        assert_eq!(avr.read_data(TIMER0.tifr) & TIFR_OCF_A, TIFR_OCF_A);
        assert!(avr.pin_level(2, 6), "the toggle flipped the pin high");
        avr.run(10);
        assert!(!avr.pin_level(2, 6), "and back low on the next match");
    }

    #[test]
    fn fast_pwm_latches_the_pin_at_bottom_and_clears_it_on_the_match() {
        let mut avr = prog(&[0x0000; 300]);
        // WGM = 3 (fast PWM, TOP = 0xFF), COM0A = 2 (non-inverting).
        avr.write_data(TIMER0.tccr_a, 0x03 | 0x80);
        avr.write_data(TIMER0.tccr_b, 1);
        avr.write_data(TIMER0.ocr_a, 64);
        avr.write_data(DATA_DDR[2], 1 << 6);
        // Tick 1 is BOTTOM+1: the pin was set high at BOTTOM.
        avr.run(1);
        assert!(avr.pin_level(2, 6), "high below the match");
        avr.run(63); // counter 64: the match clears the pin
        assert_eq!(avr.read_data(TIMER0.tcnt), 64);
        assert!(!avr.pin_level(2, 6), "low from the match to the wrap");
        avr.run(192); // 256 ticks: the counter wrapped back to BOTTOM
        assert_eq!(avr.read_data(TIMER0.tcnt), 0);
        assert!(avr.pin_level(2, 6), "high again at BOTTOM");
    }

    #[test]
    fn timer1_stages_sixteen_bit_register_writes() {
        let mut avr = Avr::new();
        avr.reset_cpu();
        avr.write_data(TIMER1.tcnt_h, 0x12);
        assert_eq!(avr.read_data(TIMER1.tcnt_h), 0, "the high byte waits");
        avr.write_data(TIMER1.tcnt_l, 0x34);
        assert_eq!(avr.read_data(TIMER1.tcnt_l), 0x34);
        assert_eq!(avr.read_data(TIMER1.tcnt_h), 0x12, "committed with the low byte");
        avr.write_data(TIMER1.ocr_a_h, 0x0F);
        avr.write_data(TIMER1.ocr_a_l, 0xFF);
        assert_eq!(rd16(&avr.data, TIMER1.ocr_a_l), 0x0FFF);
    }

    #[test]
    fn timer1_mode_14_is_fast_pwm_with_icr1_as_top() {
        // This is the mode the Arduino core selects for analogWrite() on D9
        // and D10: WGM = 14, TOP = ICR1.
        let mut avr = prog(&[0x0000; 300]);
        avr.write_data(TIMER1.tccr_a, 0x02 | 0x80); // WGM11 | COM1A1
        avr.write_data(TIMER1.tccr_b, 0x18 | 1); // WGM13 | WGM12 | CS=1
        avr.write_data(TIMER1.icr_l, 0xFF);
        avr.write_data(TIMER1.icr_h, 0x00);
        avr.write_data(TIMER1.ocr_a_l, 0x40); // duty 64 of 255
        avr.write_data(TIMER1.ocr_a_h, 0x00);
        avr.write_data(DATA_DDR[0], 1 << 1); // D9 = OC1A is an output
        avr.run(1);
        assert!(avr.pin_level(0, 1), "high below the match");
        avr.run(63);
        assert!(!avr.pin_level(0, 1), "low after the match");
        avr.run(192);
        assert!(avr.pin_level(0, 1), "high again at BOTTOM");
    }

    #[test]
    fn a_timer_pin_is_left_alone_without_a_com_setting() {
        let mut avr = nops();
        avr.write_data(DATA_DDR[2], 1 << 5);
        avr.write_data(DATA_PORT[2], 1 << 5);
        avr.write_data(TIMER0.tccr_a, 0x03); // fast PWM but COM0B = 0
        avr.write_data(TIMER0.tccr_b, 1);
        avr.write_data(TIMER0.ocr_b, 0);
        avr.run(10);
        assert!(avr.pin_level(2, 5), "the port latch still drives the pin");
    }

    // ---- input capture ------------------------------------------------------

    /// `ICR1` as the sixteen bits the hardware captures in one go.
    fn icr1(avr: &Avr) -> u16 {
        u16::from(avr.read_data(TIMER1.icr_l)) | (u16::from(avr.read_data(TIMER1.icr_h)) << 8)
    }

    #[test]
    fn a_capture_edge_copies_the_counter_into_icr1() {
        // Timer1 free-running at /1 — a tick per CPU cycle — with the rising
        // edge selected. ICP1 is PB0, the Uno's D8.
        let mut avr = nops();
        avr.write_data(TIMER1.tccr_b, ICES1 | 1); // ICES1 (rising), CS = 1
        avr.run(1000);
        avr.sync_pins(0, 0b1); // PB0 goes high: the selected edge
        assert_eq!(avr.read_data(TIMER1.tifr) & TIFR_ICF, TIFR_ICF, "ICF1 is raised");
        assert_eq!(icr1(&avr), 1000, "ICR1 holds the counter at that moment");
    }

    #[test]
    fn the_capture_edge_follows_ices1() {
        let mut avr = nops();
        avr.write_data(TIMER1.tccr_b, 1); // ICES1 clear: falling edge
        avr.sync_pins(0, 0b1); // a rising edge is not the one selected
        assert_eq!(avr.read_data(TIMER1.tifr) & TIFR_ICF, 0, "nothing captured yet");
        avr.run(250);
        avr.sync_pins(0, 0b0); // falling, at cycle 250
        assert_eq!(avr.read_data(TIMER1.tifr) & TIFR_ICF, TIFR_ICF);
        assert_eq!(icr1(&avr), 250);
    }

    #[test]
    fn a_pin_that_does_not_move_captures_nothing() {
        // The element calls `sync_pins` for every pin on every timestep, so a
        // level that stays put must not overwrite a capture.
        let mut avr = nops();
        avr.write_data(TIMER1.tccr_b, ICES1 | 1);
        avr.sync_pins(0, 0b1);
        let first = icr1(&avr);
        avr.run(500);
        avr.sync_pins(0, 0b1); // still high: no edge
        assert_eq!(icr1(&avr), first, "ICR1 kept its captured value");
    }

    #[test]
    fn the_capture_interrupt_is_taken_at_its_vector() {
        let mut avr = nops();
        avr.write_data(TIMER1.tccr_b, ICES1 | 1);
        avr.write_data(TIMER1.timsk, TIFR_ICF); // ICIE1
        avr.write_data(SREG, F_I);
        avr.run(100);
        avr.sync_pins(0, 0b1);
        assert!(avr.peripheral_irq(VEC_TIMER1_CAPT));
        avr.run(4);
        // _VECTOR(10) is TIMER1_CAPT: word 2 * 10 = 20.
        assert_eq!(avr.pc, 20, "the capture vector was taken");
        assert_eq!(avr.read_data(TIMER1.tifr) & TIFR_ICF, 0, "entering it cleared ICF1");
        assert_eq!(icr1(&avr), 100, "the capture itself survives");
    }

    // ---- ADC ---------------------------------------------------------------

    /// Set up a conversion on `admux` and start it; `nops()` burns the cycles.
    fn start_conversion(avr: &mut Avr, admux: u8, adps: u8) {
        avr.write_data(ADMUX, admux);
        avr.write_data(ADCSRA, ADEN | adps);
        avr.write_data(ADCSRA, ADEN | adps | ADSC);
    }

    #[test]
    fn adc_converts_a_quarter_scale_input_to_256() {
        // AVcc as the reference (REFS = 01), channel 0, prescaler /128: one
        // conversion is 13 ADC clocks of 128 CPU cycles = 1664 cycles.
        // 1.25 V / 5 V * 1024 = 256 = 0x0100.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [1.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0x40, 7);
        avr.run(1663);
        assert_eq!(avr.read_data(ADCSRA) & ADSC, ADSC, "still converting at 1663 cycles");
        assert_eq!(avr.read_data(ADCSRA) & ADIF, 0, "no result yet");
        avr.run(1);
        assert_eq!(avr.read_data(ADCL), 0x00, "low byte of 256");
        assert_eq!(avr.read_data(ADCH), 0x01, "high byte of 256");
        assert_eq!(avr.read_data(ADCSRA) & ADSC, 0, "ADSC clears when the result lands");
        assert_eq!(avr.read_data(ADCSRA) & ADIF, ADIF, "completion raises the flag");
    }

    #[test]
    fn adc_saturates_at_both_ends_of_the_range() {
        // The datasheet's transfer function, code = floor(Vin / Vref * 1024),
        // saturates at 1023; a floating channel sits at 0.
        for (volts, code) in [(0.0, 0x0000u16), (5.0, 0x03FF), (6.0, 0x03FF)] {
            let mut avr = nops();
            avr.set_adc_inputs(5.0, 5.0, [volts, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
            start_conversion(&mut avr, 0x40, 7);
            avr.run(1664);
            let got = u16::from(avr.read_data(ADCL)) | (u16::from(avr.read_data(ADCH)) << 8);
            assert_eq!(got, code, "{volts} V against a 5 V reference");
        }
    }

    #[test]
    fn adc_reference_and_channel_are_both_selectable() {
        // REFS = 11 is the internal 1.1 V bandgap: 0.55 V is half scale, and
        // channel 14 (the bandgap itself) measures full scale against it.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [0.55, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0xC0, 7);
        avr.run(1664);
        assert_eq!(u16::from(avr.read_data(ADCH)) << 8 | u16::from(avr.read_data(ADCL)), 512);

        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [0.0; 8]);
        start_conversion(&mut avr, 0xCE, 7); // MUX 14 = the 1.1 V bandgap
        avr.run(1664);
        assert_eq!(u16::from(avr.read_data(ADCH)) << 8 | u16::from(avr.read_data(ADCL)), 1023);

        // The AREF pin is the third reference source (REFS = 00); with
        // nothing wired to it there is no reference and no conversion.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 0.0, [5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0x00, 7);
        avr.run(1664);
        assert_eq!(avr.read_data(ADCH), 0, "an unpowered AREF cannot convert");
    }

    #[test]
    fn the_temperature_channel_reads_its_nominal_volts() {
        // Channel 8 is the on-chip sensor. Against the 1.1 V bandgap the
        // datasheet's nominal 0.314 V at 25 °C is 0.314/1.1 * 1024 = 292.3,
        // so the code lands near 292 — the point is that it is a plausible
        // 1.1 V-referred reading, not an exact specification.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [0.0; 8]);
        start_conversion(&mut avr, 0xC8, 7); // REFS = 11 (bandgap), MUX = 8
        avr.run(1664);
        let code = u16::from(avr.read_data(ADCH)) << 8 | u16::from(avr.read_data(ADCL));
        assert!(
            (285..=300).contains(&code),
            "the temperature sensor should read near 292, read {code}"
        );
        // It is a voltage, not a constant: a 5 V reference scales it the
        // same way it scales any other channel: 0.314/5 * 1024 = 64.3.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [0.0; 8]);
        start_conversion(&mut avr, 0x48, 7); // REFS = 01 (AVcc), MUX = 8
        avr.run(1664);
        let code = u16::from(avr.read_data(ADCH)) << 8 | u16::from(avr.read_data(ADCL));
        assert!((60..=68).contains(&code), "against AVcc it reads 64ish, read {code}");
    }

    #[test]
    fn adc_left_adjust_moves_the_high_bits_into_adch() {
        // ADLAR: ADCH holds result bits 9:2 and ADCL holds bits 1:0 in its
        // top two bits. 0.5 V / 5 V * 1024 = 102 = 0b0001100110, so ADCH =
        // 102 >> 2 = 25 and ADCL = (102 & 3) << 6 = 128.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0x40 | ADLAR, 7);
        avr.run(1664);
        assert_eq!(avr.read_data(ADCH), 25);
        assert_eq!(avr.read_data(ADCL), 128);
    }

    #[test]
    fn the_adc_prescaler_divides_the_conversion_time() {
        // ADPS = 3 is /8, so 13 clocks are 104 CPU cycles.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0x40, 3);
        avr.run(103);
        assert_eq!(avr.read_data(ADCSRA) & ADSC, ADSC, "busy at 103 cycles");
        avr.run(1);
        assert_eq!(avr.read_data(ADCH), 0x02, "512 at 104 cycles");
    }

    #[test]
    fn adc_completion_raises_its_interrupt() {
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        avr.write_data(ADMUX, 0x40);
        avr.write_data(ADCSRA, ADEN | ADIE | 7);
        avr.write_data(SREG, F_I);
        avr.write_data(ADCSRA, ADEN | ADIE | ADSC | 7);
        avr.run(1664);
        assert_eq!(avr.read_data(ADCSRA) & ADIF, ADIF, "the conversion finished");
        avr.run(4);
        // _VECTOR(21) is the ADC: word 2 * 21 = 42.
        assert_eq!(avr.pc, 42, "the ADC vector was taken");
        assert!(!avr.flag(F_I), "taking the interrupt cleared I");
        assert_eq!(avr.read_data(ADCSRA) & ADIF, 0, "entering the vector cleared the flag");
    }

    #[test]
    fn a_start_request_during_a_conversion_is_ignored() {
        // The hardware does not restart a conversion that is already
        // running, so the result still lands 1664 cycles after the first
        // request even if the firmware writes ADSC again.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0x40, 7);
        avr.run(100);
        avr.write_data(ADCSRA, ADEN | 7 | ADSC);
        avr.run(1564);
        assert_eq!(avr.read_data(ADCSRA) & ADSC, 0, "done at 1664, not at 1764");
        assert_eq!(avr.read_data(ADCH), 0x02);
    }

    // ---- external and pin-change interrupts --------------------------------

    #[test]
    fn a_pin_change_raises_the_group_flag_for_enabled_pins() {
        let mut avr = Avr::new();
        avr.write_data(PCMSK[0], 0b0000_0001); // PB0 = D8
        avr.sync_pins(0, 0b0000_0000); // no change
        assert_eq!(avr.read_data(PCIFR) & 1, 0);
        avr.sync_pins(0, 0b0000_0001); // PB0 rose
        assert_eq!(avr.read_data(PCIFR) & 1, 1, "an enabled pin moving raises PCIF0");
        avr.write_data(PCIFR, 1); // write one to clear
        assert_eq!(avr.read_data(PCIFR) & 1, 0, "PCIFR is write-one-to-clear");
        avr.sync_pins(0, 0b0000_0011); // PB1 moved, but it is masked
        assert_eq!(avr.read_data(PCIFR) & 1, 0, "a masked pin is ignored");
        // PB0 falling back is enabled, so the flag comes back...
        avr.sync_pins(0, 0b0000_0010);
        assert_eq!(avr.read_data(PCIFR) & 1, 1);
        // ...and the mask gates the flag while the group enable gates the
        // interrupt.
        assert!(!avr.peripheral_irq(VEC_PCINT0), "PCIE0 is still clear");
        avr.write_data(PCICR, 1);
        assert!(avr.peripheral_irq(VEC_PCINT0));
    }

    #[test]
    fn an_external_pin_raises_its_flag_only_on_the_selected_edge() {
        let mut avr = Avr::new();
        // ISC0 = 3: rising edge.
        avr.write_data(EICRA, 3);
        avr.sync_pins(2, 0b0000_0100); // PD2 rises
        assert_eq!(avr.read_data(EIFR) & 1, 1);
        avr.write_data(EIFR, 1);
        avr.sync_pins(2, 0b0000_0000); // falls: not a rising edge
        assert_eq!(avr.read_data(EIFR) & 1, 0, "only the selected edge counts");
        // ISC0 = 2: falling edge.
        avr.write_data(EICRA, 2);
        avr.sync_pins(2, 0b0000_0100);
        assert_eq!(avr.read_data(EIFR) & 1, 0);
        avr.sync_pins(2, 0b0000_0000);
        assert_eq!(avr.read_data(EIFR) & 1, 1);
        // ISC0 = 1: either edge.
        avr.write_data(EICRA, 1);
        avr.write_data(EIFR, 1);
        avr.sync_pins(2, 0b0000_0100);
        assert_eq!(avr.read_data(EIFR) & 1, 1);
        avr.write_data(EIFR, 1);
        avr.sync_pins(2, 0b0000_0000);
        assert_eq!(avr.read_data(EIFR) & 1, 1);
    }

    #[test]
    fn a_low_level_external_request_follows_the_pin_and_cannot_be_cleared() {
        let mut avr = Avr::new();
        avr.write_data(EICRA, 0); // ISC0 = 0: low level
        avr.write_data(EIMSK, 1);
        avr.sync_pins(2, 0b0000_0000); // PD2 is low
        assert!(avr.peripheral_irq(VEC_INT0), "a low pin requests service");
        // There is no flag to clear in this mode: the level is the request.
        avr.write_data(EIFR, 1);
        assert!(avr.peripheral_irq(VEC_INT0), "clearing EIFR does not dismiss a level");
        avr.sync_pins(2, 0b0000_0100); // released
        assert!(!avr.peripheral_irq(VEC_INT0), "the request ends with the level");
        avr.sync_pins(2, 0b0000_0000);
        avr.write_data(EIMSK, 0); // the enable bit still gates it
        assert!(!avr.peripheral_irq(VEC_INT0));
    }

    #[test]
    fn an_external_interrupt_is_taken_and_its_flag_cleared_on_entry() {
        let mut avr = prog(&[0x0000; 16]);
        avr.write_data(EICRA, 3); // rising
        avr.write_data(EIMSK, 1);
        avr.write_data(SREG, F_I);
        avr.sync_pins(2, 0b0000_0100);
        avr.run(4);
        assert_eq!(avr.pc, 2, "INT0 is _VECTOR(1): word 2");
        assert_eq!(avr.read_data(EIFR) & 1, 0, "entering the vector cleared the flag");
        assert!(!avr.flag(F_I), "taking an interrupt clears I");
    }

    #[test]
    fn a_pin_change_interrupt_is_taken_at_its_group_vector() {
        let mut avr = prog(&[0x0000; 16]);
        avr.write_data(PCMSK[2], 0b0000_0001); // PD0 = D0
        avr.write_data(PCICR, 1 << 2); // group 2 is port D
        avr.write_data(SREG, F_I);
        avr.sync_pins(2, 0b0000_0001);
        avr.run(4);
        assert_eq!(avr.pc, 10, "PCINT2 is _VECTOR(5): word 10");
        assert_eq!(avr.read_data(PCIFR) & (1 << 2), 0, "the group flag was cleared");
    }

    // ---- EEPROM ------------------------------------------------------------

    /// The documented write sequence: `EEMPE`, then `EEPE` inside the
    /// window. `avr-libc` writes both with `EECR |= (1 << ...)`, so this
    /// mirrors that read-modify-write (a plain store of `EEMPE` would clear
    /// whatever else the sketch had set, `EERIE` included).
    fn ee_write(avr: &mut Avr, addr: u8, value: u8) {
        avr.write_data(EEARL, addr);
        avr.write_data(EEDR, value);
        let v = avr.read_data(EECR) | EEMPE;
        avr.write_data(EECR, v);
        let v = avr.read_data(EECR) | EEPE;
        avr.write_data(EECR, v);
    }

    #[test]
    fn an_eeprom_read_loads_eedr_from_the_addressed_byte() {
        let mut avr = Avr::new();
        avr.eeprom[0x10] = 0xAB;
        avr.write_data(EEARH, 0);
        avr.write_data(EEARL, 0x10);
        avr.write_data(EECR, EERE);
        assert_eq!(avr.read_data(EEDR), 0xAB);
        assert_eq!(avr.read_data(EECR) & EERE, 0, "the hardware clears EERE");
    }

    #[test]
    fn eearh_keeps_only_the_two_address_bits() {
        let mut avr = Avr::new();
        avr.write_data(EEARH, 0xFF);
        assert_eq!(avr.read_data(EEARH), 0x03, "the unimplemented bits read zero");
        // A 10-bit address: 0x0304 addresses byte 0x304 of the array.
        avr.eeprom[0x304] = 0x77;
        avr.write_data(EEARL, 0x04);
        avr.write_data(EECR, EERE);
        assert_eq!(avr.read_data(EEDR), 0x77);
    }

    #[test]
    fn an_eeprom_write_needs_the_eempe_window() {
        let mut avr = nops();
        avr.write_data(EEARL, 0x20);
        avr.write_data(EEDR, 0x55);
        // EEPE on its own does nothing: EEMPE opens a four-cycle window that
        // must still be open when EEPE arrives.
        avr.write_data(EECR, EEPE);
        avr.run(60_000);
        assert_eq!(avr.read_data(EECR) & EEPE, 0, "no write started");
        assert_eq!(avr.eeprom[0x20], 0xFF, "the byte is untouched");

        avr.write_data(EECR, EEMPE);
        avr.run(5);
        avr.write_data(EECR, EEPE);
        assert_eq!(avr.read_data(EECR) & EEPE, 0, "the window had already closed");

        ee_write(&mut avr, 0x20, 0x55);
        assert_eq!(avr.read_data(EECR) & EEPE, EEPE, "this time the write is running");
        avr.run(EE_ERASE_WRITE_CYCLES);
        assert_eq!(avr.read_data(EECR) & EEPE, 0);
        assert_eq!(avr.eeprom[0x20], 0x55);
    }

    #[test]
    fn an_eeprom_write_takes_the_erase_and_write_time() {
        // EEPM = 00 is the atomic erase-and-write: 3.4 ms at 16 MHz, 54_400
        // cycles, and the byte only changes at the very end.
        let mut avr = nops();
        ee_write(&mut avr, 7, 0x42);
        avr.run(EE_ERASE_WRITE_CYCLES - 1);
        assert_eq!(avr.read_data(EECR) & EEPE, EEPE, "one cycle short");
        assert_eq!(avr.eeprom[7], 0xFF, "the write is not visible until it ends");
        avr.run(1);
        assert_eq!(avr.eeprom[7], 0x42);
        assert_eq!(avr.read_data(EECR) & EEPE, 0, "and EEPE clears with it");
    }

    #[test]
    fn the_eeprom_ready_interrupt_is_a_level() {
        let mut avr = nops();
        avr.write_data(EECR, EERIE);
        assert!(avr.peripheral_irq(VEC_EE_READY), "idle and enabled: always asking");
        ee_write(&mut avr, 0, 1);
        assert!(!avr.peripheral_irq(VEC_EE_READY), "silent while a write runs");
        avr.run(EE_ERASE_WRITE_CYCLES);
        assert!(avr.peripheral_irq(VEC_EE_READY), "asking again when the write ends");
        avr.write_data(EECR, 0); // the enable bit is the only way to silence it
        assert!(!avr.peripheral_irq(VEC_EE_READY));
    }

    #[test]
    fn eeprom_contents_survive_a_reset() {
        let mut avr = nops();
        ee_write(&mut avr, 3, 0x99);
        avr.run(EE_ERASE_WRITE_CYCLES);
        avr.reset_cpu();
        assert_eq!(avr.read_data(EECR) & EEPE, 0, "a reset aborts a write in flight");
        avr.write_data(EEARL, 3);
        avr.write_data(EECR, EERE);
        assert_eq!(avr.read_data(EEDR), 0x99, "but what was written stays written");
    }

    // ---- USART -------------------------------------------------------------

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
        assert_eq!(avr.read_data(UCSR0A) & UDRE0, UDRE0, "the register is free again");
        assert_eq!(avr.read_data(UCSR0A) & TXC0, 0, "but a frame is on the wire");
        avr.run(16_719);
        assert!(avr.serial_output().is_empty(), "one cycle short of ten bit times");
        avr.run(1);
        assert_eq!(avr.serial_output(), b"A");
        assert_eq!(avr.read_data(UCSR0A) & TXC0, TXC0, "the transmitter is idle");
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
        assert_eq!(avr.read_data(UCSR0A) & UDRE0, UDRE0, "the register stays free");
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
        assert!(avr.peripheral_irq(VEC_USART_UDRE), "the register is free: send more");
        avr.run(16_720);
        assert_eq!(avr.serial_output(), b"H");
        avr.write_data(UDR0, b'i'); // what the handler does
        assert!(avr.peripheral_irq(VEC_USART_UDRE), "still free, still asking");
        // The handler's own buffer ran dry, so it turns the line off.
        avr.write_data(UCSR0B, RXEN0 | TXEN0);
        assert!(!avr.peripheral_irq(VEC_USART_UDRE));
        // The queued byte still goes out, and TXC0 marks the end of it —
        // which is exactly what `Serial.flush()` waits for.
        assert_eq!(avr.read_data(UCSR0A) & TXC0, 0, "still shifting");
        avr.run(16_720);
        assert_eq!(avr.serial_output(), b"Hi");
        assert_eq!(avr.read_data(UCSR0A) & TXC0, TXC0, "and now the line is idle");
    }

    #[test]
    fn a_received_byte_raises_rxc_and_a_program_read_consumes_it() {
        let mut avr = nops();
        begin_serial(&mut avr);
        avr.write_data(UCSR0B, RXEN0 | TXEN0 | RXCIE0);
        avr.serial_write_in(b"ok");
        assert_eq!(avr.read_data(UCSR0A) & RXC0, RXC0, "a byte is waiting");
        assert!(avr.peripheral_irq(VEC_USART_RX), "so the receiver asks for service");
        // `lds r16, UDR0` is the handler's read: it consumes the byte.
        let lds = rd(LDS, 16);
        avr.flash[0] = lds;
        avr.flash[1] = UDR0 as u16;
        avr.run(2);
        assert_eq!(avr.reg(16), b'o');
        assert_eq!(avr.read_data(UCSR0A) & RXC0, RXC0, "another byte is still queued");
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
        assert_eq!(avr.read_data(UCSR0A) & TXC0, 0, "TXC0 is write-one-to-clear");
        assert_eq!(avr.read_data(UCSR0A) & UDRE0, UDRE0, "UDRE0 is read-only");
        assert_eq!(avr.read_data(UCSR0A) & U2X0, U2X0, "U2X0 survives");
    }

    // ---- SPI ---------------------------------------------------------------

    /// The Arduino core's `SPI.begin()`: enabled, master, `SPR0` — which the
    /// datasheet's table makes a divider of 16, so a byte takes 128 cycles.
    fn begin_spi(avr: &mut Avr) {
        avr.write_data(SPCR, SPE | MSTR | SPR0);
    }

    #[test]
    fn a_transfer_takes_eight_bit_times() {
        // SPI.begin()'s divider is 16 CPU cycles per SCK period, and a byte
        // is eight periods: 128 cycles.
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPDR, 0xA5);
        avr.run(127);
        assert_eq!(avr.read_data(SPSR) & SPIF, 0, "still shifting at 127 cycles");
        avr.run(1);
        assert_eq!(avr.read_data(SPSR) & SPIF, SPIF, "done at 128");
        // The model's shift register is looped back to itself, so the byte
        // received is the byte sent.
        assert_eq!(avr.read_data(SPDR), 0xA5);
    }

    #[test]
    fn the_divider_table_matches_the_datasheet() {
        // SPI2X halves whichever of 4, 16, 64, 128 SPR1:SPR0 selects, and
        // eight bit times is one byte.
        for (spr, spi2x, cycles) in [
            (0, 0, 32),
            (0, SPI2X, 16),
            (SPR0, 0, 128),
            (SPR0, SPI2X, 64),
            (SPR1, 0, 512),
            (SPR1, SPI2X, 256),
            (SPR1 | SPR0, 0, 1024),
            (SPR1 | SPR0, SPI2X, 512),
        ] {
            let mut avr = nops();
            avr.write_data(SPSR, spi2x);
            avr.write_data(SPCR, SPE | MSTR | spr);
            avr.write_data(SPDR, 0x01);
            avr.run(cycles - 1);
            assert_eq!(avr.read_data(SPSR) & SPIF, 0, "SPR{spr} SPI2X{spi2x}");
            avr.run(1);
            assert_eq!(avr.read_data(SPSR) & SPIF, SPIF, "SPR{spr} SPI2X{spi2x}");
        }
    }

    #[test]
    fn a_disabled_spi_does_not_start_a_transfer() {
        // With SPE clear the shift register never clocks, so the flag stays
        // down however long the sketch waits — and there is no master clock
        // as a slave either.
        for spcr in [MSTR | SPR0, SPE | SPR0] {
            let mut avr = nops();
            avr.write_data(SPCR, spcr);
            avr.write_data(SPDR, 0x3C);
            assert_eq!(avr.read_data(SPDR), 0x3C, "the byte still lands in the register");
            avr.run(4096);
            assert_eq!(avr.read_data(SPSR) & SPIF, 0, "SPCR {spcr:#04x}");
        }
    }

    #[test]
    fn a_write_during_a_transfer_collides_and_is_dropped() {
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPDR, 0x11);
        avr.run(10);
        avr.write_data(SPDR, 0x22);
        assert_eq!(avr.read_data(SPSR) & WCOL, WCOL, "the second write collided");
        assert_eq!(avr.read_data(SPDR), 0x11, "and was thrown away");
        avr.run(118);
        assert_eq!(avr.read_data(SPSR) & SPIF, SPIF);
        assert_eq!(avr.read_data(SPDR), 0x11, "the transfer in flight finished");
    }

    #[test]
    fn reading_the_status_register_then_the_data_register_clears_the_flags() {
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPDR, 0x5A);
        avr.run(128);
        assert_eq!(avr.read_data(SPSR) & SPIF, SPIF);
        // The Arduino core's `transfer()`: `SPSR` first, then `SPDR`.
        let lds = rd(LDS, 16);
        let pc = avr.pc as usize; // the nops have left the program counter here
        avr.flash[pc] = lds;
        avr.flash[pc + 1] = SPSR as u16;
        avr.flash[pc + 2] = lds;
        avr.flash[pc + 3] = SPDR as u16;
        avr.run(4);
        assert_eq!(avr.reg(16), 0x5A, "the received byte, looped back");
        assert_eq!(avr.read_data(SPSR) & SPIF, 0, "the sequence cleared SPIF");
    }

    #[test]
    fn writing_the_data_register_clears_the_completion_flag() {
        // A sketch that streams bytes out without reading the status first
        // still sees a fresh flag per byte rather than a stuck one.
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPDR, 0x01);
        avr.run(128);
        assert_eq!(avr.read_data(SPSR) & SPIF, SPIF);
        avr.write_data(SPDR, 0x02);
        assert_eq!(avr.read_data(SPSR) & SPIF, 0, "the new write reset it");
        avr.run(128);
        assert_eq!(avr.read_data(SPSR) & SPIF, SPIF);
    }

    #[test]
    fn spi_completion_raises_its_interrupt() {
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPCR, SPE | MSTR | SPR0 | SPIE);
        assert!(!avr.peripheral_irq(VEC_SPI_STC), "nothing to report yet");
        avr.write_data(SPDR, 0x7E);
        avr.run(128);
        assert!(avr.peripheral_irq(VEC_SPI_STC));
        avr.write_data(SREG, F_I);
        avr.run(4);
        // _VECTOR(17) is SPI_STC: word 2 * 17 = 34.
        assert_eq!(avr.pc, 34, "the SPI vector was taken");
        assert_eq!(avr.read_data(SPSR) & SPIF, 0, "entering the vector cleared the flag");
    }

    #[test]
    fn a_reset_drops_a_transfer_in_flight() {
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPDR, 0x42);
        avr.run(64);
        avr.reset_cpu();
        avr.run(4096);
        assert_eq!(avr.read_data(SPSR) & SPIF, 0, "the transfer did not survive");
        assert_eq!(avr.read_data(SPCR), 0, "nor did the enable");
    }

    // ---- TWI ---------------------------------------------------------------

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
        assert_eq!(TwiOp::Send { address: true, read: false }.periods(), 9);
        assert_eq!(TwiOp::Recv.periods(), 9);

        // And the same numbers through the interface, which is what a sketch
        // times: the START that opens a transaction, then an address byte.
        let mut avr = nops();
        begin_wire(&mut avr);
        avr.write_data(TWCR, TWINT | TWSTA | TWEN | TWEA);
        avr.run(WIRE_PERIOD - 1);
        assert_eq!(avr.read_data(TWCR) & TWINT, 0, "the START is still going out");
        avr.run(1);
        assert_eq!(avr.read_data(TWSR) & TW_STATUS_MASK, TW_START);
        assert_eq!(avr.read_data(TWCR) & TWINT, TWINT, "TWINT reports it landed");
        assert_eq!(avr.read_data(TWCR) & TWSTA, 0, "the hardware consumed TWSTA");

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
        assert_eq!(avr.read_data(TWSR), TW_START, "the prescaler clears, the status stays");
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
        assert_eq!(avr.read_data(TWSR), TW_NO_INFO, "and the status is back to its reset value");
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
        assert_eq!(avr.read_data(TWCR) & TWINT, 0, "entering the vector cleared the flag");
    }

    // ---- HEX + base64 ------------------------------------------------------

    /// Build an Intel HEX record line with its checksum appended.
    fn hexline(body: &str) -> String {
        let mut sum = 0u32;
        let b = body.as_bytes();
        let mut i = 0;
        while i < b.len() {
            sum += u32::from_str_radix(&body[i..i + 2], 16).unwrap();
            i += 2;
        }
        format!(":{body}{:02X}", (!sum + 1) & 0xFF)
    }

    #[test]
    fn hex_loader_handles_a_two_record_file() {
        let hex = format!(
            "{}\n{}\n{}\n",
            hexline("100000000C9434000C9446000C9448000C944A00"),
            hexline("08007E000C9400000C940000"),
            hexline("00000001")
        );
        let img = parse_hex(&hex).expect("parses");
        assert_eq!(img.start, 0);
        assert_eq!(img.bytes[0..6], [0x0C, 0x94, 0x34, 0x00, 0x0C, 0x94]);
        assert_eq!(img.bytes[0x40], 0xFF, "the gap is erased flash");
        assert_eq!(img.bytes[0x7E], 0x0C);
        assert_eq!(img.bytes.len(), 0x86);
    }

    #[test]
    fn hex_loader_skips_the_record_after_end_of_file() {
        let hex = format!(
            "{}\n{}\n{}\n",
            hexline("020000000C94"),
            hexline("00000001"),
            hexline("020010000C94")
        );
        let img = parse_hex(&hex).expect("parses");
        assert_eq!(img.bytes, vec![0x0C, 0x94], "data after EOF is ignored");
    }

    #[test]
    fn a_file_with_no_data_records_is_an_empty_image() {
        let img = parse_hex(&format!("{}\n", hexline("00000001"))).expect("parses");
        assert_eq!(img, HexImage::default());
    }

    #[test]
    fn hex_loader_rejects_a_bad_checksum() {
        let hex = ":020000000C9400\n"; // correct checksum is 6A
        assert_eq!(parse_hex(hex), Err(AvrError::BadChecksum(1)));
    }

    #[test]
    fn hex_loader_applies_extended_address_records() {
        // Type 04 selects the 64 Ki bank (zero here, as on a plain sketch
        // hex); type 02 shifts a 16-bit paragraph by four: 0x0E00 << 4.
        let hex = format!(
            "{}\n{}\n{}\n{}\n",
            hexline("020000040000"),
            hexline("020000020E00"),
            hexline("0f000000112233445566778899AABBCCDDEEFF"),
            hexline("00000001")
        );
        let img = parse_hex(&hex).expect("parses");
        assert_eq!(img.start, 0xE000);
        assert_eq!(img.bytes.len(), 15);
        assert_eq!(img.bytes[0], 0x11);
        assert_eq!(img.bytes[14], 0xFF);
    }

    #[test]
    fn hex_loader_flags_records_beyond_the_flash() {
        let hex = format!(
            "{}\n{}\n{}\n",
            hexline("020000040002"), // linear base 0x20000, past 64 Ki
            hexline("0f000000112233445566778899AABBCCDDEEFF"),
            hexline("00000001")
        );
        assert!(matches!(parse_hex(&hex), Err(AvrError::OutOfFlash(..))));
    }

    #[test]
    fn load_image_writes_words_little_endian() {
        let mut avr = Avr::new();
        load_image(
            &mut avr,
            &HexImage {
                start: 2,
                bytes: vec![0x34, 0x12, 0x78, 0x56],
            },
        );
        assert_eq!(avr.fetch_word(1), 0x1234);
        assert_eq!(avr.fetch_word(2), 0x5678);
    }

    #[test]
    fn load_program_erases_before_writing() {
        let mut avr = Avr::new();
        avr.load_program(&HexImage {
            start: 0,
            bytes: vec![0x11, 0x22, 0x33, 0x44],
        });
        assert_eq!(avr.fetch_word(0), 0x2211);
        avr.load_program(&HexImage {
            start: 0,
            bytes: vec![0x99],
        });
        assert_eq!(avr.fetch_word(1), 0xFFFF, "the old 0x4433 is gone");
    }

    #[test]
    fn base64_round_trips_every_byte_value() {
        let all: Vec<u8> = (0..=255u8).collect();
        assert_eq!(b64_decode(&b64_encode(&all)).unwrap(), all);
        assert_eq!(b64_encode(b"Man"), "TWFu");
        assert_eq!(b64_encode(b"Ma"), "TWE=");
        assert_eq!(b64_encode(b"M"), "TQ==");
        assert_eq!(b64_encode(&[]), "");
        assert_eq!(b64_decode("TWFu"), Some(b"Man".to_vec()));
        assert_eq!(b64_decode("TWE="), Some(b"Ma".to_vec()));
        assert_eq!(b64_decode("TQ=="), Some(b"M".to_vec()));
        assert_eq!(b64_decode(""), Some(vec![]));
        assert_eq!(b64_decode("T!Fu"), None);
    }

    #[test]
    fn base64_output_survives_the_circuit_file_tokenizer() {
        // Every byte value appears, so every 6-bit group value appears:
        // nothing in the output may be a delimiter of `" +\t\n\r\f"`.
        let all: Vec<u8> = (0..=255u8).collect();
        let enc = b64_encode(&all);
        assert!(!enc.contains([' ', '+', '\t', '\n', '\r', '\x0C']), "{enc}");
        // Bytes that land on indexes 62/63: the encoder emits `-`/`_`, and
        // both alphabets decode (hand-pasted standard tokens still load).
        assert_eq!(b64_encode(&[0xFF, 0xBF]), "_78=");
        assert_eq!(b64_decode("_78="), Some(vec![0xFF, 0xBF]));
        assert_eq!(b64_decode("/78="), Some(vec![0xFF, 0xBF]));
    }
}
