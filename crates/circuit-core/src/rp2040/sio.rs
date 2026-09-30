// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040's single-cycle I/O block (datasheet §2.3.1): GPIO output and
//! output-enable registers with their set/clear/xor aliases, the per-core
//! hardware dividers, the inter-core FIFOs, the 32 spinlocks, `CPUID`.
//! Register offsets from pico-sdk `hardware/regs/sio.h`.
//!
//! Model choices:
//!
//! * The divider's result is ready at once; the chip needs 8 cycles, and
//!   the SDK waits them out before reading, so software cannot tell. Division
//!   by zero gives what the datasheet documents (§2.3.1.5): the remainder is
//!   the dividend, the quotient all ones unsigned, or −1/+1 signed by the
//!   dividend's sign.
//! * The interpolators keep their registers but do not compute (nothing the
//!   Arduino core uses touches them); reads of their results give zero.
//! * `GPIO_IN` comes from the pad bank ([`super::gpio`]), handed in on reads.

use std::collections::VecDeque;

/// Where SIO sits.
pub const SIO_BASE: u32 = 0xD000_0000;
const FIFO_DEPTH: usize = 8;

/// One core's divider.
#[derive(Clone, Copy, Debug, Default)]
struct Divider {
    dividend: u32,
    divisor: u32,
    quotient: u32,
    remainder: u32,
    dirty: bool,
}

impl Divider {
    fn divide(&mut self, signed: bool) {
        let (n, d) = (self.dividend, self.divisor);
        (self.quotient, self.remainder) = if d == 0 {
            let q = if !signed {
                u32::MAX
            } else if (n as i32) < 0 {
                1
            } else {
                u32::MAX
            };
            (q, n)
        } else if signed {
            let (n, d) = (n as i32, d as i32);
            (n.wrapping_div(d) as u32, n.wrapping_rem(d) as u32)
        } else {
            (n / d, n % d)
        };
        self.dirty = true;
    }
}

/// Per-core SIO state.
#[derive(Clone, Debug, Default)]
struct PerCore {
    div: Divider,
    /// The interpolators' 32 registers (0x80..0x100), stored.
    interp: [u32; 32],
    /// FIFO_ST's sticky WOF (write when full) and ROE (read when empty).
    wof: bool,
    roe: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Sio {
    pub gpio_out: u32,
    pub gpio_oe: u32,
    hi_out: u32,
    hi_oe: u32,
    spinlocks: u32,
    cores: [PerCore; 2],
    /// `fifo[n]` holds words on their way to core n.
    fifo: [VecDeque<u32>; 2],
}

impl Sio {
    /// A register read by core `core`; `gpio_in` is what the pads read.
    pub fn read(&mut self, core: usize, off: u32, gpio_in: u32) -> Option<u32> {
        let other = core ^ 1;
        let c = &mut self.cores[core];
        Some(match off {
            0x000 => core as u32,
            0x004 => gpio_in,
            // QSPI pins: SS high (deselected), data lines low.
            0x008 => 1 << 1,
            0x010 => self.gpio_out,
            0x020 => self.gpio_oe,
            0x030 => self.hi_out,
            0x040 => self.hi_oe,
            0x050 => {
                (!self.fifo[core].is_empty()) as u32
                    | ((self.fifo[other].len() < FIFO_DEPTH) as u32) << 1
                    | (c.wof as u32) << 2
                    | (c.roe as u32) << 3
            }
            0x058 => match self.fifo[core].pop_front() {
                Some(v) => v,
                None => {
                    c.roe = true;
                    0
                }
            },
            0x05C => self.spinlocks,
            0x060 | 0x068 => c.div.dividend,
            0x064 | 0x06C => c.div.divisor,
            0x070 => {
                c.div.dirty = false;
                c.div.quotient
            }
            0x074 => c.div.remainder,
            // DIV_CSR: READY, and DIRTY since the last quotient read.
            0x078 => 1 | (c.div.dirty as u32) << 1,
            0x080..=0x0FC => c.interp[((off - 0x80) / 4) as usize],
            0x100..=0x17C => {
                // Reading a spinlock claims it: the lock's bit if it was
                // free, zero if another reader holds it.
                let bit = 1 << ((off - 0x100) / 4);
                if self.spinlocks & bit != 0 {
                    0
                } else {
                    self.spinlocks |= bit;
                    bit
                }
            }
            _ => return None,
        })
    }

    /// A register write by core `core`. Returns whether the GPIO outputs or
    /// enables may have changed.
    pub fn write(&mut self, core: usize, off: u32, v: u32) -> Option<bool> {
        let other = core ^ 1;
        const MASK: u32 = 0x3FFF_FFFF;
        let c = &mut self.cores[core];
        match off {
            0x010 => self.gpio_out = v & MASK,
            0x014 => self.gpio_out |= v & MASK,
            0x018 => self.gpio_out &= !v,
            0x01C => self.gpio_out ^= v & MASK,
            0x020 => self.gpio_oe = v & MASK,
            0x024 => self.gpio_oe |= v & MASK,
            0x028 => self.gpio_oe &= !v,
            0x02C => self.gpio_oe ^= v & MASK,
            0x030 => self.hi_out = v & 0x3F,
            0x034 => self.hi_out |= v & 0x3F,
            0x038 => self.hi_out &= !v,
            0x03C => self.hi_out ^= v & 0x3F,
            0x040 => self.hi_oe = v & 0x3F,
            0x044 => self.hi_oe |= v & 0x3F,
            0x048 => self.hi_oe &= !v,
            0x04C => self.hi_oe ^= v & 0x3F,
            0x050 => {
                // Writing FIFO_ST clears the sticky error flags.
                c.wof = false;
                c.roe = false;
            }
            0x054 => {
                if self.fifo[other].len() < FIFO_DEPTH {
                    self.fifo[other].push_back(v);
                } else {
                    c.wof = true;
                }
            }
            0x060 => {
                c.div.dividend = v;
                c.div.divide(false);
            }
            0x064 => {
                c.div.divisor = v;
                c.div.divide(false);
            }
            0x068 => {
                c.div.dividend = v;
                c.div.divide(true);
            }
            0x06C => {
                c.div.divisor = v;
                c.div.divide(true);
            }
            // Writing the results restores a saved divider state.
            0x070 => {
                c.div.quotient = v;
                c.div.dirty = true;
            }
            0x074 => {
                c.div.remainder = v;
                c.div.dirty = true;
            }
            0x080..=0x0FC => c.interp[((off - 0x80) / 4) as usize] = v,
            0x100..=0x17C => self.spinlocks &= !(1 << ((off - 0x100) / 4)),
            _ => return None,
        }
        Some(off < 0x030)
    }

