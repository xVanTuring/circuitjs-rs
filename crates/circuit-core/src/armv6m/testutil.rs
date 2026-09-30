// SPDX-License-Identifier: GPL-2.0-or-later
//! A flat RAM bus and program loader for the core's unit tests. The
//! instruction halfwords in the tests are what `arm-none-eabi-as` (GCC 16.1
//! from arduino-pico 6.1.0, `-mcpu=cortex-m0plus`) produced for the assembly
//! quoted beside them, not hand-encoded.

use super::*;

/// The test RAM, where the RP2040's SRAM starts.
pub(crate) const RAM_BASE: u32 = 0x2000_0000;
pub(crate) const RAM_SIZE: usize = 0x1_0000;
/// Where [`thumb`] puts the program.
pub(crate) const CODE: u32 = RAM_BASE + 0x400;
/// The initial main stack pointer.
pub(crate) const STACK_TOP: u32 = RAM_BASE + 0x8000;

/// A flat little-endian RAM window; everything outside it faults.
pub(crate) struct Ram {
    pub bytes: Vec<u8>,
    pub now: u64,
}

impl Ram {
    pub fn new() -> Self {
        Ram {
            bytes: vec![0; RAM_SIZE],
            now: 0,
        }
    }

    fn index(&self, addr: u32, width: Width) -> Result<usize, BusFault> {
        let off = addr.wrapping_sub(RAM_BASE) as usize;
        if off + width as usize <= self.bytes.len() {
            Ok(off)
        } else {
            Err(BusFault)
        }
    }

    pub fn put16(&mut self, addr: u32, v: u16) {
        let i = (addr - RAM_BASE) as usize;
        self.bytes[i..i + 2].copy_from_slice(&v.to_le_bytes());
    }

    pub fn put32(&mut self, addr: u32, v: u32) {
        let i = (addr - RAM_BASE) as usize;
        self.bytes[i..i + 4].copy_from_slice(&v.to_le_bytes());
    }

    pub fn get32(&self, addr: u32) -> u32 {
        let i = (addr - RAM_BASE) as usize;
        u32::from_le_bytes(self.bytes[i..i + 4].try_into().unwrap())
    }
}

impl Bus for Ram {
    fn read(&mut self, addr: u32, width: Width) -> Result<u32, BusFault> {
        let i = self.index(addr, width)?;
        let mut v = 0u32;
        for k in (0..width as usize).rev() {
            v = (v << 8) | self.bytes[i + k] as u32;
        }
        Ok(v)
    }

    fn write(&mut self, addr: u32, width: Width, value: u32) -> Result<(), BusFault> {
        let i = self.index(addr, width)?;
        for k in 0..width as usize {
            self.bytes[i + k] = (value >> (8 * k)) as u8;
        }
        Ok(())
    }

    fn now(&self) -> u64 {
        self.now
    }
}

/// A core out of reset with `code` at [`CODE`]: the vector table at
/// `RAM_BASE` points every exception at its own handler address,
/// `RAM_BASE + 0x200 + 0x10 * n` (Thumb bit set), and the stack at
/// [`STACK_TOP`].
pub(crate) fn thumb(code: &[u16]) -> (Core, Ram) {
    let mut ram = Ram::new();
    ram.put32(RAM_BASE, STACK_TOP);
    ram.put32(RAM_BASE + 4, CODE + 1);
    for e in 2..48u32 {
        ram.put32(RAM_BASE + 4 * e, RAM_BASE + 0x200 + 0x10 * e + 1);
    }
    for (i, &h) in code.iter().enumerate() {
        ram.put16(CODE + 2 * i as u32, h);
    }
    let mut c = Core::new();
    c.reset(&mut ram, RAM_BASE).unwrap();
    (c, ram)
}

/// Where the handler for exception `e` starts in a [`thumb`] program.
pub(crate) fn handler(e: u32) -> u32 {
    RAM_BASE + 0x200 + 0x10 * e
}

/// Run `code` with `regs` preset (register, value) for `steps` steps.
pub(crate) fn run(code: &[u16], regs: &[(usize, u32)], steps: usize) -> (Core, Ram) {
    let (mut c, mut ram) = thumb(code);
    for &(r, v) in regs {
        c.r[r] = v;
    }
    for _ in 0..steps {
        c.step(&mut ram);
    }
    (c, ram)
}
