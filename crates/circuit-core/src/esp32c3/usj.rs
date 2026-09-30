// SPDX-License-Identifier: GPL-2.0-or-later
//! The USB Serial/JTAG controller's serial port, with a USB host attached.
//!
//! Register layout and reset values are from
//! `soc/esp32c3/register/soc/usb_serial_jtag_reg.h`; how software drives
//! the port from `hal/esp32c3/include/hal/usb_serial_jtag_ll.h`: write bytes
//! to `EP1` while `SERIAL_IN_EP_DATA_FREE` is set, set `WR_DONE` to hand them
//! to the host, read bytes from `EP1` while `SERIAL_OUT_EP_DATA_AVAIL` is set.
//!
//! Two kinds of software use the port. Arduino's ESP32-C3 build makes it
//! ESP-IDF's secondary console, which writes start-up and panic output into
//! it without interrupts. And Arduino's `HWCDC` (the sketch's `Serial` when
//! "USB CDC On Boot" is enabled) enables `SERIAL_OUT_RECV_PKT` and drives the
//! port from its interrupt; [`UsbSerialJtag::cdc`] reports that it has.
//!
//! The host:
//! * Sends a start-of-frame every millisecond: `FRAM_NUM` counts frames and
//!   `SOF` is raised at each frame until cleared. ESP-IDF's tick hook
//!   (`usb_serial_jtag_sof_tick_hook`) decides the host is connected from it.
//! * Takes a packet as soon as the program hands it over (`WR_DONE`, or 64
//!   bytes, which hand themselves over), taking as long as that transaction
//!   needs on a full-speed bus. Until then the IN endpoint has no room; once
//!   taken it is empty, and `SERIAL_IN_EMPTY` is raised for as long as it
//!   stays empty.
//! * Sends what it is given ([`UsbSerialJtag::receive`]) in packets of up to
//!   64 bytes whenever the OUT endpoint has been read empty, each taking a
//!   transaction's time, and raises `SERIAL_OUT_RECV_PKT` as one arrives.
//!
//! The host never keeps the program waiting for its turn on the bus, which
//! a real one sharing the bus can. There are no bus resets, line-coding
//! requests or JTAG.

use std::collections::VecDeque;

use super::TICKS_PER_SECOND;

pub const BASE: u32 = 0x6004_3000;

pub const EP1: u32 = 0x00;
pub const EP1_CONF: u32 = 0x04;
pub const INT_RAW: u32 = 0x08;
pub const INT_ST: u32 = 0x0C;
pub const INT_ENA: u32 = 0x10;
pub const INT_CLR: u32 = 0x14;
pub const FRAM_NUM: u32 = 0x24;
pub const DATE: u32 = 0x80;

/// `EP1_CONF`: `WR_DONE`, `SERIAL_IN_EP_DATA_FREE`, `SERIAL_OUT_EP_DATA_AVAIL`.
pub const WR_DONE: u32 = 1 << 0;
pub const IN_EP_DATA_FREE: u32 = 1 << 1;
pub const OUT_EP_DATA_AVAIL: u32 = 1 << 2;
/// Interrupt bits (`usb_serial_jtag_ll_intr_t`).
pub const INT_SOF: u32 = 1 << 1;
pub const INT_SERIAL_OUT_RECV_PKT: u32 = 1 << 2;
pub const INT_SERIAL_IN_EMPTY: u32 = 1 << 3;
/// `USB_SERIAL_JTAG_SOF_FRAME_INDEX`, bits 10:0.
const FRAME_INDEX: u64 = 0x7FF;
/// A full-speed frame.
pub const FRAME_TICKS: u64 = TICKS_PER_SECOND / 1000;
/// The endpoints' FIFO size and so the largest packet.
pub const PACKET: usize = 64;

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

fn frame(tick: u64) -> u64 {
    tick / FRAME_TICKS
}

fn next_frame(tick: u64) -> u64 {
    (frame(tick) + 1) * FRAME_TICKS
}

/// How long a full-speed (12 Mbit/s) transaction carrying `n` data bytes
/// takes on the wire: a token (35 bits), a data packet (sync, PID, the data,
/// CRC16 and end of packet: 35 + 8n bits), a handshake (19 bits) and two
/// turnarounds of 8 bits. Bit stuffing is left out.
pub fn transaction_ticks(n: usize) -> u64 {
    let bits = 105 + 8 * n as u64;
    bits * TICKS_PER_SECOND / 12_000_000
}