    /// SIO_IRQ_PROCn: the core's FIFO has data, or an error flag is set.
    pub fn irq(&self, core: usize) -> bool {
        let c = &self.cores[core];
        !self.fifo[core].is_empty() || c.wof || c.roe
    }

    /// Push a word into core `core`'s receive FIFO from outside (the other
    /// core's model); false when full.
    pub fn push_to(&mut self, core: usize, v: u32) -> bool {
        if self.fifo[core].len() < FIFO_DEPTH {
            self.fifo[core].push_back(v);
            true
        } else {
            false
        }
    }

    /// Take a word core `core` sent to the other core.
    pub fn pop_from(&mut self, core: usize) -> Option<u32> {
        self.fifo[core ^ 1].pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpio_aliases_set_clear_and_toggle() {
        let mut s = Sio::default();
        s.write(0, 0x014, 0b1010);
        s.write(0, 0x018, 0b0010);
        s.write(0, 0x01C, 0b0011);
        // 0b1010, clear 0b0010 -> 0b1000, toggle 0b0011 -> 0b1011.
        assert_eq!(s.gpio_out, 0b1011);
        s.write(0, 0x024, 1 << 25);
        assert_eq!(s.read(0, 0x020, 0), Some(1 << 25));
        assert_eq!(s.read(1, 0x000, 0), Some(1), "CPUID");
        assert_eq!(s.read(0, 0x004, 0x55), Some(0x55), "GPIO_IN from the pads");
    }

    #[test]
    fn the_divider_gives_quotient_and_remainder() {
        let mut s = Sio::default();
        // Unsigned 100 / 7 = 14 r 2.
        s.write(0, 0x060, 100);
        s.write(0, 0x064, 7);
        assert_eq!(s.read(0, 0x078, 0), Some(3), "ready and dirty");
        assert_eq!(s.read(0, 0x074, 0), Some(2));
        assert_eq!(s.read(0, 0x070, 0), Some(14));
        assert_eq!(
            s.read(0, 0x078, 0),
            Some(1),
            "the quotient read clears DIRTY"
        );
        // Signed -7 / 2 = -3 r -1 (C truncation).
        s.write(0, 0x068, -7i32 as u32);
        s.write(0, 0x06C, 2);
        assert_eq!(s.read(0, 0x070, 0), Some(-3i32 as u32));
        assert_eq!(s.read(0, 0x074, 0), Some(-1i32 as u32));
        // Each core has its own divider.
        assert_eq!(s.read(1, 0x070, 0), Some(0));
        // Division by zero.
        s.write(0, 0x068, -5i32 as u32);
        s.write(0, 0x06C, 0);
        assert_eq!(s.read(0, 0x070, 0), Some(1));
        assert_eq!(s.read(0, 0x074, 0), Some(-5i32 as u32));
        s.write(0, 0x060, 5);
        s.write(0, 0x064, 0);
        assert_eq!(s.read(0, 0x070, 0), Some(u32::MAX));
        // i32::MIN / -1 wraps rather than trapping.
        s.write(0, 0x068, i32::MIN as u32);
        s.write(0, 0x06C, u32::MAX);
        assert_eq!(s.read(0, 0x070, 0), Some(i32::MIN as u32));
    }

    #[test]
    fn spinlocks_are_claimed_by_reading_and_freed_by_writing() {
        let mut s = Sio::default();
        assert_eq!(s.read(0, 0x100 + 4 * 5, 0), Some(1 << 5));
        assert_eq!(s.read(1, 0x100 + 4 * 5, 0), Some(0), "already held");
        assert_eq!(s.read(0, 0x05C, 0), Some(1 << 5));
        s.write(0, 0x100 + 4 * 5, 0);
        assert_eq!(s.read(0, 0x05C, 0), Some(0));
    }

    #[test]
    fn fifos_carry_words_between_cores_with_sticky_errors() {
        let mut s = Sio::default();
        assert_eq!(s.read(0, 0x050, 0), Some(0b10), "empty, room to write");
        for k in 0..9 {
            s.write(0, 0x054, k);
        }
        assert_eq!(
            s.read(0, 0x050, 0),
            Some(0b100),
            "full, and one write overflowed"
        );
        assert_eq!(s.read(1, 0x050, 0).unwrap() & 1, 1, "core 1 has data");
        assert!(s.irq(1));
        assert_eq!(s.read(1, 0x058, 0), Some(0));
        assert_eq!(s.pop_from(0), Some(1), "the host can drain it too");
        s.write(0, 0x050, 0);
        assert!(!s.irq(0));
        s.read(0, 0x058, 0);
        assert!(s.irq(0), "reading an empty FIFO sets ROE");
    }
}
