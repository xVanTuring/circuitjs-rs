// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040 bootrom, reimplemented: no Raspberry Pi binary is loaded.
//!
//! Sources: RP2040 datasheet §2.8 (bootrom contents, the lookup tables at
//! 0x14/0x16/0x18, the function and data codes, the floating-point tables'
//! layout in §2.8.3.2), pico-sdk `pico/bootrom.h`, `bootrom_constants.h`,
//! `pico/bootrom/sf_table.h`. Which entries firmware actually uses was read
//! off `arm-none-eabi-objdump` of arduino-pico 6.1.0 builds: `rom_func_lookup`
//! for L3 (clz32), MS, MC, S4, C4 (memset/memcpy), the flash functions (IF,
//! EX, RE, RP, FC, CX); `rom_data_lookup` for SF and SD, whose 32 entries
//! each are copied whole by `__aeabi_float_init`/`__aeabi_double_init`
//! since the ROM reports version 3.
//!
//! The ROM image is 16 KiB of data: the vector table at 0 (initial stack
//! and handlers), the magic and version at 0x10, the table pointers, the
//! function and data tables, the float and double tables, a copyright
//! string. Every function "address" in them is a trap address in
//! 0x1000..0x2000 holding `bx lr`; when the core is about to execute one,
//! the matching Rust function runs instead (`Rp2040::rom_call`), using the
//! AAPCS registers, and returns to `lr`.

use super::{Halt, Rp2040};
use crate::armv6m::{Bus, Width};

pub const ROM_SIZE: usize = 16 * 1024;
/// The ROM's version byte at 0x13: 3 is the RP2040 B2's.
pub const ROM_VERSION: u8 = 3;
const FUNC_TABLE: usize = 0x100;
const DATA_TABLE: usize = 0x200;
const SF_TABLE: usize = 0x300;
const SD_TABLE: usize = 0x400;
const COPYRIGHT: usize = 0x500;
const GIT_REVISION: usize = 0x580;
/// Trap addresses: function n lives at `TRAP_BASE + 4 * n`.
pub const TRAP_BASE: u32 = 0x1000;
pub const TRAP_END: u32 = 0x2000;

/// Where the bootrom copies boot2: the last 256 bytes of SRAM5 (datasheet
/// §2.8.1.3). boot2 runs on the stack just below its own copy — it pushes
/// a few words, which must not land on its literal pool at the end.
pub const BOOT2_SRAM: u32 = 0x2004_1F00;
pub const BOOTROM_STACK: u32 = BOOT2_SRAM;

/// A two-character table code (`ROM_TABLE_CODE`).
pub const fn code(a: u8, b: u8) -> u16 {
    (b as u16) << 8 | a as u16
}

/// Every function the model's ROM has, in trap-address order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RomFn {
    Reset,
    Nmi,
    HardFault,
    TableLookup,
    Popcount32,
    Reverse32,
    Clz32,
    Ctz32,
    Memset,
    Memset4,
    Memcpy,
    Memcpy44,
    ConnectInternalFlash,
    FlashExitXip,
    FlashRangeErase,
    FlashRangeProgram,
    FlashFlushCache,
    FlashEnterCmdXip,
    ResetUsbBoot,
    DebugTrampoline,
    DebugTrampolineEnd,
    WaitForVector,
    /// Floating point: entry n of the SF table.
    Float(u8),
    /// Double precision: entry n of the SD table.
    Double(u8),
}

const FIXED: [RomFn; 22] = [
    RomFn::Reset,
    RomFn::Nmi,
    RomFn::HardFault,
    RomFn::TableLookup,
    RomFn::Popcount32,
    RomFn::Reverse32,
    RomFn::Clz32,
    RomFn::Ctz32,
    RomFn::Memset,
    RomFn::Memset4,
    RomFn::Memcpy,
    RomFn::Memcpy44,
    RomFn::ConnectInternalFlash,
    RomFn::FlashExitXip,
    RomFn::FlashRangeErase,
    RomFn::FlashRangeProgram,
    RomFn::FlashFlushCache,
    RomFn::FlashEnterCmdXip,
    RomFn::ResetUsbBoot,
    RomFn::DebugTrampoline,
    RomFn::DebugTrampolineEnd,
    RomFn::WaitForVector,
];
/// Float traps follow the fixed ones, then double traps.
const FLOAT_TRAPS: u32 = FIXED.len() as u32;
const DOUBLE_TRAPS: u32 = FLOAT_TRAPS + 32;

