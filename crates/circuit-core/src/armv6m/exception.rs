// SPDX-License-Identifier: GPL-2.0-or-later
//! The ARMv6-M exception model and the System Control Space.
//!
//! Sources: ARM DDI 0419E §B1.5 (exception numbers, priorities, entry,
//! return, `EXC_RETURN`, `WFI`/`WFE` wake-up), §B3.2 (SCB), §B3.3 (SysTick),
//! §B3.4 (NVIC); Cortex-M0+ TRM (ARM DDI 0484C) §4 for the implemented
//! options: 32 external interrupts, two priority bits (the top two of each
//! priority byte), VTOR present, CPUID 0x410C_C601.
//!
//! Model choices:
//!
//! * External interrupt lines are level-sensitive: a line that is high pends
//!   its interrupt whenever the interrupt is not active, so a peripheral that
//!   still asserts its line when the handler returns is taken again, and
//!   clearing the pending bit while the line is high has no lasting effect.
//! * Tail-chaining and late arrival are not modelled as optimisations: a
//!   return followed by another entry stacks and unstacks again. What
//!   software sees is the same; only the cycle count differs.
//! * Exception entry and return take [`ENTRY_CYCLES`] and
//!   [`RETURN_CYCLES`] cycles (the TRM's interrupt latency of 15 cycles).
//! * A fault while stacking or unstacking locks the core up.
//! * SysTick counts the core clock whatever CLKSOURCE says.

use super::{Bus, Core, Stop, Wait, Width};

pub const EXC_NMI: u32 = 2;
pub const EXC_HARDFAULT: u32 = 3;
pub const EXC_SVCALL: u32 = 11;
pub const EXC_PENDSV: u32 = 14;
pub const EXC_SYSTICK: u32 = 15;
/// External interrupt n is exception 16 + n.
pub const EXC_IRQ0: u32 = 16;
const N_EXC: usize = 48;

/// The System Control Space.
pub const SCS_BASE: u32 = 0xE000_E000;
pub const SCS_END: u32 = 0xE000_F000;

const SYST_CSR: u32 = 0xE000_E010;
const SYST_RVR: u32 = 0xE000_E014;
const SYST_CVR: u32 = 0xE000_E018;
const SYST_CALIB: u32 = 0xE000_E01C;
const NVIC_ISER: u32 = 0xE000_E100;
const NVIC_ICER: u32 = 0xE000_E180;
const NVIC_ISPR: u32 = 0xE000_E200;
const NVIC_ICPR: u32 = 0xE000_E280;
const NVIC_IPR0: u32 = 0xE000_E400;
const NVIC_IPR7: u32 = 0xE000_E41C;
const CPUID: u32 = 0xE000_ED00;
const ICSR: u32 = 0xE000_ED04;
const VTOR: u32 = 0xE000_ED08;
const AIRCR: u32 = 0xE000_ED0C;
const SCR: u32 = 0xE000_ED10;
const CCR: u32 = 0xE000_ED14;
const SHPR2: u32 = 0xE000_ED1C;
const SHPR3: u32 = 0xE000_ED20;
const SHCSR: u32 = 0xE000_ED24;
const MPU_TYPE: u32 = 0xE000_ED90;
const MPU_RASR: u32 = 0xE000_EDA0;

/// Cortex-M0+ r0p1 (TRM table 4-6; the RP2040 datasheet's CPUID reset value).
pub const CPUID_VALUE: u32 = 0x410C_C601;
/// CCR is read-only on ARMv6-M: STKALIGN and UNALIGN_TRP are fixed at one.
const CCR_VALUE: u32 = 1 << 9 | 1 << 3;
/// Eight MPU regions (RP2040 datasheet, MPU_TYPE reset value).
const MPU_TYPE_VALUE: u32 = 0x0000_0800;
const SCR_SLEEPONEXIT: u32 = 1 << 1;
const SCR_SEVONPEND: u32 = 1 << 4;

/// Interrupt latency: 15 cycles to enter, and about as many to return.
pub const ENTRY_CYCLES: u32 = 15;
pub const RETURN_CYCLES: u32 = 15;

/// "Lower than any configurable priority": Thread mode's execution
/// priority with nothing active.
const THREAD_PRIORITY: i32 = 4;