pub struct UsbSerialJtag {
    regs: [u32; SLOTS],
    present: [bool; SLOTS],
    /// `SERIAL_OUT_RECV_PKT` until cleared.
    latched: u32,
    /// The frame `SOF` was last cleared in.
    sof_cleared: u64,
    /// Bytes written to the IN endpoint, and when the host takes them if
    /// they have been handed over.
    in_fifo: Vec<u8>,
    in_due: Option<u64>,
    /// Bytes the host has taken, until collected.
    sent: Vec<u8>,
    /// Bytes the host has yet to send, the OUT endpoint's packet, and when
    /// the next packet arrives.
    to_send: VecDeque<u8>,
    out_fifo: VecDeque<u8>,
    out_due: Option<u64>,
    cdc: bool,
}

impl Default for UsbSerialJtag {
    fn default() -> Self {
        let mut u = UsbSerialJtag {
            regs: [0; SLOTS],
            present: [false; SLOTS],
            latched: 0,
            sof_cleared: 0,
            in_fifo: Vec::new(),
            in_due: None,
            sent: Vec::new(),
            to_send: VecDeque::new(),
            out_fifo: VecDeque::new(),
            out_due: None,
            cdc: false,
        };
        for &(off, v) in RESETS {
            u.regs[(off / 4) as usize] = v;
            u.present[(off / 4) as usize] = true;
        }
        u
    }
}

impl UsbSerialJtag {
    fn raw(&self, now: u64) -> u32 {
        let mut raw = self.latched;
        if frame(now) > self.sof_cleared {
            raw |= INT_SOF;
        }
        if self.in_fifo.is_empty() && self.in_due.is_none() {
            raw |= INT_SERIAL_IN_EMPTY;
        }
        raw
    }

    fn enabled(&self) -> u32 {
        self.regs[(INT_ENA / 4) as usize]
    }

    pub fn irq(&self, now: u64) -> bool {
        self.raw(now) & self.enabled() != 0
    }

    /// Whether a driver has enabled the receive interrupt: the program uses
    /// the port as a serial port of its own, not only as a log console.
    pub fn cdc(&self) -> bool {
        self.cdc
    }

    /// Bytes for the host to send to the program.
    pub fn receive(&mut self, bytes: &[u8]) {
        self.to_send.extend(bytes);
    }

