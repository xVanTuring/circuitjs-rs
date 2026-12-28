// SPDX-License-Identifier: GPL-2.0-or-later
//! An AVR (ATmega328P-class) CPU core: memory map and interrupt plumbing,
//! the run loop, and the data-space dispatch every peripheral hangs off.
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
//! each timestep boundary (`Avr::run` never sees a solver): inputs are
//! written straight into the `PINx` data bytes, and `Avr::write_data`
//! ignores writes to those bytes, so a program storing to a PIN register
//! reads back the sampled level, exactly like the hardware.
//!
//! # Layout
//!
//! One file per peripheral, each holding that peripheral's registers, its
//! state, the writes and clock ticks that drive it, the interrupt line it
//! raises, and its tests:
//!
//! | module | contents |
//! |---|---|
//! | `cpu` | instruction decoder, ALU and flags |
//! | `timers` | Timer0/1/2: prescaler, PWM, compare-output pins, input capture |
//! | `usart` | USART0: transmitter, receiver, and the host's serial queue |
//! | `spi` | the SPI master |
//! | `twi` | the TWI (I2C) master |
//! | `eeprom` | the EEPROM array and its write timing |
//! | `spm` | flash self-programming (`SPMCSR`, page buffer, signature/fuse reads) |
//! | `adc` | the analog-to-digital converter |
//! | `interrupts` | external (INTn) and pin-change interrupts |
//! | `pins` | the log of pin changes, each stamped with its CPU cycle |
//! | `hex` | the Intel HEX loader, program image, and flash loading |
//! | `base64` | the firmware carrier inside the circuit file |
//!
//! What is left here is the chip itself: the `Avr` state, reset, the
//! data-space accessors, the address dispatch that routes a load or store to
//! the peripheral that owns it, and the run loop that services interrupts.

mod adc;
mod base64;
mod cpu;
mod eeprom;
mod hex;
mod interrupts;
mod pins;
mod spi;
mod spm;
mod timers;
mod twi;
mod usart;

#[cfg(test)]
mod testutil;

pub use adc::{ADCH, ADCL, ADCSRA, ADMUX};
pub use base64::{b64_decode, b64_encode};
pub use eeprom::{EEARH, EEARL, EECR, EEDR, EEPROM_SIZE};
pub use hex::{load_image, parse_hex, AvrError, HexImage};
pub use interrupts::{EICRA, EIFR, EIMSK, PCICR, PCIFR, PCMSK};
pub use pins::{PortChange, MAX_PIN_CHANGES};
pub use spi::{SPCR, SPDR, SPSR};
pub use spm::{
    BLBSET, PGERS, PGWRT, RWWSB, RWWSRE, SIGRD, SPMCSR, SPMEN, SPMIE, SPM_OP_CYCLES,
    SPM_PAGE_BYTES, SPM_PAGE_WORDS,
};
pub use twi::{TWAMR, TWAR, TWBR, TWCR, TWDR, TWSR};
pub use usart::{UBRR0H, UBRR0L, UCSR0A, UCSR0B, UCSR0C, UDR0};

// The peripheral modules own their registers and state; the chip skeleton
// below — the struct, its reset, the data-space dispatch and the interrupt
// dispatchers — names them directly, so each module's names are in scope here.
// Nothing leaves the module: these globs are private imports.
use self::adc::*;
use self::eeprom::*;
use self::interrupts::*;
use self::pins::*;
use self::spi::*;
use self::spm::*;
use self::timers::*;
use self::twi::*;
use self::usart::*;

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

/// Highest vector number this core knows (SPM_READY on the 328P).
pub const N_VECTORS: u32 = 25;