/// Pending, active and enabled state for every exception, the priorities,
/// VTOR and SCR.
#[derive(Clone, Debug)]
pub(crate) struct Exceptions {
    /// Bit n: exception n is pending.
    pub pending: u64,
    /// Bit n: exception n is active.
    pub active: u64,
    /// NVIC enables, bit n for IRQn.
    pub enabled: u32,
    /// The interrupt lines' levels, bit n for IRQn.
    pub lines: u32,
    /// Priority levels 0..=3 of the configurable exceptions (the top two bits
    /// of each priority byte).
    prio: [u8; N_EXC],
    pub vtor: u32,
    scr: u32,
    /// The MPU's registers are stored; nothing is protected.
    mpu: [u32; 5],
}

impl Default for Exceptions {
    fn default() -> Self {
        Exceptions {
            pending: 0,
            active: 0,
            enabled: 0,
            lines: 0,
            prio: [0; N_EXC],
            vtor: 0,
            scr: 0,
            mpu: [MPU_TYPE_VALUE, 0, 0, 0, 0],
        }
    }
}

impl Exceptions {
    /// Whether anything might need attention before the next instruction:
    /// a line that has not pended yet, or a pending exception that can be
    /// taken once priorities allow.
    #[inline]
    pub fn may_have_work(&self) -> bool {
        let irq_pending = (self.pending >> EXC_IRQ0) as u32;
        let irq_active = (self.active >> EXC_IRQ0) as u32;
        self.lines & !irq_active & !irq_pending != 0 || self.pending & self.enabled_mask() != 0
    }

    /// Exceptions that can be taken when pending: the system ones always, an
    /// interrupt when the NVIC enables it.
    fn enabled_mask(&self) -> u64 {
        (u64::from(self.enabled) << EXC_IRQ0) | 0xFFFF
    }

    /// An exception's priority: fixed for NMI and HardFault, 0..=3 for the rest.
    pub fn priority(&self, e: u32) -> i32 {
        match e {
            EXC_NMI => -2,
            EXC_HARDFAULT => -1,
            _ => i32::from(self.prio[e as usize]),
        }
    }

    /// The pending, enabled exception that would be taken next: the highest
    /// priority, then the lowest number.
    fn best_pending(&self) -> Option<u32> {
        let mut cand = self.pending & self.enabled_mask();
        let mut best: Option<(i32, u32)> = None;
        while cand != 0 {
            let e = cand.trailing_zeros();
            cand &= cand - 1;
            let p = self.priority(e);
            if best.map_or(true, |(bp, _)| p < bp) {
                best = Some((p, e));
            }
        }
        best.map(|(_, e)| e)
    }

    /// The execution priority from active exceptions alone.
    fn active_priority(&self) -> i32 {
        let mut act = self.active;
        let mut p = THREAD_PRIORITY;
        while act != 0 {
            let e = act.trailing_zeros();
            act &= act - 1;
            p = p.min(self.priority(e));
        }
        p
    }

    fn set_priority_byte(&mut self, e: usize, byte: u32) {
        if e < N_EXC {
            self.prio[e] = (byte >> 6 & 3) as u8;
        }
    }

    fn priority_byte(&self, e: usize) -> u32 {
        u32::from(self.prio[e]) << 6
    }
}

/// The SysTick timer (B3.3), evaluated lazily from the cycle count.
#[derive(Clone, Debug, Default)]
pub struct SysTick {
    enable: bool,
    tickint: bool,
    clksource: bool,
    countflag: bool,
    rvr: u32,
    /// The counter held `base_value` at cycle `base`.
    base_value: u32,
    base: u64,
    /// Zero crossings up to this cycle have been accounted for.
    checked: u64,
}

impl SysTick {
    /// The counter's value at `now`.
    pub fn value(&self, now: u64) -> u32 {
        if !self.enable {
            return self.base_value;
        }
        let k = now.saturating_sub(self.base);
        let v0 = u64::from(self.base_value);
        if k <= v0 {
            (v0 - k) as u32
        } else if self.rvr == 0 {
            0
        } else {
            let period = u64::from(self.rvr) + 1;
            self.rvr - ((k - v0 - 1) % period) as u32
        }
    }