impl RomFn {
    fn index(self) -> u32 {
        match self {
            RomFn::Float(n) => FLOAT_TRAPS + u32::from(n),
            RomFn::Double(n) => DOUBLE_TRAPS + u32::from(n),
            f => FIXED.iter().position(|&g| g == f).unwrap_or(0) as u32,
        }
    }

    /// The trap address (without the Thumb bit).
    pub fn addr(self) -> u32 {
        TRAP_BASE + 4 * self.index()
    }

    /// The function a trap address stands for.
    pub fn at(addr: u32) -> Option<RomFn> {
        if !(TRAP_BASE..TRAP_END).contains(&addr) || addr & 3 != 0 {
            return None;
        }
        let i = (addr - TRAP_BASE) / 4;
        if let Some(&f) = FIXED.get(i as usize) {
            return Some(f);
        }
        if (FLOAT_TRAPS..DOUBLE_TRAPS).contains(&i) {
            return Some(RomFn::Float((i - FLOAT_TRAPS) as u8));
        }
        if (DOUBLE_TRAPS..DOUBLE_TRAPS + 32).contains(&i) {
            return Some(RomFn::Double((i - DOUBLE_TRAPS) as u8));
        }
        None
    }
}

/// The function table (datasheet table 176 and §2.8.4 onwards).
const FUNCTIONS: [(u16, RomFn); 19] = [
    (code(b'P', b'3'), RomFn::Popcount32),
    (code(b'R', b'3'), RomFn::Reverse32),
    (code(b'L', b'3'), RomFn::Clz32),
    (code(b'T', b'3'), RomFn::Ctz32),
    (code(b'M', b'S'), RomFn::Memset),
    (code(b'S', b'4'), RomFn::Memset4),
    (code(b'M', b'C'), RomFn::Memcpy),
    (code(b'C', b'4'), RomFn::Memcpy44),
    (code(b'I', b'F'), RomFn::ConnectInternalFlash),
    (code(b'E', b'X'), RomFn::FlashExitXip),
    (code(b'R', b'E'), RomFn::FlashRangeErase),
    (code(b'R', b'P'), RomFn::FlashRangeProgram),
    (code(b'F', b'C'), RomFn::FlashFlushCache),
    (code(b'C', b'X'), RomFn::FlashEnterCmdXip),
    (code(b'U', b'B'), RomFn::ResetUsbBoot),
    (code(b'D', b'T'), RomFn::DebugTrampoline),
    (code(b'D', b'E'), RomFn::DebugTrampolineEnd),
    (code(b'W', b'V'), RomFn::WaitForVector),
    (code(b'X', b'X'), RomFn::TableLookup),
];