/// Power-on stack pointer: the top of SRAM.
pub const SP_RESET: usize = DATA_END - 1;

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
    /// Flash self-programming (`SPM`) page buffer, lock bits and timing.
    spm: SpmState,
    /// The USART's transmitter, receive queue and the bytes the sketch has
    /// printed for the host to collect.
    usart: UsartState,
    /// The SPI transfer in flight, if any.
    spi: SpiState,
    /// The TWI operation in flight, if any, and where the bus stands.
    twi: TwiState,
    /// Who is out on the two-wire bus, as the host last described it. The
    /// core never looks further than this: see [`crate::i2c`].
    twi_bus: crate::i2c::I2cSnapshot,
    /// What the TWI has put on that bus since the host last collected it.
    twi_traffic: Vec<crate::i2c::I2cEvent>,
    /// Every change to what the ports present on their pins, cycle-stamped,
    /// until the host collects it.
    pins: PinLog,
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
            spm: SpmState::default(),
            usart: UsartState::default(),
            spi: SpiState::default(),
            twi: TwiState::default(),
            twi_bus: crate::i2c::I2cSnapshot::default(),
            twi_traffic: Vec::new(),
            pins: PinLog::default(),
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
    /// and park the stack pointer at the top of SRAM. Each peripheral resets
    /// itself; what survives is documented with the code that clears it.
    pub fn reset_cpu(&mut self) {
        self.carry_cycle_epoch();
        self.data = [0; DATA_END];
        self.pending = 0;
        self.pc = 0;
        self.cycles = 0;
        self.set_sp(SP_RESET);
        self.reset_timers();
        self.reset_adc();
        self.reset_eeprom();
        self.reset_spm();
        self.reset_usart();
        self.reset_spi();
        self.reset_twi();
        // Every pin comes out of reset as a released input.
        self.note_pins();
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
        if addr == SPMCSR {
            self.write_spmcsr(value);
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
        if addr == TIMER1.tcnt_h
            || addr == TIMER1.ocr_a_h
            || addr == TIMER1.ocr_b_h
            || addr == TIMER1.icr_h
        {
            self.t1.hi_temp = value;
            return;
        }
        if addr == TIMER1.tcnt_l
            || addr == TIMER1.ocr_a_l
            || addr == TIMER1.ocr_b_l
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
        if Self::is_pin_register(addr) {
            self.note_pins();
        }
    }

    /// The register file (data `0x00..=0x1F`), borrowed out for the element's
    /// per-step synchronisation.
    pub fn reg(&self, n: usize) -> u8 {
        self.data[n & 0x1F]
    }

    pub fn set_reg(&mut self, n: usize, v: u8) {
        self.data[n & 0x1F] = v;
    }

    /// Execute instructions until `budget` cycles have passed, servicing a
    /// pending interrupt (four cycles: push, clear `I`, vector fetch) before
    /// each instruction whenever the global enable is set. Returns the cycles
    /// actually consumed, which can exceed the budget by one instruction.
    ///
    /// The four cycles of an interrupt response are the chip's clock like any
    /// instruction's: `cycles` counts them and the peripherals tick through
    /// them.
    ///
    /// A caller emulating the RESET line simply stops calling this while the
    /// pin is low.
    ///
    /// A run also ends early, after the instruction or tick that did it, when
    /// a pin set with [`Avr::set_pin_watch`] changes.
    pub fn run(&mut self, budget: u64) -> u64 {
        let mut used = 0u64;
        self.pins.hit = false;
        while used < budget {
            let vector = if self.flag(F_I) {
                self.interrupt_vector()
            } else {
                None
            };
            match vector {
                Some(vector) => {
                    self.clear_irq_source(vector);
                    self.push16(self.pc);
                    self.data[SREG] &= !F_I;
                    self.pc = (vector as u16).wrapping_mul(VECTOR_STRIDE_WORDS);
                    used += 4;
                    self.cycles += 4;
                    self.tick_peripherals();
                }
                None => used += u64::from(self.step()),
            }
            // A pin something outside is watching has moved: hand back
            // control so it can answer ([`Avr::run_attended`]).
            if self.pins.hit {
                self.pins.hit = false;
                break;
            }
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
            || self.spm_ready_irq(v)
            || self.usart_irq(v)
            || self.spi_irq(v)
            || self.twi_irq(v)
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
        let compare = self.compare_outputs();
        self.tick_timers(now);
        if self.compare_outputs() != compare {
            self.note_pins();
        }
        self.tick_adc();
        self.tick_eeprom();
        self.tick_spm();
        self.tick_usart();
        self.tick_spi();
        self.tick_twi();
    }

    /// The level a pin is actually driven to, port latch or timer compare
    /// output. A front-end uses this instead of reading `PORTx` so PWM shows
    /// up on the wire.
    pub fn pin_level(&self, port: usize, bit: u8) -> bool {
        if (port, bit) == (2, 1) {
            if let Some(level) = self.txd_level() {
                return level;
            }
        }
        match self.timer_pin_level(port, bit) {
            Some(level) => level,
            None => self.read_data(DATA_PORT[port]) & (1 << bit) != 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avr::testutil::*;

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
        assert_eq!(
            avr.irq_pending() & (1 << 3),
            1 << 3,
            "the line stays pending"
        );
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
}