    /// The first cycle after `after` at which the counter steps from 1 to 0.
    fn next_zero(&self, after: u64) -> Option<u64> {
        if !self.enable {
            return None;
        }
        let v0 = u64::from(self.base_value);
        let first = self.base + v0;
        if v0 > 0 && first > after {
            return Some(first);
        }
        if self.rvr == 0 {
            return None;
        }
        let period = u64::from(self.rvr) + 1;
        // Zeros at first + n * period for n >= 1.
        let n = if after < first + period {
            1
        } else {
            (after - first) / period + 1
        };
        Some(first + n * period)
    }

    /// Account for zero crossings up to `now`; true when one happened and
    /// TICKINT asks for the exception.
    fn update(&mut self, now: u64) -> bool {
        if now <= self.checked {
            return false;
        }
        let hit = self.next_zero(self.checked).is_some_and(|z| z <= now);
        self.checked = now;
        if hit {
            self.countflag = true;
        }
        hit && self.tickint
    }

    /// Restart the lazy evaluation from the value at `now`.
    fn rebase(&mut self, now: u64) {
        self.base_value = self.value(now);
        self.base = now;
        self.checked = now;
    }

    fn csr(&self) -> u32 {
        (self.countflag as u32) << 16
            | (self.clksource as u32) << 2
            | (self.tickint as u32) << 1
            | self.enable as u32
    }

    /// The cycle at which SysTick next wants attention.
    pub fn next_event(&self) -> Option<u64> {
        self.next_zero(self.checked)
    }
}

impl Core {
    /// Bring SysTick up to `now`, pending its exception if it wrapped.
    pub fn sync_systick(&mut self, now: u64) {
        if self.systick.update(now) {
            self.exc.pending |= 1 << EXC_SYSTICK;
        }
    }

    /// The execution priority (B1.5.4): the highest active priority, boosted
    /// to 0 by PRIMASK.
    pub fn execution_priority(&self) -> i32 {
        let p = self.exc.active_priority();
        if self.primask {
            p.min(0)
        } else {
            p
        }
    }

    /// Latch the interrupt lines, then take the exception that is due, if
    /// any, or end a wait that one would end. Returns the cycles an entry
    /// took.
    pub(super) fn check_exceptions<B: Bus>(&mut self, bus: &mut B) -> Option<u32> {
        let irq_active = (self.exc.active >> EXC_IRQ0) as u32;
        let irq_pending = (self.exc.pending >> EXC_IRQ0) as u32;
        let newly = self.exc.lines & !irq_active & !irq_pending;
        if newly != 0 {
            self.exc.pending |= u64::from(newly) << EXC_IRQ0;
            if self.exc.scr & SCR_SEVONPEND != 0 {
                self.event = true;
                if self.wait == Wait::Event {
                    self.wait = Wait::None;
                    self.event = false;
                }
            }
        }
        let e = self.exc.best_pending()?;
        let p = self.exc.priority(e);
        if p < self.execution_priority() {
            let ret = self.r[15];
            self.enter_exception(bus, e, ret);
            return Some(ENTRY_CYCLES);
        }
        // WFI and WFE wake for an exception that would preempt were PRIMASK
        // clear (B1.5.18, B1.5.19); execution resumes after the instruction.
        if self.wait != Wait::None && p < self.exc.active_priority() {
            self.wait = Wait::None;
        }
        None
    }

    /// Exception entry (B1.5.6, PushStack and ExceptionTaken).
    pub(super) fn enter_exception<B: Bus>(&mut self, bus: &mut B, e: u32, ret: u32) {
        let sp = self.r[13];
        let align = sp & 4 != 0;
        let frame = sp.wrapping_sub(0x20) & !4;
        let xpsr = self.xpsr() | (align as u32) << 9;
        let words = [
            self.r[0], self.r[1], self.r[2], self.r[3], self.r[12], self.r[14], ret, xpsr,
        ];
        for (i, &w) in words.iter().enumerate() {
            if bus.write(frame + 4 * i as u32, Width::Word, w).is_err() {
                self.stop = Some(Stop::Lockup(ret));
                return;
            }
        }
        self.r[13] = frame;
        self.r[14] = if self.ipsr != 0 {
            0xFFFF_FFF1
        } else if self.spsel {
            0xFFFF_FFFD
        } else {
            0xFFFF_FFF9
        };
        self.set_mode(e, false);
        self.exc.pending &= !(1 << e);
        self.exc.active |= 1 << e;
        self.wait = Wait::None;
        match bus.read(self.exc.vtor.wrapping_add(4 * e), Width::Word) {
            Ok(v) => self.r[15] = v & !1,
            Err(_) => self.stop = Some(Stop::Lockup(ret)),
        }
    }

