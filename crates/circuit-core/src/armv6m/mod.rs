// SPDX-License-Identifier: GPL-2.0-or-later
//! An ARMv6-M processor (the Cortex-M0+ of the RP2040): the Thumb instruction
//! set, the exception model, and the core-local System Control Space (NVIC,
//! SysTick, SCB).
//!
//! This is **not** a port of CircuitJS1, which has no microcontroller. The
//! normative source is the *ARMv6-M Architecture Reference Manual* (ARM DDI
//! 0419E): chapter A6 for the instruction encodings and their pseudocode,
//! chapter B1 for the exception model, B3 for the System Control Space. The
//! implementation options the RP2040 chose (32 external interrupts, two
//! priority bits, VTOR, SysTick) come from the *Cortex-M0+ Technical Reference
//! Manual* (ARM DDI 0484C) and the RP2040 datasheet §2.4.
//!
//! The core knows nothing about a particular chip: memory and peripherals sit
//! behind the [`Bus`] trait, and interrupt lines arrive from outside through
//! [`Core::set_irq_lines`]. The SCS (0xE000_E000..0xE000_F000) is answered
//! here, before the bus sees the access, because on the RP2040 each core has
//! its own.
//!
//! # Time
//!
//! [`Core::step`] returns how many clock cycles the instruction (or the
//! exception entry) took, from the Cortex-M0+ TRM's instruction timings
//! (§3.3: one cycle for data processing, two for loads, stores and taken
//! branches, three for `BL`, `1 + N` for multiple loads and stores). The
//! host keeps the clock; SysTick reads it through [`Bus::now`].
//!
//! # Reproducibility
//!
//! Integer arithmetic only, no clock of its own, no randomness.
//!
//! # Layout
//!
//! | module | contents |
//! |---|---|
//! | `thumb` | the 16-bit and 32-bit Thumb decoder and executor |
//! | `exception` | NVIC, SCB, SysTick registers; exception entry and return |

mod exception;
mod thumb;

#[cfg(test)]
pub(crate) mod testutil;

pub use exception::{SysTick, EXC_HARDFAULT, EXC_NMI, EXC_PENDSV, EXC_SVCALL, EXC_SYSTICK};

/// The size of one bus access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    Byte = 1,
    Half = 2,
    Word = 4,
}

/// A bus access nothing answered. The core turns it into a HardFault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BusFault;

/// Memory and peripherals as a core sees them: little-endian, 32-bit
/// addressed. Accesses are naturally aligned (the core faults misaligned
/// ones before they get here).
pub trait Bus {
    fn read(&mut self, addr: u32, width: Width) -> Result<u32, BusFault>;
    fn write(&mut self, addr: u32, width: Width, value: u32) -> Result<(), BusFault>;

    /// Fetch one 16-bit instruction half. A bus can give code memory a
    /// faster path than a general read.
    fn fetch16(&mut self, addr: u32) -> Result<u16, BusFault> {
        self.read(addr, Width::Half).map(|v| v as u16)
    }

    /// The core's clock: cycles since power-on. SysTick counts it.
    fn now(&self) -> u64 {
        0
    }
}

/// What a waiting core waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// Running.
    None,
    /// `WFI` (or sleep-on-exit): until an exception could be taken.
    Interrupt,
    /// `WFE`: until an event or an exception could be taken.
    Event,
}

/// Why a core stopped for good (until reset).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// A fault while HardFault or NMI was active (B1.5.15): the core stops
    /// executing, as the silicon's lockup state does. The address is where
    /// the second fault happened.
    Lockup(u32),
}

/// One ARMv6-M processor.
pub struct Core {
    /// R0..R15. `r[13]` is the stack pointer in use (MSP or PSP); `r[15]` is
    /// the address of the next instruction to execute.
    pub r: [u32; 16],
    /// The stack pointer not in use: PSP while MSP is active, MSP otherwise.
    other_sp: u32,
    n: bool,
    z: bool,
    c: bool,
    v: bool,
    /// IPSR: the active exception's number, 0 in Thread mode.
    ipsr: u32,
    primask: bool,
    /// CONTROL.SPSEL: Thread mode uses PSP.
    spsel: bool,
    /// CONTROL.nPRIV. Stored; this model does not restrict unprivileged code.
    npriv: bool,
    /// The event register `WFE` consumes.
    event: bool,
    pub wait: Wait,
    stop: Option<Stop>,
    pub(crate) exc: exception::Exceptions,
    pub systick: SysTick,
    /// Set by a write of SYSRESETREQ to AIRCR, for the host to act on.
    pub reset_requested: bool,
    /// Set whenever software writes a SysTick register, so a host caching
    /// [`SysTick::next_event`] knows to look again.
    pub systick_changed: bool,
    /// Instructions retired since reset (for throughput measurements).
    pub retired: u64,
}