    /// What the host has taken from the IN endpoint since the last call.
    pub fn take_sent(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.sent)
    }

    /// Everything the program has written that the host has not taken yet,
    /// handed over or not, and the bytes the host has yet to send: what a
    /// reset of the chip leaves on the USB side.
    pub fn carry_over(&mut self, before: UsbSerialJtag) {
        self.sent = before.sent;
        self.sent.extend(before.in_fifo);
        self.to_send = before.to_send;
        self.cdc = before.cdc;
    }

    /// Let the host take and send packets due by `now`.
    pub fn update(&mut self, now: u64) {
        if self.in_due.is_some_and(|due| now >= due) {
            self.sent.append(&mut self.in_fifo);
            self.in_due = None;
        }
        if self.out_fifo.is_empty() && !self.to_send.is_empty() {
            let n = self.to_send.len().min(PACKET);
            let due = *self.out_due.get_or_insert(now + transaction_ticks(n));
            if now >= due {
                self.out_fifo.extend(self.to_send.drain(..n));
                self.latched |= INT_SERIAL_OUT_RECV_PKT;
                self.out_due = None;
            }
        }
    }

    /// The tick of the next packet either way, or of the next start-of-frame
    /// while its interrupt is enabled.
    pub fn next_event(&self, now: u64) -> u64 {
        let mut next = u64::MAX;
        if let Some(due) = self.in_due {
            next = next.min(due);
        }
        if let Some(due) = self.out_due {
            next = next.min(due);
        } else if self.out_fifo.is_empty() && !self.to_send.is_empty() {
            next = now;
        }
        if self.enabled() & INT_SOF != 0 {
            next = next.min(next_frame(now));
        }
        next
    }

    fn hand_over(&mut self, now: u64) {
        if self.in_due.is_none() {
            self.in_due = Some(now + transaction_ticks(self.in_fifo.len()));
        }
    }

    pub fn read(&mut self, off: u32, now: u64) -> Option<u32> {
        if off % 4 != 0 || off > DATE || !self.present[(off / 4) as usize] {
            return None;
        }
        Some(match off {
            EP1 => self.out_fifo.pop_front().map_or(0, u32::from),
            EP1_CONF => {
                let mut v = 0;
                if self.in_due.is_none() && self.in_fifo.len() < PACKET {
                    v |= IN_EP_DATA_FREE;
                }
                if !self.out_fifo.is_empty() {
                    v |= OUT_EP_DATA_AVAIL;
                }
                v
            }
            INT_RAW => self.raw(now),
            INT_ST => self.raw(now) & self.enabled(),
            INT_CLR => 0,
            FRAM_NUM => (frame(now) & FRAME_INDEX) as u32,
            _ => self.regs[(off / 4) as usize],
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        if off % 4 != 0 || off > DATE || !self.present[(off / 4) as usize] {
            return false;
        }
        match off {
            EP1 => {
                // A byte written without room is lost, as on the chip.
                if self.in_due.is_none() && self.in_fifo.len() < PACKET {
                    self.in_fifo.push(v as u8);
                    if self.in_fifo.len() == PACKET {
                        self.hand_over(now);
                    }
                }
            }
            EP1_CONF => {
                if v & WR_DONE != 0 {
                    self.hand_over(now);
                }
            }
            INT_CLR => {
                self.latched &= !v;
                if v & INT_SOF != 0 {
                    self.sof_cleared = frame(now);
                }
            }
            INT_ENA => {
                if v & INT_SERIAL_OUT_RECV_PKT != 0 {
                    self.cdc = true;
                }
                self.regs[(off / 4) as usize] = v;
            }
            INT_RAW | INT_ST | FRAM_NUM => {}
            _ => self.regs[(off / 4) as usize] = v,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conf(u: &mut UsbSerialJtag, now: u64) -> u32 {
        u.read(EP1_CONF, now).unwrap()
    }

    #[test]
    fn a_transaction_takes_its_bits_at_12_mbit() {
        // 105 + 8 × 64 = 617 bits: 617 / 12 000 000 s is 8226.7 ticks.
        assert_eq!(transaction_ticks(PACKET), 8_226);
        // A zero-length packet: 105 bits, 1400 ticks.
        assert_eq!(transaction_ticks(0), 1_400);
    }

    #[test]
    fn a_handed_over_packet_reaches_the_host_after_its_transaction() {
        let mut u = UsbSerialJtag::default();
        u.write(INT_ENA, INT_SERIAL_IN_EMPTY, 0);
        assert!(u.irq(0), "nothing written: the IN endpoint is empty");
        for b in b"hi" {
            assert_ne!(conf(&mut u, 100) & IN_EP_DATA_FREE, 0);
            u.write(EP1, u32::from(*b), 100);
        }
        assert!(!u.irq(100), "two bytes wait in the endpoint");
        u.write(EP1_CONF, WR_DONE, 100);
        assert_eq!(conf(&mut u, 100) & IN_EP_DATA_FREE, 0, "handed over");
        // 105 + 16 = 121 bits, 1613.3 ticks.
        let due = 100 + 1_613;
        assert_eq!(u.next_event(100), due);
        u.update(due - 1);
        assert!(u.take_sent().is_empty());
        u.update(due);
        assert_eq!(u.take_sent(), b"hi");
        assert_ne!(conf(&mut u, due) & IN_EP_DATA_FREE, 0);
        assert!(u.irq(due), "taken: empty again");
        assert_eq!(u.next_event(due), u64::MAX);
    }

    #[test]
    fn a_full_endpoint_hands_itself_over_and_drops_what_does_not_fit() {
        let mut u = UsbSerialJtag::default();
        let now = 5 * FRAME_TICKS + 7;
        for i in 0..PACKET as u32 + 1 {
            u.write(EP1, i, now);
        }
        assert_eq!(conf(&mut u, now) & IN_EP_DATA_FREE, 0);
        u.update(now + transaction_ticks(PACKET));
        let sent = u.take_sent();
        assert_eq!(sent.len(), PACKET, "the 65th byte had no room");
        assert_eq!(sent[63], 63);
    }

    #[test]
    fn the_host_marks_every_frame() {
        let mut u = UsbSerialJtag::default();
        assert_eq!(u.read(INT_RAW, 10).unwrap() & INT_SOF, 0, "frame 0");
        assert_ne!(u.read(INT_RAW, FRAME_TICKS).unwrap() & INT_SOF, 0);
        // Cleared in frame 1, raised again in frame 2.
        u.write(INT_CLR, INT_SOF, FRAME_TICKS + 10);
        assert_eq!(u.read(INT_RAW, 2 * FRAME_TICKS - 1).unwrap() & INT_SOF, 0);
        assert_ne!(u.read(INT_RAW, 2 * FRAME_TICKS).unwrap() & INT_SOF, 0);
        // FRAM_NUM counts frames in 11 bits.
        assert_eq!(u.read(FRAM_NUM, 3 * FRAME_TICKS + 5), Some(3));
        assert_eq!(u.read(FRAM_NUM, 2049 * FRAME_TICKS), Some(1));
        // The start-of-frame interrupt is an event only while enabled.
        assert_eq!(u.next_event(10), u64::MAX);
        u.write(INT_ENA, INT_SOF, 10);
        assert_eq!(u.next_event(10), FRAME_TICKS);
    }

    #[test]
    fn the_host_sends_in_packets_the_program_reads() {
        let mut u = UsbSerialJtag::default();
        let text: Vec<u8> = (0..70).map(|i| b'a' + (i % 26) as u8).collect();
        u.receive(&text);
        assert_eq!(u.next_event(0), 0, "a packet to schedule");
        u.update(0);
        // A full packet: 8226 ticks on the wire.
        assert_eq!(u.next_event(0), 8_226);
        u.update(8_226);
        assert_ne!(u.read(INT_RAW, 8_226).unwrap() & INT_SERIAL_OUT_RECV_PKT, 0);
        let mut got = Vec::new();
        while conf(&mut u, 8_226) & OUT_EP_DATA_AVAIL != 0 {
            got.push(u.read(EP1, 8_226).unwrap() as u8);
        }
        assert_eq!(got, text[..64]);
        u.write(INT_CLR, INT_SERIAL_OUT_RECV_PKT, 8_226);
        assert_eq!(u.read(INT_RAW, 8_226).unwrap() & INT_SERIAL_OUT_RECV_PKT, 0);
        // Found empty 100 ticks later, the last 6 bytes follow: 105 + 48 =
        // 153 bits, 2040 ticks.
        u.update(8_326);
        assert_eq!(u.next_event(8_326), 10_366);
        u.update(10_366);
        let rest: Vec<u8> = (0..6).map(|_| u.read(EP1, 10_366).unwrap() as u8).collect();
        assert_eq!(rest, text[64..]);
        assert_eq!(u.read(EP1, 10_366), Some(0), "nothing left");
    }

    #[test]
    fn only_a_driver_that_takes_input_makes_the_port_a_serial_port() {
        let mut u = UsbSerialJtag::default();
        u.write(INT_ENA, INT_SERIAL_IN_EMPTY, 0);
        assert!(!u.cdc());
        u.write(INT_ENA, INT_SERIAL_IN_EMPTY | INT_SERIAL_OUT_RECV_PKT, 0);
        assert!(u.cdc());
        u.write(INT_ENA, 0, 0);
        assert!(u.cdc(), "the program keeps it once it has taken it");
    }

    #[test]
    fn a_reset_leaves_the_host_with_what_was_written() {
        let mut u = UsbSerialJtag::default();
        u.write(INT_ENA, INT_SERIAL_OUT_RECV_PKT, 0);
        for b in b"Rebooting..." {
            u.write(EP1, u32::from(*b), 0);
        }
        u.receive(b"x");
        let mut after = UsbSerialJtag::default();
        after.carry_over(u);
        assert_eq!(after.take_sent(), b"Rebooting...");
        assert!(after.cdc());
        after.update(0);
        after.update(transaction_ticks(1));
        assert_eq!(after.read(EP1, 2_000), Some(u32::from(b'x')));
        assert_eq!(after.read(DATE, 0), Some(0x0200_7300));
    }
}