    /// Exception return (B1.5.8): `exc_return` was written to the PC in
    /// Handler mode. Returns the cycles taken.
    pub(super) fn exception_return<B: Bus>(&mut self, bus: &mut B, exc_return: u32) -> u32 {
        let (to_thread, use_psp) = match exc_return & 0xF {
            0x1 => (false, false),
            0x9 => (true, false),
            0xD => (true, true),
            _ => {
                // An illegal EXC_RETURN is an INVPC UsageFault, which
                // escalates to HardFault on ARMv6-M.
                let pc = self.r[15];
                self.take_fault(bus, pc);
                return ENTRY_CYCLES;
            }
        };
        self.exc.active &= !(1 << self.ipsr);
        let frame = if use_psp { self.psp() } else { self.msp() };
        let mut w = [0u32; 8];
        for (i, slot) in w.iter_mut().enumerate() {
            match bus.read(frame.wrapping_add(4 * i as u32), Width::Word) {
                Ok(v) => *slot = v,
                Err(_) => {
                    self.stop = Some(Stop::Lockup(frame));
                    return RETURN_CYCLES;
                }
            }
        }
        let xpsr = w[7];
        let sp = frame.wrapping_add(0x20) | (xpsr >> 9 & 1) << 2;
        if to_thread {
            self.set_mode(0, use_psp);
        } else {
            self.set_mode(xpsr & 0x3F, false);
        }
        self.r[13] = sp;
        self.r[0] = w[0];
        self.r[1] = w[1];
        self.r[2] = w[2];
        self.r[3] = w[3];
        self.r[12] = w[4];
        self.r[14] = w[5];
        self.r[15] = w[6] & !1;
        self.set_apsr(xpsr);
        if to_thread && self.exc.scr & SCR_SLEEPONEXIT != 0 {
            self.wait = Wait::Interrupt;
        }
        RETURN_CYCLES
    }

    /// A fault at the instruction at `pc`: HardFault, or lockup when
    /// HardFault or NMI is already running (B1.5.15).
    pub(super) fn take_fault<B: Bus>(&mut self, bus: &mut B, pc: u32) {
        if self.execution_priority() < 0 {
            self.stop = Some(Stop::Lockup(pc));
            return;
        }
        self.enter_exception(bus, EXC_HARDFAULT, pc);
    }

    /// `SVC`: taken at once if its priority allows, otherwise escalated to
    /// HardFault (B1.5.14). `next` is the instruction after the SVC.
    pub(super) fn supervisor_call<B: Bus>(&mut self, bus: &mut B, pc: u32, next: u32) {
        if self.exc.priority(EXC_SVCALL) < self.execution_priority() {
            self.enter_exception(bus, EXC_SVCALL, next);
        } else {
            self.take_fault(bus, pc);
        }
    }

    /// A System Control Space register as software reads it.
    pub(super) fn scs_read(&mut self, reg: u32, now: u64) -> u32 {
        match reg {
            SYST_CSR => {
                self.sync_systick(now);
                let v = self.systick.csr();
                self.systick.countflag = false;
                v
            }
            SYST_CVR => self.systick.value(now),
            _ => self.scs_peek(reg),
        }
    }