impl Default for Core {
    fn default() -> Self {
        Self::new()
    }
}

impl Core {
    /// A core before its reset sequence: everything zero, Thread mode,
    /// privileged, on MSP. The host then calls [`Core::reset`] or sets the
    /// registers itself.
    pub fn new() -> Self {
        Core {
            r: [0; 16],
            other_sp: 0,
            n: false,
            z: false,
            c: false,
            v: false,
            ipsr: 0,
            primask: false,
            spsel: false,
            npriv: false,
            event: false,
            wait: Wait::None,
            stop: None,
            exc: exception::Exceptions::default(),
            systick: SysTick::default(),
            reset_requested: false,
            systick_changed: false,
            retired: 0,
        }
    }

    /// Take the reset exception: load MSP from `vtor` and PC from the next
    /// word (B1.5.5, TakeReset), with VTOR pointing there.
    pub fn reset<B: Bus>(&mut self, bus: &mut B, vtor: u32) -> Result<(), BusFault> {
        *self = Core::new();
        self.exc.vtor = vtor;
        let sp = bus.read(vtor, Width::Word)?;
        let pc = bus.read(vtor.wrapping_add(4), Width::Word)?;
        self.r[13] = sp & !3;
        self.r[14] = 0xFFFF_FFFF;
        self.r[15] = pc & !1;
        Ok(())
    }

    pub fn stop(&self) -> Option<Stop> {
        self.stop
    }

    pub fn pc(&self) -> u32 {
        self.r[15]
    }

    /// Whether the core is in Handler mode.
    pub fn in_handler(&self) -> bool {
        self.ipsr != 0
    }

    pub fn ipsr(&self) -> u32 {
        self.ipsr
    }

    pub fn primask(&self) -> bool {
        self.primask
    }

    /// The main stack pointer, whichever is in use.
    pub fn msp(&self) -> u32 {
        if self.psp_active() {
            self.other_sp
        } else {
            self.r[13]
        }
    }

    pub fn psp(&self) -> u32 {
        if self.psp_active() {
            self.r[13]
        } else {
            self.other_sp
        }
    }

    fn psp_active(&self) -> bool {
        self.spsel && self.ipsr == 0
    }

    pub fn set_msp(&mut self, v: u32) {
        if self.psp_active() {
            self.other_sp = v & !3;
        } else {
            self.r[13] = v & !3;
        }
    }

    pub fn set_psp(&mut self, v: u32) {
        if self.psp_active() {
            self.r[13] = v & !3;
        } else {
            self.other_sp = v & !3;
        }
    }

    /// Change mode or SPSEL, swapping the banked stack pointer when the one
    /// in use changes.
    fn set_mode(&mut self, ipsr: u32, spsel: bool) {
        let was = self.psp_active();
        self.ipsr = ipsr;
        self.spsel = spsel;
        if was != self.psp_active() {
            std::mem::swap(&mut self.r[13], &mut self.other_sp);
        }
    }

    /// APSR's flags as xPSR bits 31..28.
    pub fn apsr(&self) -> u32 {
        (self.n as u32) << 31
            | (self.z as u32) << 30
            | (self.c as u32) << 29
            | (self.v as u32) << 28
    }

    /// Set N, Z, C, V from xPSR bits 31..28 (a host function that returns
    /// its result in the flags, as some ROM routines do, uses this).
    pub fn set_apsr(&mut self, v: u32) {
        self.n = v & 1 << 31 != 0;
        self.z = v & 1 << 30 != 0;
        self.c = v & 1 << 29 != 0;
        self.v = v & 1 << 28 != 0;
    }

    /// xPSR as MRS reads it (the T bit reads as zero) and exception entry
    /// stacks it (with T set).
    pub fn xpsr(&self) -> u32 {
        self.apsr() | self.ipsr | 1 << 24
    }

