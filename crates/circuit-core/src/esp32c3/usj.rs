// SPDX-License-Identifier: GPL-2.0-or-later
//! The USB Serial/JTAG controller, as a host that is always draining it.
//!
//! Register layout and reset values are from
//! `soc/esp32c3/register/soc/usb_serial_jtag_reg.h`.
//!
//! Arduino's ESP32-C3 build uses this port as the secondary console
//! (`CONFIG_ESP_CONSOLE_SECONDARY_USB_SERIAL_JTAG`), so start-up code writes
//! log output into it and polls `SERIAL_IN_EP_DATA_FREE` before each chunk.
//! The model behaves as if a USB host were attached and reading: the IN
//! endpoint always has room, `SERIAL_IN_EMPTY` stays raised, and the bytes
//! written are kept apart from the UART console (a sketch's `Serial` is
//! UART0 unless "USB CDC On Boot" is enabled). No data ever arrives from the
//! host, and the JTAG side is not modelled.

pub const BASE: u32 = 0x6004_3000;

pub const EP1: u32 = 0x00;
pub const EP1_CONF: u32 = 0x04;
pub const INT_RAW: u32 = 0x08;
pub const INT_ST: u32 = 0x0C;
pub const INT_ENA: u32 = 0x10;
pub const INT_CLR: u32 = 0x14;
pub const DATE: u32 = 0x80;

/// `SERIAL_IN_EP_DATA_FREE` in `EP1_CONF`.
pub const IN_EP_DATA_FREE: u32 = 1 << 1;
/// `SERIAL_IN_EMPTY_INT_RAW`.
pub const INT_SERIAL_IN_EMPTY: u32 = 1 << 3;

/// Reset values of the registers the header defines.
const RESETS: &[(u32, u32)] = &[
    (0x000, 0x00000000), // EP1
    (0x004, 0x00000002), // EP1_CONF
    (0x008, 0x00000008), // INT_RAW
    (0x00c, 0x00000000), // INT_ST
    (0x010, 0x00000000), // INT_ENA
    (0x014, 0x00000000), // INT_CLR
    (0x018, 0x00004200), // CONF0
    (0x01c, 0x00000000), // TEST
    (0x020, 0x00000044), // JFIFO_ST
    (0x024, 0x00000000), // FRAM_NUM
    (0x028, 0x00000001), // IN_EP0_ST
    (0x02c, 0x00000001), // IN_EP1_ST
    (0x030, 0x00000001), // IN_EP2_ST
    (0x034, 0x00000001), // IN_EP3_ST
    (0x038, 0x00000000), // OUT_EP0_ST
    (0x03c, 0x00000000), // OUT_EP1_ST
    (0x040, 0x00000000), // OUT_EP2_ST
    (0x044, 0x00000000), // MISC_CONF
    (0x048, 0x00000002), // MEM_CONF
    (0x080, 0x02007300), // DATE
];

const SLOTS: usize = (DATE / 4) as usize + 1;

pub struct UsbSerialJtag {
    regs: [u32; SLOTS],
    present: [bool; SLOTS],
    latched: u32,
    sent: Vec<u8>,
}

impl Default for UsbSerialJtag {
    fn default() -> Self {
        let mut u = UsbSerialJtag {
            regs: [0; SLOTS],
            present: [false; SLOTS],
            latched: 0,
            sent: Vec::new(),
        };
        for &(off, v) in RESETS {
            u.regs[(off / 4) as usize] = v;
            u.present[(off / 4) as usize] = true;
        }
        u
    }
}

impl UsbSerialJtag {
    fn raw(&self) -> u32 {
        self.latched | INT_SERIAL_IN_EMPTY
    }

    pub fn irq(&self) -> bool {
        self.raw() & self.regs[(INT_ENA / 4) as usize] != 0
    }

    /// What the program has written to the IN endpoint.
    pub fn take_sent(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.sent)
    }

    pub fn read(&self, off: u32) -> Option<u32> {
        if off % 4 != 0 || off > DATE || !self.present[(off / 4) as usize] {
            return None;
        }
        Some(match off {
            EP1 => 0,
            EP1_CONF => IN_EP_DATA_FREE,
            INT_RAW => self.raw(),
            INT_ST => self.raw() & self.regs[(INT_ENA / 4) as usize],
            INT_CLR => 0,
            _ => self.regs[(off / 4) as usize],
        })
    }

    pub fn write(&mut self, off: u32, v: u32) -> bool {
        if off % 4 != 0 || off > DATE || !self.present[(off / 4) as usize] {
            return false;
        }
        match off {
            EP1 => self.sent.push(v as u8),
            // WR_DONE flushes; the host has already taken everything.
            EP1_CONF | INT_RAW | INT_ST => {}
            INT_CLR => self.latched &= !v,
            _ => self.regs[(off / 4) as usize] = v,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_in_endpoint_always_has_room_and_keeps_what_is_written() {
        let mut u = UsbSerialJtag::default();
        for b in b"boot log" {
            assert_eq!(u.read(EP1_CONF).unwrap() & IN_EP_DATA_FREE, IN_EP_DATA_FREE);
            u.write(EP1, *b as u32);
        }
        u.write(EP1_CONF, 1);
        assert_eq!(u.take_sent(), b"boot log");
    }

    #[test]
    fn serial_in_empty_is_always_raised() {
        let mut u = UsbSerialJtag::default();
        assert!(!u.irq());
        u.write(INT_ENA, INT_SERIAL_IN_EMPTY);
        assert!(u.irq());
        u.write(INT_CLR, INT_SERIAL_IN_EMPTY);
        assert!(u.irq());
        assert_eq!(u.read(DATE), Some(0x0200_7300));
    }
}