    /// A System Control Space register without read side effects.
    pub(super) fn scs_peek(&self, reg: u32) -> u32 {
        let x = &self.exc;
        match reg {
            SYST_CSR => self.systick.csr(),
            SYST_RVR => self.systick.rvr,
            SYST_CVR => self.systick.base_value,
            SYST_CALIB => 0,
            NVIC_ISER | NVIC_ICER => x.enabled,
            NVIC_ISPR | NVIC_ICPR => (x.pending >> EXC_IRQ0) as u32,
            NVIC_IPR0..=NVIC_IPR7 => {
                let first = EXC_IRQ0 as usize + (reg - NVIC_IPR0) as usize;
                (0..4).fold(0, |v, k| v | x.priority_byte(first + k) << (8 * k))
            }
            CPUID => CPUID_VALUE,
            ICSR => {
                let pending_vec = x.best_pending().unwrap_or(0);
                let irq_pending = x.pending >> EXC_IRQ0 != 0;
                let bit = |e: u32| (x.pending >> e & 1) as u32;
                bit(EXC_NMI) << 31
                    | bit(EXC_PENDSV) << 28
                    | bit(EXC_SYSTICK) << 26
                    | (irq_pending as u32) << 22
                    | pending_vec << 12
                    | self.ipsr
            }
            VTOR => x.vtor,
            AIRCR => 0xFA05_0000,
            SCR => x.scr,
            CCR => CCR_VALUE,
            SHPR2 => x.priority_byte(EXC_SVCALL as usize) << 24,
            SHPR3 => {
                x.priority_byte(EXC_SYSTICK as usize) << 24
                    | x.priority_byte(EXC_PENDSV as usize) << 16
            }
            SHCSR => (x.pending >> EXC_SVCALL & 1) as u32 * (1 << 15),
            MPU_TYPE..=MPU_RASR => x.mpu[((reg - MPU_TYPE) / 4) as usize],
            _ => 0,
        }
    }