fn put16(rom: &mut [u8], at: usize, v: u16) {
    rom[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

fn put32(rom: &mut [u8], at: usize, v: u32) {
    rom[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// The 16 KiB ROM image.
pub fn image() -> Vec<u8> {
    let mut rom = vec![0u8; ROM_SIZE];
    // Vector table: initial SP, reset, NMI, HardFault.
    put32(&mut rom, 0x0, BOOTROM_STACK);
    put32(&mut rom, 0x4, RomFn::Reset.addr() | 1);
    put32(&mut rom, 0x8, RomFn::Nmi.addr() | 1);
    put32(&mut rom, 0xC, RomFn::HardFault.addr() | 1);
    // Magic 'M' 'u' 0x01 and the version.
    rom[0x10..0x14].copy_from_slice(&[b'M', b'u', 1, ROM_VERSION]);
    put16(&mut rom, 0x14, FUNC_TABLE as u16);
    put16(&mut rom, 0x16, DATA_TABLE as u16);
    put16(&mut rom, 0x18, (RomFn::TableLookup.addr() | 1) as u16);
    // Function table: (code, address) pairs, zero-terminated. The lookup
    // function itself is not in the real table; its "XX" entry is harmless.
    let mut at = FUNC_TABLE;
    for &(c, f) in &FUNCTIONS[..FUNCTIONS.len() - 1] {
        put16(&mut rom, at, c);
        put16(&mut rom, at + 2, (f.addr() | 1) as u16);
        at += 4;
    }
    // Data table: copyright, git revision, the float and double tables.
    let data = [
        (code(b'C', b'R'), COPYRIGHT),
        (code(b'G', b'R'), GIT_REVISION),
        (code(b'S', b'F'), SF_TABLE),
        (code(b'S', b'D'), SD_TABLE),
    ];
    let mut at = DATA_TABLE;
    for (c, ptr) in data {
        put16(&mut rom, at, c);
        put16(&mut rom, at + 2, ptr as u16);
        at += 4;
    }
    // The float tables: 32 words of function pointers each, with the entry
    // count in the byte two before the table (the SDK asserts on it).
    for (table, fun) in [
        (SF_TABLE, RomFn::Float as fn(u8) -> RomFn),
        (SD_TABLE, RomFn::Double),
    ] {
        rom[table - 2] = 32;
        for n in 0..32u8 {
            put32(&mut rom, table + 4 * n as usize, fun(n).addr() | 1);
        }
    }
    let text = b"circuitjs-rs RP2040 bootrom model (not Raspberry Pi code)\0";
    rom[COPYRIGHT..COPYRIGHT + text.len()].copy_from_slice(text);
    put32(&mut rom, GIT_REVISION, 0);
    // Every trap address holds `bx lr` (0x4770), which is what it does.
    for a in (TRAP_BASE..TRAP_END).step_by(4) {
        put16(&mut rom, a as usize, 0x4770);
    }
    rom
}

/// CRC-32/MPEG-2 (polynomial 0x04C11DB7, initial value all ones, no
/// reflection, no final XOR): what the bootrom checks boot2 with.
pub fn crc32_mpeg2(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in data {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                crc << 1 ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Whether the first 256 bytes of flash are a valid boot2.
pub fn boot2_valid(flash: &[u8]) -> bool {
    flash.len() >= 256
        && crc32_mpeg2(&flash[..252])
            == u32::from_le_bytes([flash[252], flash[253], flash[254], flash[255]])
}

impl Rp2040 {
    fn arg(&self, n: usize) -> u32 {
        self.core.r[n]
    }

    fn peek8(&mut self, f: RomFn, addr: u32) -> Result<u8, Halt> {
        self.bus
            .read(addr, Width::Byte)
            .map(|v| v as u8)
            .map_err(|_| Halt::RomAccessFault {
                function: f.addr(),
                addr,
            })
    }

    fn peek16(&mut self, f: RomFn, addr: u32) -> Result<u16, Halt> {
        self.bus
            .read(addr, Width::Half)
            .map(|v| v as u16)
            .map_err(|_| Halt::RomAccessFault {
                function: f.addr(),
                addr,
            })
    }

    fn poke8(&mut self, f: RomFn, addr: u32, v: u8) -> Result<(), Halt> {
        self.bus
            .write(addr, Width::Byte, v.into())
            .map_err(|_| Halt::RomAccessFault {
                function: f.addr(),
                addr,
            })
    }

    /// Carry out the ROM function whose trap address the core is at, and
    /// return to `lr`. Returns the cycles it took (an estimate of the ROM
    /// code's own run time).
    pub(super) fn rom_call(&mut self, f: RomFn) -> Result<u64, Halt> {
        let cycles = match f {
            RomFn::Float(n) => self.float_call(n)?,
            RomFn::Double(n) => self.double_call(n)?,
            _ => self.fixed_call(f)?,
        };
        let lr = self.core.r[14];
        self.core.r[15] = lr & !1;
        Ok(cycles)
    }

    fn fixed_call(&mut self, f: RomFn) -> Result<u64, Halt> {
        let (a0, a1, a2) = (self.arg(0), self.arg(1), self.arg(2));
        let ret = |core: &mut crate::armv6m::Core, v: u32| core.r[0] = v;
        Ok(match f {
            RomFn::Reset
            | RomFn::Nmi
            | RomFn::HardFault
            | RomFn::DebugTrampoline
            | RomFn::DebugTrampolineEnd
            | RomFn::WaitForVector => return Err(Halt::UnimplementedRom(f.addr())),
            RomFn::TableLookup => {
                // rom_table_lookup(table, code): (code, value) halfword pairs.
                let mut at = a0;
                let mut found = 0;
                loop {
                    let c = self.peek16(f, at)?;
                    if c == 0 {
                        break;
                    }
                    if u32::from(c) == a1 {
                        found = u32::from(self.peek16(f, at + 2)?);
                        break;
                    }
                    at += 4;
                }
                ret(&mut self.core, found);
                20
            }
            RomFn::Popcount32 => {
                ret(&mut self.core, a0.count_ones());
                12
            }
            RomFn::Reverse32 => {
                ret(&mut self.core, a0.reverse_bits());
                12
            }
            RomFn::Clz32 => {
                ret(&mut self.core, a0.leading_zeros());
                10
            }
            RomFn::Ctz32 => {
                ret(&mut self.core, a0.trailing_zeros());
                10
            }
            RomFn::Memset | RomFn::Memset4 => {
                // memset(ptr, c, n) returns ptr; memset4 is the word-aligned
                // form with the same result.
                for k in 0..a2 {
                    self.poke8(f, a0.wrapping_add(k), a1 as u8)?;
                }
                ret(&mut self.core, a0);
                10 + u64::from(a2) / 4
            }
            RomFn::Memcpy | RomFn::Memcpy44 => {
                for k in 0..a2 {
                    let b = self.peek8(f, a1.wrapping_add(k))?;
                    self.poke8(f, a0.wrapping_add(k), b)?;
                }
                ret(&mut self.core, a0);
                10 + u64::from(a2) / 2
            }
            RomFn::ConnectInternalFlash
            | RomFn::FlashExitXip
            | RomFn::FlashFlushCache
            | RomFn::FlashEnterCmdXip => 50,
            RomFn::FlashRangeErase => {
                // flash_range_erase(addr, count, block_size, block_cmd): whole
                // 4 KiB sectors covering [addr, addr + count).
                let start = a0 as usize & !0xFFF;
                let end = (a0 as usize + a1 as usize + 0xFFF) & !0xFFF;
                let flash = &mut self.bus.flash;
                let end = end.min(flash.len());
                if start < end {
                    flash[start..end].fill(0xFF);
                }
                2_000
            }
            RomFn::FlashRangeProgram => {
                // flash_range_program(addr, data, count): NOR programming
                // only clears bits.
                for k in 0..a2 {
                    let b = self.peek8(f, a1.wrapping_add(k))?;
                    if let Some(cell) = self.bus.flash.get_mut(a0 as usize + k as usize) {
                        *cell &= b;
                    }
                }
                1_000 + u64::from(a2) * 4
            }
            RomFn::ResetUsbBoot => return Err(Halt::UsbBoot),
            RomFn::Float(_) | RomFn::Double(_) => unreachable!(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_image_has_the_magic_and_tables_where_the_sdk_looks() {
        let rom = image();
        assert_eq!(&rom[0x10..0x14], &[b'M', b'u', 1, 3]);
        let h = |at: usize| u16::from_le_bytes([rom[at], rom[at + 1]]) as usize;
        let lookup = |table: usize, c: u16| {
            let mut at = table;
            while h(at) != 0 {
                if h(at) == c as usize {
                    return Some(h(at + 2));
                }
                at += 4;
            }
            None
        };
        let funcs = h(0x14);
        let data = h(0x16);
        assert_eq!(h(0x18), RomFn::TableLookup.addr() as usize | 1);
        assert_eq!(
            lookup(funcs, code(b'M', b'C')),
            Some(RomFn::Memcpy.addr() as usize | 1)
        );
        assert_eq!(
            lookup(funcs, code(b'L', b'3')),
            Some(RomFn::Clz32.addr() as usize | 1)
        );
        let sf = lookup(data, code(b'S', b'F')).unwrap();
        assert_eq!(rom[sf - 2], 32, "entry count the SDK asserts on");
        let fsqrt = u32::from_le_bytes(rom[sf + 0x18..sf + 0x1C].try_into().unwrap());
        assert_eq!(RomFn::at(fsqrt & !1), Some(RomFn::Float(6)));
        let sd = lookup(data, code(b'S', b'D')).unwrap();
        let d2f = u32::from_le_bytes(rom[sd + 0x7C..sd + 0x80].try_into().unwrap());
        assert_eq!(RomFn::at(d2f & !1), Some(RomFn::Double(31)));
        // Each trap address holds `bx lr`.
        assert_eq!(h(RomFn::Memset.addr() as usize), 0x4770);
    }

    #[test]
    fn trap_addresses_round_trip() {
        for f in FIXED {
            assert_eq!(RomFn::at(f.addr()), Some(f));
        }
        assert_eq!(RomFn::at(RomFn::Double(5).addr()), Some(RomFn::Double(5)));
        assert_eq!(RomFn::at(TRAP_BASE + 2), None);
        assert!(RomFn::Double(31).addr() < TRAP_END);
    }

    /// Call a fixed ROM function with r0..r3 preset.
    fn call(chip: &mut Rp2040, f: RomFn, regs: &[u32]) -> u32 {
        chip.core.r[..regs.len()].copy_from_slice(regs);
        chip.core.r[14] = 0x2000_0101;
        chip.rom_call(f).unwrap();
        assert_eq!(chip.core.pc(), 0x2000_0100);
        chip.core.r[0]
    }

    #[test]
    fn bit_and_memory_functions() {
        let mut chip = Rp2040::new();
        assert_eq!(call(&mut chip, RomFn::Popcount32, &[0xF0F0]), 8);
        assert_eq!(call(&mut chip, RomFn::Reverse32, &[1]), 0x8000_0000);
        assert_eq!(call(&mut chip, RomFn::Clz32, &[0x0001_0000]), 15);
        assert_eq!(call(&mut chip, RomFn::Ctz32, &[0x0001_0000]), 16);
        assert_eq!(call(&mut chip, RomFn::Clz32, &[0]), 32);
        let (a, b) = (0x2000_1000, 0x2000_2000);
        assert_eq!(call(&mut chip, RomFn::Memset, &[a, 0xAB, 5]), a);
        assert_eq!(chip.bus.read(a + 4, Width::Word), Ok(0xAB));
        assert_eq!(call(&mut chip, RomFn::Memcpy, &[b, a, 3]), b);
        assert_eq!(chip.bus.read(b, Width::Word), Ok(0x00AB_ABAB));
        // The lookup function finds codes in the ROM's own table.
        let memcpy = call(
            &mut chip,
            RomFn::TableLookup,
            &[FUNC_TABLE as u32, code(b'M', b'C').into()],
        );
        assert_eq!(memcpy, RomFn::Memcpy.addr() | 1);
        let none = call(
            &mut chip,
            RomFn::TableLookup,
            &[FUNC_TABLE as u32, code(b'Z', b'Z').into()],
        );
        assert_eq!(none, 0);
        // A bad pointer halts with the function and the address.
        chip.core.r[..3].copy_from_slice(&[0x3000_0000, 0, 1]);
        assert_eq!(
            chip.rom_call(RomFn::Memset),
            Err(Halt::RomAccessFault {
                function: RomFn::Memset.addr(),
                addr: 0x3000_0000
            })
        );
    }

    #[test]
    fn flash_erase_and_program_edit_the_image() {
        let mut chip = Rp2040::new();
        chip.bus.flash[0x1_0000..0x1_0010].fill(0);
        // Erase the sector at 0x10000 (count 4096, block 1 << 16, cmd 0xD8).
        call(
            &mut chip,
            RomFn::FlashRangeErase,
            &[0x1_0000, 4096, 1 << 16, 0xD8],
        );
        assert!(chip.bus.flash[0x1_0000..0x1_1000]
            .iter()
            .all(|&b| b == 0xFF));
        // Program 256 bytes from SRAM: bits can only go from 1 to 0.
        chip.bus
            .write(0x2000_0000, Width::Word, 0x1234_5678)
            .unwrap();
        call(
            &mut chip,
            RomFn::FlashRangeProgram,
            &[0x1_0000, 0x2000_0000, 256],
        );
        assert_eq!(
            &chip.bus.flash[0x1_0000..0x1_0004],
            &[0x78, 0x56, 0x34, 0x12]
        );
        assert_eq!(
            chip.bus.read(0x1001_0000, Width::Word),
            Ok(0x1234_5678),
            "seen through XIP"
        );
    }

    #[test]
    fn boot2_crc_is_crc32_mpeg2() {
        // The standard check value of CRC-32/MPEG-2 over "123456789".
        assert_eq!(crc32_mpeg2(b"123456789"), 0x0376_E6E7);
    }
}