    /// The level of each external interrupt line (bit n is IRQn). A line
    /// held high pends its interrupt, again after its handler returns.
    pub fn set_irq_lines(&mut self, lines: u32) {
        self.exc.lines = lines;
    }

    /// Signal an event from outside (the other core's `SEV`).
    pub fn send_event(&mut self) {
        self.event = true;
        if self.wait == Wait::Event {
            self.wait = Wait::None;
            self.event = false;
        }
    }

    /// Execute one instruction, or enter the exception that is due. Returns
    /// the cycles taken; 0 while the core waits or has stopped.
    pub fn step<B: Bus>(&mut self, bus: &mut B) -> u32 {
        if self.stop.is_some() {
            return 0;
        }
        if self.exc.may_have_work() {
            if let Some(cycles) = self.check_exceptions(bus) {
                return cycles;
            }
        }
        if self.wait != Wait::None {
            return 0;
        }
        self.retired += 1;
        self.execute(bus)
    }

    /// Read memory as an instruction does: the SCS here, the rest on the bus.
    fn load<B: Bus>(&mut self, bus: &mut B, addr: u32, width: Width) -> Result<u32, BusFault> {
        if addr & (width as u32 - 1) != 0 {
            return Err(BusFault);
        }
        if (exception::SCS_BASE..exception::SCS_END).contains(&addr) {
            let now = bus.now();
            let v = self.scs_read(addr & !3, now);
            let shift = (addr & 3) * 8;
            return Ok(match width {
                Width::Word => v,
                Width::Half => (v >> shift) & 0xFFFF,
                Width::Byte => (v >> shift) & 0xFF,
            });
        }
        bus.read(addr, width)
    }

    fn store<B: Bus>(
        &mut self,
        bus: &mut B,
        addr: u32,
        width: Width,
        value: u32,
    ) -> Result<(), BusFault> {
        if addr & (width as u32 - 1) != 0 {
            return Err(BusFault);
        }
        if (exception::SCS_BASE..exception::SCS_END).contains(&addr) {
            let now = bus.now();
            let reg = addr & !3;
            let v = match width {
                Width::Word => value,
                _ => {
                    // Sub-word writes to the SCS: the NVIC priority bytes
                    // are the only registers software writes this way.
                    let shift = (addr & 3) * 8;
                    let mask = if width == Width::Half { 0xFFFF } else { 0xFF } << shift;
                    (self.scs_peek(reg) & !mask) | ((value << shift) & mask)
                }
            };
            self.scs_write(reg, v, now);
            return Ok(());
        }
        bus.write(addr, width, value)
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;

    #[test]
    fn reset_loads_msp_and_pc_from_the_vector_table() {
        let mut ram = Ram::new();
        ram.put32(RAM_BASE, 0x2000_1004);
        ram.put32(RAM_BASE + 4, RAM_BASE + 0x101);
        let mut c = Core::new();
        c.reset(&mut ram, RAM_BASE).unwrap();
        assert_eq!(c.r[13], 0x2000_1004);
        assert_eq!(c.msp(), 0x2000_1004);
        assert_eq!(c.pc(), RAM_BASE + 0x100, "the Thumb bit is dropped");
        assert_eq!(c.r[14], 0xFFFF_FFFF);
        assert!(!c.in_handler());
    }

    #[test]
    fn misaligned_word_loads_fault() {
        let mut ram = Ram::new();
        let mut c = Core::new();
        assert_eq!(c.load(&mut ram, RAM_BASE + 2, Width::Word), Err(BusFault));
        assert_eq!(c.load(&mut ram, RAM_BASE + 1, Width::Half), Err(BusFault));
        assert!(c.load(&mut ram, RAM_BASE + 3, Width::Byte).is_ok());
    }

    #[test]
    fn banked_stack_pointers_follow_spsel_in_thread_mode_only() {
        let mut c = Core::new();
        c.r[13] = 0x100;
        c.set_psp(0x200);
        assert_eq!(c.msp(), 0x100);
        c.set_mode(0, true);
        assert_eq!(c.r[13], 0x200, "thread mode with SPSEL runs on PSP");
        c.set_mode(15, false);
        assert_eq!(c.r[13], 0x100, "handler mode always runs on MSP");
        assert_eq!(c.psp(), 0x200);
    }
}