    /// A System Control Space register write.
    pub(super) fn scs_write(&mut self, reg: u32, v: u32, now: u64) {
        if (SYST_CSR..=SYST_CVR).contains(&reg) {
            self.systick_changed = true;
        }
        match reg {
            SYST_CSR => {
                self.sync_systick(now);
                self.systick.rebase(now);
                self.systick.enable = v & 1 != 0;
                self.systick.tickint = v & 2 != 0;
                self.systick.clksource = v & 4 != 0;
            }
            SYST_RVR => {
                self.sync_systick(now);
                self.systick.rebase(now);
                self.systick.rvr = v & 0x00FF_FFFF;
            }
            SYST_CVR => {
                // Any write clears the counter and COUNTFLAG.
                self.sync_systick(now);
                self.systick.rebase(now);
                self.systick.base_value = 0;
                self.systick.countflag = false;
            }
            NVIC_ISER => self.exc.enabled |= v,
            NVIC_ICER => self.exc.enabled &= !v,
            NVIC_ISPR => self.exc.pending |= u64::from(v) << EXC_IRQ0,
            NVIC_ICPR => self.exc.pending &= !(u64::from(v) << EXC_IRQ0),
            NVIC_IPR0..=NVIC_IPR7 => {
                let first = EXC_IRQ0 as usize + (reg - NVIC_IPR0) as usize;
                for k in 0..4 {
                    self.exc.set_priority_byte(first + k, v >> (8 * k) & 0xFF);
                }
            }
            ICSR => {
                if v & 1 << 31 != 0 {
                    self.exc.pending |= 1 << EXC_NMI;
                }
                if v & 1 << 28 != 0 {
                    self.exc.pending |= 1 << EXC_PENDSV;
                } else if v & 1 << 27 != 0 {
                    self.exc.pending &= !(1 << EXC_PENDSV);
                }
                if v & 1 << 26 != 0 {
                    self.exc.pending |= 1 << EXC_SYSTICK;
                } else if v & 1 << 25 != 0 {
                    self.exc.pending &= !(1 << EXC_SYSTICK);
                }
            }
            VTOR => self.exc.vtor = v & 0xFFFF_FF00,
            AIRCR => {
                if v >> 16 == 0x05FA && v & 1 << 2 != 0 {
                    self.reset_requested = true;
                }
            }
            SCR => self.exc.scr = v & (SCR_SLEEPONEXIT | 1 << 2 | SCR_SEVONPEND),
            SHPR2 => self.exc.set_priority_byte(EXC_SVCALL as usize, v >> 24),
            SHPR3 => {
                self.exc.set_priority_byte(EXC_SYSTICK as usize, v >> 24);
                self.exc
                    .set_priority_byte(EXC_PENDSV as usize, v >> 16 & 0xFF);
            }
            // MPU_TYPE is read-only.
            reg if (MPU_TYPE + 4..=MPU_RASR).contains(&reg) => {
                self.exc.mpu[((reg - MPU_TYPE) / 4) as usize] = v;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::super::*;
    use super::*;

    #[test]
    fn systick_counts_down_and_reloads() {
        let mut t = SysTick {
            rvr: 4,
            ..Default::default()
        };
        t.enable = true;
        // Enabled at cycle 100 with the counter at 2.
        t.base = 100;
        t.base_value = 2;
        t.checked = 100;
        assert_eq!(t.value(100), 2);
        assert_eq!(t.value(101), 1);
        assert_eq!(t.value(102), 0, "1 -> 0 at cycle 102");
        assert_eq!(t.value(103), 4, "then reload from RVR");
        assert_eq!(t.value(107), 0, "period RVR + 1 = 5");
        assert_eq!(t.value(108), 4);
        assert_eq!(t.next_zero(100), Some(102));
        assert_eq!(t.next_zero(102), Some(107));
        assert_eq!(t.next_zero(106), Some(107));
        assert_eq!(t.next_zero(107), Some(112));
        assert_eq!(t.next_zero(200), Some(202), "102 + 20 * 5");
    }

    #[test]
    fn systick_from_zero_waits_a_full_period() {
        let t = SysTick {
            enable: true,
            rvr: 9,
            ..Default::default()
        };
        assert_eq!(t.value(0), 0);
        assert_eq!(t.value(1), 9);
        assert_eq!(t.next_zero(0), Some(10));
    }

    #[test]
    fn systick_exception_is_pended_through_the_registers() {
        let mut c = Core::new();
        // RVR = 99, CVR cleared, CSR = ENABLE | TICKINT | CLKSOURCE at cycle 0.
        c.scs_write(SYST_RVR, 99, 0);
        c.scs_write(SYST_CVR, 0, 0);
        c.scs_write(SYST_CSR, 7, 0);
        assert_eq!(c.systick.next_event(), Some(100));
        c.sync_systick(99);
        assert_eq!(c.exc.pending & 1 << EXC_SYSTICK, 0);
        c.sync_systick(100);
        assert_ne!(c.exc.pending & 1 << EXC_SYSTICK, 0);
        assert_eq!(c.scs_read(SYST_CSR, 100) >> 16, 1, "COUNTFLAG");
        assert_eq!(c.scs_read(SYST_CSR, 100) >> 16, 0, "cleared by the read");
        assert_eq!(
            c.scs_read(SYST_CVR, 150),
            50,
            "loaded 99 at 101, 49 cycles later"
        );
    }

    #[test]
    fn nvic_registers_round_trip() {
        let mut c = Core::new();
        c.scs_write(NVIC_ISER, 0b1010, 0);
        c.scs_write(NVIC_ICER, 0b0010, 0);
        assert_eq!(c.scs_peek(NVIC_ISER), 0b1000);
        c.scs_write(NVIC_ISPR, 1 << 5, 0);
        assert_eq!(c.scs_peek(NVIC_ICPR), 1 << 5);
        // IRQ5 is byte 1 of IPR1; only bits 7:6 exist.
        c.scs_write(NVIC_IPR0 + 4, 0xFFFF_FFFF, 0);
        assert_eq!(c.scs_peek(NVIC_IPR0 + 4), 0xC0C0_C0C0);
        assert_eq!(c.exc.priority(16 + 5), 3);
        assert_eq!(c.scs_peek(CPUID), 0x410C_C601);
        c.scs_write(VTOR, 0x1000_01FF, 0);
        assert_eq!(c.scs_peek(VTOR), 0x1000_0100);
        c.scs_write(SHPR3, 0x8040_0000, 0);
        assert_eq!(c.exc.priority(EXC_SYSTICK), 2);
        assert_eq!(c.exc.priority(EXC_PENDSV), 1);
    }

    /// Vector table at RAM_BASE, handlers at RAM_BASE + 0x200 + 0x10 * n.
    fn vectored() -> (Core, Ram) {
        let mut ram = Ram::new();
        ram.put32(RAM_BASE, RAM_BASE + 0x8000);
        for e in 1..48u32 {
            ram.put32(RAM_BASE + 4 * e, RAM_BASE + 0x200 + 0x10 * e + 1);
        }
        let mut c = Core::new();
        c.reset(&mut ram, RAM_BASE).unwrap();
        (c, ram)
    }

    #[test]
    fn interrupt_entry_stacks_eight_words_and_return_unstacks_them() {
        let (mut c, mut ram) = vectored();
        c.r = [
            0,
            1,
            2,
            3,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            12,
            RAM_BASE + 0x8000,
            14,
            RAM_BASE + 0x100,
        ];
        c.n = true;
        c.c = true;
        c.set_irq_lines(1 << 3);
        c.scs_write(NVIC_ISER, 1 << 3, 0);
        let cycles = c.step(&mut ram);
        assert_eq!(cycles, ENTRY_CYCLES);
        let sp = RAM_BASE + 0x8000 - 0x20;
        assert_eq!(c.r[13], sp);
        assert_eq!(c.pc(), RAM_BASE + 0x200 + 0x10 * 19);
        assert_eq!(c.ipsr(), 19);
        assert_eq!(c.r[14], 0xFFFF_FFF9, "return to Thread mode on MSP");
        let stacked: Vec<u32> = (0..8).map(|i| ram.get32(sp + 4 * i)).collect();
        assert_eq!(
            stacked,
            vec![0, 1, 2, 3, 12, 14, RAM_BASE + 0x100, 0xA100_0000]
        );
        // The line is still high but IRQ3 is active: not pended again.
        c.set_irq_lines(0);
        c.r[0] = 99;
        c.exception_return(&mut ram, 0xFFFF_FFF9);
        assert_eq!(c.r[0], 0);
        assert_eq!(c.r[13], RAM_BASE + 0x8000);
        assert_eq!(c.pc(), RAM_BASE + 0x100);
        assert_eq!(c.ipsr(), 0);
        assert!(c.n && c.c && !c.z && !c.v);
    }

    #[test]
    fn entry_realigns_the_stack_to_eight_bytes_and_return_undoes_it() {
        let (mut c, mut ram) = vectored();
        c.r[13] = RAM_BASE + 0x8000 - 4;
        c.r[15] = RAM_BASE + 0x100;
        c.exc.pending |= 1 << EXC_PENDSV;
        c.step(&mut ram);
        // 0x...7FFC - 0x20 = 0x...7FDC, bit 2 cleared: 0x...7FD8.
        let sp = RAM_BASE + 0x7FD8;
        assert_eq!(c.r[13], sp);
        assert_eq!(ram.get32(sp + 28) & 1 << 9, 1 << 9, "stacked xPSR bit 9");
        c.exception_return(&mut ram, 0xFFFF_FFF9);
        assert_eq!(c.r[13], RAM_BASE + 0x8000 - 4);
    }

    #[test]
    fn a_level_line_pends_again_after_return_while_high() {
        let (mut c, mut ram) = vectored();
        c.r[15] = RAM_BASE + 0x100;
        c.scs_write(NVIC_ISER, 1, 0);
        c.set_irq_lines(1);
        c.step(&mut ram);
        assert_eq!(c.ipsr(), 16);
        c.exception_return(&mut ram, 0xFFFF_FFF9);
        assert_eq!(c.ipsr(), 0);
        c.step(&mut ram);
        assert_eq!(c.ipsr(), 16, "taken again");
    }

    #[test]
    fn priorities_decide_preemption_and_ties_go_to_the_lower_number() {
        let (mut c, mut ram) = vectored();
        c.r[15] = RAM_BASE + 0x100;
        c.scs_write(NVIC_ISER, 0b111, 0);
        // IRQ0 priority 2, IRQ1 priority 1, IRQ2 priority 1.
        c.scs_write(NVIC_IPR0, 0x0040_4080, 0);
        c.set_irq_lines(0b111);
        c.step(&mut ram);
        assert_eq!(c.ipsr(), 17, "IRQ1: priority 1, lower number than IRQ2");
        c.step(&mut ram);
        assert_eq!(c.ipsr(), 17, "IRQ2 has the same priority: no preemption");
        // The handler quietens IRQ1's source before returning.
        c.set_irq_lines(0b101);
        c.exception_return(&mut ram, 0xFFFF_FFF9);
        c.step(&mut ram);
        assert_eq!(c.ipsr(), 18);
    }

    #[test]
    fn primask_holds_off_interrupts_but_not_nmi() {
        let (mut c, mut ram) = vectored();
        c.r[15] = RAM_BASE + 0x100;
        c.primask = true;
        c.scs_write(NVIC_ISER, 1, 0);
        c.set_irq_lines(1);
        ram.put16(RAM_BASE + 0x100, 0xBF00); // nop
        c.step(&mut ram);
        assert_eq!(c.ipsr(), 0);
        c.scs_write(ICSR, 1 << 31, 0);
        c.step(&mut ram);
        assert_eq!(c.ipsr(), EXC_NMI);
    }

    #[test]
    fn handler_mode_returns_to_handler_and_psp_threads_stack_on_psp() {
        let (mut c, mut ram) = vectored();
        c.r[15] = RAM_BASE + 0x100;
        c.set_psp(RAM_BASE + 0x6000);
        c.set_mode(0, true);
        c.exc.pending |= 1 << EXC_PENDSV;
        c.step(&mut ram);
        assert_eq!(c.r[14], 0xFFFF_FFFD);
        assert_eq!(
            c.psp(),
            RAM_BASE + 0x6000 - 0x20,
            "frame on the process stack"
        );
        assert_eq!(c.r[13], RAM_BASE + 0x8000, "the handler runs on MSP");
        // NMI preempts PendSV: nested entry stacks on MSP.
        c.exc.pending |= 1 << EXC_NMI;
        c.step(&mut ram);
        assert_eq!(c.r[14], 0xFFFF_FFF1);
        assert_eq!(c.r[13], RAM_BASE + 0x8000 - 0x20);
        c.exception_return(&mut ram, 0xFFFF_FFF1);
        assert_eq!(c.ipsr(), EXC_PENDSV);
        c.exception_return(&mut ram, 0xFFFF_FFFD);
        assert_eq!(c.ipsr(), 0);
        assert_eq!(c.r[13], RAM_BASE + 0x6000, "back on PSP");
    }

    #[test]
    fn a_fault_inside_hardfault_locks_up() {
        let (mut c, mut ram) = vectored();
        c.r[15] = RAM_BASE + 0x100;
        c.take_fault(&mut ram, RAM_BASE + 0x100);
        assert_eq!(c.ipsr(), EXC_HARDFAULT);
        c.take_fault(&mut ram, RAM_BASE + 0x234);
        assert_eq!(c.stop(), Some(Stop::Lockup(RAM_BASE + 0x234)));
        assert_eq!(c.step(&mut ram), 0);
    }

    #[test]
    fn wfi_wakes_for_a_masked_interrupt_without_taking_it() {
        let (mut c, mut ram) = vectored();
        c.r[15] = RAM_BASE + 0x100;
        c.primask = true;
        c.wait = Wait::Interrupt;
        c.scs_write(NVIC_ISER, 1, 0);
        assert_eq!(c.step(&mut ram), 0, "nothing pending: still waiting");
        c.set_irq_lines(1);
        ram.put16(RAM_BASE + 0x100, 0xBF00); // nop
        c.step(&mut ram);
        assert_eq!(c.wait, Wait::None);
        assert_eq!(c.ipsr(), 0, "PRIMASK still holds it off");
        assert_eq!(c.pc(), RAM_BASE + 0x102, "execution resumed");
    }

    #[test]
    fn sevonpend_wakes_wfe_for_a_disabled_interrupt() {
        let (mut c, mut ram) = vectored();
        c.r[15] = RAM_BASE + 0x100;
        c.wait = Wait::Event;
        c.set_irq_lines(1);
        c.step(&mut ram);
        assert_eq!(c.wait, Wait::Event, "disabled and no SEVONPEND");
        c.set_irq_lines(0);
        c.scs_write(NVIC_ICPR, 1, 0);
        c.scs_write(SCR, SCR_SEVONPEND, 0);
        c.set_irq_lines(1);
        ram.put16(RAM_BASE + 0x100, 0xBF00);
        c.step(&mut ram);
        assert_eq!(c.wait, Wait::None);
    }

    #[test]
    fn svc_with_primask_set_escalates_to_hardfault() {
        let (mut c, mut ram) = vectored();
        c.primask = true;
        c.supervisor_call(&mut ram, RAM_BASE + 0x100, RAM_BASE + 0x102);
        assert_eq!(c.ipsr(), EXC_HARDFAULT);
        assert_eq!(ram.get32(c.r[13] + 24), RAM_BASE + 0x100, "the SVC itself");
    }
}
