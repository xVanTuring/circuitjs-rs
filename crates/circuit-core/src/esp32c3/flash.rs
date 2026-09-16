// SPDX-License-Identifier: GPL-2.0-or-later
//! The SPI flash contents and the cache MMU that maps them into the CPU's
//! address space.
//!
//! Register layout and field meanings are from ESP-IDF 5.5:
//! `soc/esp32c3/include/soc/ext_mem_defs.h` (`SOC_MMU_ENTRY_NUM`,
//! `SOC_MMU_INVALID`, `SOC_MMU_VALID_VAL_MASK`, `SOC_MMU_VADDR_MASK`) and
//! `hal/esp32c3/include/hal/mmu_ll.h`: 128 entries of four bytes each at
//! `DR_REG_MMU_TABLE`, one per 64 KiB page of *linear* address. The
//! instruction window (0x4200_0000) and the data window (0x3C00_0000) share
//! the table — the linear address is the virtual address masked to its low
//! 23 bits — which is why an application image leaves its read-only data
//! and its code on different pages.
//!
//! The cache itself is not modelled: a mapped byte is read straight out of
//! the flash array, and nothing distinguishes a cache hit from a miss.

/// One MMU page.
pub const PAGE_SIZE: usize = 0x1_0000;
/// `SOC_MMU_ENTRY_NUM`.
pub const MMU_ENTRIES: usize = 128;
/// `SOC_MMU_INVALID`: set in an entry that maps nothing.
pub const MMU_INVALID: u32 = 1 << 8;
/// `SOC_MMU_VALID_VAL_MASK`: the flash page number.
pub const MMU_PAGE_MASK: u32 = 0xFF;
/// `SOC_MMU_VADDR_MASK`.
pub const MMU_VADDR_MASK: u32 = 0x7F_FFFF;

/// The default flash size of an "ESP32C3 Dev Module": 4 MiB.
pub const DEFAULT_FLASH_SIZE: usize = 4 << 20;

/// Erased NOR flash reads all ones.
pub const ERASED: u8 = 0xFF;

pub struct Mmu {
    entries: [u32; MMU_ENTRIES],
}

impl Default for Mmu {
    fn default() -> Self {
        Mmu {
            entries: [MMU_INVALID; MMU_ENTRIES],
        }
    }
}

impl Mmu {
    /// The entry covering a virtual address in either flash window.
    pub fn entry_index(vaddr: u32) -> usize {
        ((vaddr & MMU_VADDR_MASK) >> 16) as usize
    }

    /// Entry `i` as software reads it from `DR_REG_MMU_TABLE + 4 * i`.
    pub fn entry(&self, i: usize) -> u32 {
        self.entries[i]
    }

    /// A software write: only the page number and the invalid bit are
    /// stored.
    pub fn set_entry(&mut self, i: usize, v: u32) {
        self.entries[i] = v & (MMU_INVALID | MMU_PAGE_MASK);
    }

    /// Point the pages covering `vaddr..vaddr + len` at flash starting from
    /// `flash_offset`, the way the bootloader maps an image segment: both
    /// ends are widened to page boundaries, and the offset within a page is
    /// the same on both sides.
    pub fn map(&mut self, vaddr: u32, flash_offset: usize, len: usize) {
        let first = Self::entry_index(vaddr);
        let pages = ((vaddr as usize & (PAGE_SIZE - 1)) + len).div_ceil(PAGE_SIZE);
        let page0 = flash_offset / PAGE_SIZE;
        for k in 0..pages {
            self.set_entry(first + k, (page0 + k) as u32);
        }
    }

    /// The flash offset behind a virtual address, if its page is mapped.
    pub fn translate(&self, vaddr: u32) -> Option<usize> {
        let e = self.entries[Self::entry_index(vaddr)];
        if e & MMU_INVALID != 0 {
            return None;
        }
        Some((e & MMU_PAGE_MASK) as usize * PAGE_SIZE + (vaddr as usize & (PAGE_SIZE - 1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_table_maps_nothing() {
        let mmu = Mmu::default();
        assert_eq!(mmu.translate(0x4200_0000), None);
        assert_eq!(mmu.translate(0x3C00_0000), None);
        assert_eq!(mmu.entry(0), MMU_INVALID);
    }

    #[test]
    fn a_segment_maps_whole_pages_keeping_the_offset_within_the_page() {
        let mut mmu = Mmu::default();
        // The layout esptool produces: data at file offset 0x1_0020 + 0x18
        // header, code linked at 0x4200_0020 lands at flash 0x4_0020.
        mmu.map(0x4200_0020, 0x4_0020, 0x2_91CA);
        // 0x20 + 0x2_91CA spills into a third page.
        for (i, page) in [(0, 4), (1, 5), (2, 6)] {
            assert_eq!(mmu.entry(i), page, "entry {i}");
        }
        assert_eq!(mmu.entry(3), MMU_INVALID);
        assert_eq!(mmu.translate(0x4200_0020), Some(0x4_0020));
        assert_eq!(mmu.translate(0x4202_91E9), Some(0x6_91E9));
    }

    #[test]
    fn the_instruction_and_data_windows_share_one_table() {
        let mut mmu = Mmu::default();
        mmu.map(0x3C03_0020, 0x1_0020, 0x100);
        // Entry 3 serves 0x3C03_xxxx and 0x4203_xxxx alike.
        assert_eq!(mmu.translate(0x3C03_1234), Some(0x1_1234));
        assert_eq!(mmu.translate(0x4203_1234), Some(0x1_1234));
    }

    #[test]
    fn software_writes_keep_the_page_number_and_the_invalid_bit_only() {
        let mut mmu = Mmu::default();
        // Bit 8 set, page 0x12, junk above.
        mmu.set_entry(7, 0xFFFF_FF12);
        assert_eq!(mmu.entry(7), 0x112);
        assert_eq!(mmu.translate(0x4207_0000), None);
        mmu.set_entry(7, 0x12);
        assert_eq!(mmu.translate(0x4207_0010), Some(0x12_0010));
    }
}
