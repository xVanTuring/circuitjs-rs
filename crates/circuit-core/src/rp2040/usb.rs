// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040's USB controller in device mode (datasheet §4.1; pico-sdk
//! `hardware/regs/usb.h` and `usb_device_dpram.h`), with a host on the
//! other end of the cable that enumerates the device and opens its CDC
//! serial port, so arduino-pico's default `Serial` reaches the console.
//!
//! The device side is the controller's registers and its 4 KiB of
//! dual-ported RAM: the setup packet at 0x000, endpoint control registers
//! from 0x008, buffer control registers from 0x080, EP0's buffer at 0x100
//! and the others' where their endpoint control points. The firmware
//! (TinyUSB's `dcd_rp2040.c` in arduino-pico) arms a buffer by setting its
//! AVAILABLE bit; the host below takes it, and the controller reports each
//! finished buffer in `BUFF_STATUS`, as the chip does.
//!
//! The host is a script, not a protocol stack: once the device pulls D+ up
//! it waits a millisecond, resets the bus, then runs the standard
//! enumeration (device descriptor, `SET_ADDRESS`, device and configuration
//! descriptors, `SET_CONFIGURATION`), finds the CDC data interface's bulk
//! endpoints in the configuration descriptor, sets the line coding (115200
//! 8N1) and raises DTR and RTS, as a terminal program opening the port does.
//! From then on it takes every packet the device offers on an IN endpoint
//! (the CDC data goes to the console) and sends the console's input on the
//! bulk OUT endpoint.
//!
//! Model choices:
//!
//! * Packets take the time their bytes need on a 12 Mbit/s bus (plus a
//!   few bytes of token, handshake and gaps); the host never NAKs or
//!   retries, and polls an endpoint as soon as it is armed.
//! * Start-of-frame: the frame number follows the model's milliseconds, and
//!   the `DEV_SOF` interrupt is raised each frame while it is enabled.
//! * A request the device stalls ends that control transfer; the host goes
//!   on with the next one.
//! * No suspend, resume or disconnect; VBUS is always present. Host mode is
//!   not modelled.

use std::collections::VecDeque;

pub const REGS_BASE: u32 = 0x5011_0000;

const SIE_VBUS_DETECTED: u32 = 1 << 0;
const SIE_CONNECTED: u32 = 1 << 16;
const SIE_SETUP_REC: u32 = 1 << 17;
const SIE_BUS_RESET: u32 = 1 << 19;
/// SIE_STATUS bits software clears by writing one.
const SIE_W1C: u32 = 0xFF0F_0C10;

const INTR_BUFF_STATUS: u32 = 1 << 4;
const INTR_BUS_RESET: u32 = 1 << 12;
const INTR_DEV_CONN_DIS: u32 = 1 << 13;
const INTR_SETUP_REQ: u32 = 1 << 16;
const INTR_DEV_SOF: u32 = 1 << 17;
const INTR_ABORT_DONE: u32 = 1 << 18;

const SIE_CTRL_PULLUP_EN: u32 = 1 << 16;

/// Buffer control bits (one buffer's half).
const BUF_FULL: u32 = 1 << 15;
const BUF_STALL: u32 = 1 << 11;
const BUF_AVAILABLE: u32 = 1 << 10;
const BUF_LEN: u32 = 0x3FF;

/// DPRAM layout.
const EP0_BUF: usize = 0x100;
const EP_CTRL_DOUBLE: u32 = 1 << 30;

/// Whether the register at `reg` is write-one-to-clear (SIE_STATUS,
/// BUFF_STATUS, EP_ABORT_DONE, EP_STATUS_STALL_NAK): a write through the
/// SET or CLR alias clears the bits it names.
pub fn write_clears(reg: u32) -> bool {
    matches!(reg.wrapping_sub(REGS_BASE), 0x50 | 0x58 | 0x64 | 0x70)
}

/// A full-speed bus: nanoseconds for a packet carrying `len` data bytes.
fn packet_ns(len: usize) -> u64 {
    (len as u64 + 12) * 8 * 1000 / 12
}

/// Where the host is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// No pull-up: nothing is attached.
    Detached,
    /// Attached; the bus reset starts at this time.
    Debounce(u64),
    /// Holding the bus in reset until the device has seen it.
    Resetting,
    /// Enumeration starts at this time.
    Settle(u64),
    Enumerating,
}

/// A control request the host will send.
#[derive(Clone, Debug)]
struct Request {
    setup: [u8; 8],
    /// Data for an OUT data stage.
    out: Vec<u8>,
}

impl Request {
    fn new(bm: u8, req: u8, value: u16, index: u16, length: u16) -> Self {
        let mut setup = [0u8; 8];
        setup[0] = bm;
        setup[1] = req;
        setup[2..4].copy_from_slice(&value.to_le_bytes());
        setup[4..6].copy_from_slice(&index.to_le_bytes());
        setup[6..8].copy_from_slice(&length.to_le_bytes());
        Request {
            setup,
            out: Vec::new(),
        }
    }

    fn length(&self) -> usize {
        u16::from_le_bytes([self.setup[6], self.setup[7]]) as usize
    }

    fn device_to_host(&self) -> bool {
        self.setup[0] & 0x80 != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// The setup packet is on its way or waiting for the device.
    Setup,
    DataIn,
    DataOut,
    /// The status stage: a zero-length packet IN or OUT.
    StatusIn,
    StatusOut,
}

/// A packet on the wire and what finishing it does.
#[derive(Clone, Debug)]
enum Op {
    Setup,
    /// An IN packet from endpoint `ep`'s buffer `buf`.
    In {
        ep: usize,
        buf: usize,
    },
    /// An OUT packet into endpoint `ep`.
    Out {
        ep: usize,
        data: Vec<u8>,
    },
}

pub struct Usb {
    dev_addr: u32,
    addr_endp: [u32; 15],
    main_ctrl: u32,
    sof_wr: u32,
    sie_ctrl: u32,
    sie_status: u32,
    int_ep_ctrl: u32,
    buf_status: u32,
    ep_abort: u32,
    ep_abort_done: u32,
    ep_stall_arm: u32,
    nak_poll: u32,
    ep_status_stall_nak: u32,
    muxing: u32,
    pwr: u32,
    phy_direct: u32,
    phy_override: u32,
    phy_trim: u32,
    inte: u32,
    intf: u32,
    /// DEV_CONN_DIS: the connection state changed.
    conn_changed: bool,
    /// DEV_SOF latch, and the last frame it was raised for.
    sof_pending: bool,
    last_frame: u64,
    // The host.
    stage: Stage,
    requests: VecDeque<Request>,
    current: Option<(Request, Phase, Vec<u8>)>,
    busy: Option<(u64, Op)>,
    /// The configuration descriptor's total length, and what it said.
    config: Vec<u8>,
    cdc_in: Option<usize>,
    cdc_out: Option<usize>,
    /// The port is open: configured, DTR raised.
    open: bool,
    /// Bytes the device sent on the CDC data endpoint, for the console.
    received: Vec<u8>,
    /// Bytes the console typed, waiting for the bulk OUT endpoint.
    to_send: VecDeque<u8>,
}

impl Default for Usb {
    fn default() -> Self {
        Usb {
            dev_addr: 0,
            addr_endp: [0; 15],
            main_ctrl: 0,
            sof_wr: 0,
            sie_ctrl: 0,
            sie_status: SIE_VBUS_DETECTED,
            int_ep_ctrl: 0,
            buf_status: 0,
            ep_abort: 0,
            ep_abort_done: 0,
            ep_stall_arm: 0,
            nak_poll: 0x0010_0010,
            ep_status_stall_nak: 0,
            muxing: 0,
            pwr: 0,
            phy_direct: 0,
            phy_override: 0,
            phy_trim: 0x1F1F,
            inte: 0,
            intf: 0,
            conn_changed: false,
            sof_pending: false,
            last_frame: 0,
            stage: Stage::Detached,
            requests: VecDeque::new(),
            current: None,
            busy: None,
            config: Vec::new(),
            cdc_in: None,
            cdc_out: None,
            open: false,
            received: Vec::new(),
            to_send: VecDeque::new(),
        }
    }
}

fn get32(ram: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([ram[at], ram[at + 1], ram[at + 2], ram[at + 3]])
}

fn put32(ram: &mut [u8], at: usize, v: u32) {
    ram[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// The buffer control register of endpoint `ep` in direction `input`.
fn buf_ctrl_at(ep: usize, input: bool) -> usize {
    0x80 + 8 * ep + if input { 0 } else { 4 }
}

/// Where endpoint `ep`'s data buffer 0 is, for direction `input`.
fn data_at(ram: &[u8], ep: usize, input: bool) -> usize {
    if ep == 0 {
        return EP0_BUF;
    }
    let ctrl = get32(ram, 0x08 + 8 * (ep - 1) + if input { 0 } else { 4 });
    (ctrl & 0xFFC0) as usize
}

fn ep_ctrl(ram: &[u8], ep: usize, input: bool) -> u32 {
    if ep == 0 {
        return 0;
    }
    get32(ram, 0x08 + 8 * (ep - 1) + if input { 0 } else { 4 })
}

impl Usb {
    /// Whether the port is open (the sketch's `Serial` is connected).
    pub fn open(&self) -> bool {
        self.open
    }

    /// Bytes the device sent on its serial port since the last call.
    pub fn take_received(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.received)
    }

    /// Bytes for the device's serial port.
    pub fn send(&mut self, bytes: &[u8]) {
        self.to_send.extend(bytes);
    }

    fn pulled_up(&self) -> bool {
        self.main_ctrl & 1 != 0 && self.sie_ctrl & SIE_CTRL_PULLUP_EN != 0
    }

    fn intr(&self) -> u32 {
        let mut v = 0;
        if self.buf_status != 0 {
            v |= INTR_BUFF_STATUS;
        }
        if self.sie_status & SIE_BUS_RESET != 0 {
            v |= INTR_BUS_RESET;
        }
        if self.conn_changed {
            v |= INTR_DEV_CONN_DIS;
        }
        if self.sie_status & SIE_SETUP_REC != 0 {
            v |= INTR_SETUP_REQ;
        }
        if self.sof_pending {
            v |= INTR_DEV_SOF;
        }
        if self.ep_abort_done != 0 {
            v |= INTR_ABORT_DONE;
        }
        v
    }

    /// USBCTRL_IRQ.
    pub fn irq(&self) -> bool {
        (self.intr() & self.inte) | self.intf != 0
    }

    /// The next time (ns) the host has something to do on its own.
    pub fn next_event(&self) -> Option<u64> {
        let busy = self.busy.as_ref().map(|b| b.0);
        let stage = match self.stage {
            Stage::Debounce(t) | Stage::Settle(t) => Some(t),
            _ => None,
        };
        let sof = (self.inte & INTR_DEV_SOF != 0 && self.stage != Stage::Detached)
            .then(|| (self.last_frame + 1) * 1_000_000);
        [busy, stage, sof].into_iter().flatten().min()
    }

    /// Move the bus on to `now` (ns), with the controller's RAM.
    pub fn update(&mut self, now: u64, ram: &mut [u8]) {
        if self.stage != Stage::Detached {
            let frame = now / 1_000_000;
            if frame > self.last_frame {
                self.last_frame = frame;
                self.sof_pending = true;
            }
        }
        loop {
            if let Some((t, _)) = &self.busy {
                if *t > now {
                    return;
                }
                let (_, op) = self.busy.take().unwrap_or((0, Op::Setup));
                self.complete(op, ram);
                continue;
            }
            match self.stage {
                Stage::Detached => {
                    if !self.pulled_up() {
                        return;
                    }
                    self.stage = Stage::Debounce(now + 1_000_000);
                }
                Stage::Debounce(t) => {
                    if now < t {
                        return;
                    }
                    self.sie_status |= SIE_BUS_RESET;
                    self.stage = Stage::Resetting;
                }
                Stage::Resetting => {
                    if self.sie_status & SIE_BUS_RESET != 0 {
                        return;
                    }
                    self.sie_status |= SIE_CONNECTED;
                    self.conn_changed = true;
                    self.stage = Stage::Settle(now + 1_000_000);
                }
                Stage::Settle(t) => {
                    if now < t {
                        return;
                    }
                    self.stage = Stage::Enumerating;
                    self.requests.extend([
                        // GET_DESCRIPTOR(DEVICE), 64: what a host asks first.
                        Request::new(0x80, 6, 0x0100, 0, 64),
                        Request::new(0x00, 5, 1, 0, 0),
                        Request::new(0x80, 6, 0x0100, 0, 18),
                        Request::new(0x80, 6, 0x0200, 0, 9),
                    ]);
                }
                Stage::Enumerating => match self.next_op(ram) {
                    Some((ns, op)) => self.busy = Some((now + ns, op)),
                    None => return,
                },
            }
        }
    }

    /// What the host does next, if anything is ready: (duration, packet).
    fn next_op(&mut self, ram: &mut [u8]) -> Option<(u64, Op)> {
        if let Some((req, phase, data)) = &mut self.current {
            let in_ctrl = get32(ram, buf_ctrl_at(0, true));
            let out_ctrl = get32(ram, buf_ctrl_at(0, false));
            // A stall on EP0 ends the transfer.
            if (in_ctrl | out_ctrl) & BUF_STALL != 0 && self.ep_stall_arm & 3 != 0 {
                put32(
                    ram,
                    buf_ctrl_at(0, true),
                    in_ctrl & !(BUF_STALL | BUF_AVAILABLE),
                );
                put32(
                    ram,
                    buf_ctrl_at(0, false),
                    out_ctrl & !(BUF_STALL | BUF_AVAILABLE),
                );
                self.ep_stall_arm &= !3;
                self.current = None;
                return self.next_op(ram);
            }
            match phase {
                Phase::Setup => {
                    if self.sie_status & SIE_SETUP_REC != 0 {
                        return None;
                    }
                    *phase = if req.length() == 0 {
                        Phase::StatusIn
                    } else if req.device_to_host() {
                        Phase::DataIn
                    } else {
                        Phase::DataOut
                    };
                    return self.next_op(ram);
                }
                Phase::DataIn | Phase::StatusIn => {
                    if in_ctrl & BUF_AVAILABLE != 0 && in_ctrl & BUF_FULL != 0 {
                        let len = (in_ctrl & BUF_LEN) as usize;
                        return Some((packet_ns(len), Op::In { ep: 0, buf: 0 }));
                    }
                    return None;
                }
                Phase::DataOut | Phase::StatusOut => {
                    if out_ctrl & BUF_AVAILABLE != 0 && out_ctrl & BUF_FULL == 0 {
                        let payload = if *phase == Phase::DataOut {
                            let from = data.len();
                            let n = (req.out.len() - from).min(64);
                            req.out[from..from + n].to_vec()
                        } else {
                            Vec::new()
                        };
                        return Some((
                            packet_ns(payload.len()),
                            Op::Out {
                                ep: 0,
                                data: payload,
                            },
                        ));
                    }
                    return None;
                }
            }
        }
        if let Some(req) = self.requests.pop_front() {
            ram[..8].copy_from_slice(&req.setup);
            self.current = Some((req, Phase::Setup, Vec::new()));
            return Some((packet_ns(8), Op::Setup));
        }
        if !self.open {
            return None;
        }
        // The port is open: every IN endpoint the device arms, then input.
        for ep in 1..16 {
            let ctrl = get32(ram, buf_ctrl_at(ep, true));
            if ctrl & BUF_AVAILABLE != 0 && ctrl & BUF_FULL != 0 {
                let len = (ctrl & BUF_LEN) as usize;
                return Some((packet_ns(len), Op::In { ep, buf: 0 }));
            }
            let double = ep_ctrl(ram, ep, true) & EP_CTRL_DOUBLE != 0;
            let hi = ctrl >> 16;
            if double && hi & BUF_AVAILABLE != 0 && hi & BUF_FULL != 0 {
                let len = (hi & BUF_LEN) as usize;
                return Some((packet_ns(len), Op::In { ep, buf: 1 }));
            }
        }
        if let Some(ep) = self.cdc_out {
            let ctrl = get32(ram, buf_ctrl_at(ep, false));
            if !self.to_send.is_empty() && ctrl & BUF_AVAILABLE != 0 && ctrl & BUF_FULL == 0 {
                let room = ((ctrl & BUF_LEN) as usize).clamp(1, 64);
                let n = self.to_send.len().min(room);
                let data: Vec<u8> = self.to_send.drain(..n).collect();
                return Some((packet_ns(n), Op::Out { ep, data }));
            }
        }
        None
    }

    /// Finish a packet: move the data, clear AVAILABLE, report the buffer.
    fn complete(&mut self, op: Op, ram: &mut [u8]) {
        match op {
            Op::Setup => {
                self.sie_status |= SIE_SETUP_REC;
            }
            Op::In { ep, buf } => {
                let at = buf_ctrl_at(ep, true);
                let ctrl = get32(ram, at);
                let half = ctrl >> (16 * buf) & 0xFFFF;
                let len = (half & BUF_LEN) as usize;
                let from = data_at(ram, ep, true) + 64 * buf;
                let bytes = ram[from..from + len].to_vec();
                let cleared = half & !(BUF_AVAILABLE | BUF_FULL);
                let v = if buf == 0 {
                    ctrl & 0xFFFF_0000 | cleared
                } else {
                    ctrl & 0xFFFF | cleared << 16
                };
                put32(ram, at, v);
                // With one interrupt per double buffer, report after the second.
                let per_double = ep_ctrl(ram, ep, true) & 1 << 28 != 0;
                if !(per_double && buf == 0 && ctrl >> 16 & BUF_AVAILABLE != 0) {
                    self.buf_status |= 1 << (2 * ep);
                }
                if ep == 0 {
                    self.control_in(&bytes);
                } else if Some(ep) == self.cdc_in {
                    self.received.extend(bytes);
                }
            }
            Op::Out { ep, data } => {
                let at = buf_ctrl_at(ep, false);
                let ctrl = get32(ram, at);
                let to = data_at(ram, ep, false);
                ram[to..to + data.len()].copy_from_slice(&data);
                let half =
                    (ctrl & 0xFFFF & !(BUF_AVAILABLE | BUF_LEN)) | BUF_FULL | data.len() as u32;
                put32(ram, at, ctrl & 0xFFFF_0000 | half);
                self.buf_status |= 1 << (2 * ep + 1);
                if ep == 0 {
                    self.control_out(data.len());
                }
            }
        }
    }

    /// An IN packet of the current control transfer arrived.
    fn control_in(&mut self, bytes: &[u8]) {
        let Some((req, phase, data)) = &mut self.current else {
            return;
        };
        match phase {
            Phase::DataIn => {
                data.extend_from_slice(bytes);
                if bytes.len() < 64 || data.len() >= req.length() {
                    *phase = Phase::StatusOut;
                }
            }
            Phase::StatusIn => {
                let done = self.current.take();
                if let Some((req, _, data)) = done {
                    self.finished(&req, &data);
                }
            }
            _ => {}
        }
    }

    /// An OUT packet of the current control transfer went.
    fn control_out(&mut self, len: usize) {
        let Some((req, phase, data)) = &mut self.current else {
            return;
        };
        match phase {
            Phase::DataOut => {
                let from = data.len();
                data.extend_from_slice(&req.out[from..from + len]);
                if data.len() >= req.out.len() {
                    *phase = Phase::StatusIn;
                }
            }
            Phase::StatusOut => {
                let done = self.current.take();
                if let Some((req, _, data)) = done {
                    self.finished(&req, &data);
                }
            }
            _ => {}
        }
    }

    /// A control transfer completed: take the next step of enumeration.
    fn finished(&mut self, req: &Request, data: &[u8]) {
        let (bm, request, value) = (
            req.setup[0],
            req.setup[1],
            u16::from_le_bytes([req.setup[2], req.setup[3]]),
        );
        match (bm, request, value >> 8) {
            (0x80, 6, 2) if req.length() == 9 && data.len() >= 4 => {
                let total = u16::from_le_bytes([data[2], data[3]]);
                self.requests
                    .push_front(Request::new(0x80, 6, 0x0200, 0, total));
            }
            (0x80, 6, 2) => {
                self.config = data.to_vec();
                let (comm, cin, cout) = parse_cdc(data);
                self.cdc_in = cin;
                self.cdc_out = cout;
                self.requests.push_back(Request::new(0x00, 9, 1, 0, 0));
                if let Some(comm) = comm {
                    // SET_LINE_CODING 115200 8N1, then DTR and RTS.
                    let mut line = Request::new(0x21, 0x20, 0, u16::from(comm), 7);
                    line.out = vec![0x00, 0xC2, 0x01, 0x00, 0, 0, 8];
                    self.requests.push_back(line);
                    self.requests
                        .push_back(Request::new(0x21, 0x22, 3, u16::from(comm), 0));
                }
            }
            (0x21, 0x22, _) => self.open = true,
            _ => {}
        }
    }

    pub fn read(&mut self, off: u32) -> Option<u32> {
        Some(match off {
            0x00 => self.dev_addr,
            0x04..=0x3C => self.addr_endp[(off as usize - 4) / 4],
            0x40 => self.main_ctrl,
            0x44 => self.sof_wr,
            0x48 => {
                self.sof_pending = false;
                (self.last_frame & 0x7FF) as u32
            }
            0x4C => self.sie_ctrl,
            0x50 => {
                // Full speed, and the J state on a connected bus.
                let line = if self.sie_status & SIE_CONNECTED != 0 {
                    1 << 2
                } else {
                    0
                };
                self.sie_status | line | 1 << 8
            }
            0x54 => self.int_ep_ctrl,
            0x58 => self.buf_status,
            0x5C => 0,
            0x60 => self.ep_abort,
            0x64 => self.ep_abort_done,
            0x68 => self.ep_stall_arm,
            0x6C => self.nak_poll,
            0x70 => self.ep_status_stall_nak,
            0x74 => self.muxing,
            0x78 => self.pwr,
            0x7C => self.phy_direct,
            0x80 => self.phy_override,
            0x84 => self.phy_trim,
            0x8C => self.intr(),
            0x90 => self.inte,
            0x94 => self.intf,
            0x98 => (self.intr() & self.inte) | self.intf,
            _ => return None,
        })
    }

    pub fn write(&mut self, off: u32, v: u32) -> bool {
        match off {
            0x00 => self.dev_addr = v & 0x7F,
            0x04..=0x3C => self.addr_endp[(off as usize - 4) / 4] = v,
            0x40 => self.main_ctrl = v & 0x8000_0003,
            0x44 => self.sof_wr = v & 0x7FF,
            0x4C => self.sie_ctrl = v,
            0x50 => {
                let clear = v & SIE_W1C;
                self.sie_status &= !(clear & !SIE_CONNECTED);
                if v & SIE_CONNECTED != 0 {
                    self.conn_changed = false;
                }
            }
            0x54 => self.int_ep_ctrl = v,
            0x58 => self.buf_status &= !v,
            0x60 => {
                // Aborts complete at once: nothing is ever in flight on the
                // device side that has to finish first.
                self.ep_abort = v;
                self.ep_abort_done |= v;
            }
            0x64 => self.ep_abort_done &= !v,
            0x68 => self.ep_stall_arm = v & 3,
            0x6C => self.nak_poll = v,
            0x70 => self.ep_status_stall_nak &= !v,
            0x74 => self.muxing = v & 0xF,
            0x78 => self.pwr = v & 0x3F,
            0x7C => self.phy_direct = v,
            0x80 => self.phy_override = v,
            0x84 => self.phy_trim = v,
            0x90 => self.inte = v & 0xF_FFFF,
            0x94 => self.intf = v & 0xF_FFFF,
            _ => return false,
        }
        true
    }
}

/// The CDC interfaces in a configuration descriptor: the communication
/// interface's number, the data interface's bulk IN and OUT endpoints.
fn parse_cdc(config: &[u8]) -> (Option<u8>, Option<usize>, Option<usize>) {
    let mut comm = None;
    let mut data_if = false;
    let (mut cin, mut cout) = (None, None);
    let mut at = 0;
    while at + 2 <= config.len() {
        let len = config[at] as usize;
        if len < 2 || at + len > config.len() {
            break;
        }
        let d = &config[at..at + len];
        match d[1] {
            // INTERFACE: class 0x02 is CDC communication, 0x0A CDC data.
            4 if len >= 9 => {
                data_if = d[5] == 0x0A;
                if d[5] == 0x02 && comm.is_none() {
                    comm = Some(d[2]);
                }
            }
            // ENDPOINT: bulk ones on the data interface.
            5 if len >= 7 && data_if && d[3] & 3 == 2 => {
                let ep = (d[2] & 0x0F) as usize;
                if d[2] & 0x80 != 0 {
                    cin = cin.or(Some(ep));
                } else {
                    cout = cout.or(Some(ep));
                }
            }
            _ => {}
        }
        at += len;
    }
    (comm, cin, cout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cdc_configuration_descriptor_is_understood() {
        // An arduino-pico-like configuration: CDC comm interface 0 with an
        // interrupt endpoint 0x81, data interface 1 with bulk 0x02 and 0x82.
        let config = [
            9, 2, 75, 0, 2, 1, 0, 0x80, 50, // configuration
            8, 11, 0, 2, 2, 2, 0, 0, // interface association
            9, 4, 0, 0, 1, 2, 2, 0, 4, // interface 0: CDC comm
            5, 0x24, 0, 0x20, 1, // CDC header
            7, 5, 0x81, 3, 8, 0, 16, // interrupt IN 1
            9, 4, 1, 0, 2, 0x0A, 0, 0, 0, // interface 1: CDC data
            7, 5, 0x02, 2, 64, 0, 0, // bulk OUT 2
            7, 5, 0x82, 2, 64, 0, 0, // bulk IN 2
        ];
        assert_eq!(parse_cdc(&config), (Some(0), Some(2), Some(2)));
    }

    #[test]
    fn the_host_resets_the_bus_once_the_device_pulls_up() {
        let mut u = Usb::default();
        let mut ram = vec![0u8; 4096];
        u.write(0x40, 1);
        u.write(0x90, INTR_BUS_RESET | INTR_SETUP_REQ | INTR_BUFF_STATUS);
        u.update(0, &mut ram);
        assert_eq!(u.stage, Stage::Detached, "no pull-up yet");
        u.write(0x4C, SIE_CTRL_PULLUP_EN);
        u.update(10, &mut ram);
        assert_eq!(u.next_event(), Some(10 + 1_000_000));
        u.update(1_000_010, &mut ram);
        assert!(u.irq(), "bus reset");
        // The device acknowledges it; a millisecond later the first setup
        // packet (GET_DESCRIPTOR DEVICE) arrives.
        u.write(0x50, SIE_BUS_RESET);
        u.update(1_000_020, &mut ram);
        assert_ne!(u.read(0x50).unwrap() & SIE_CONNECTED, 0);
        u.update(2_000_020, &mut ram);
        u.update(2_100_000, &mut ram);
        assert_eq!(&ram[..8], &[0x80, 6, 0, 1, 0, 0, 64, 0]);
        assert_ne!(u.read(0x8C).unwrap() & INTR_SETUP_REQ, 0);
    }

    #[test]
    fn an_armed_in_buffer_is_taken_and_reported() {
        let mut u = Usb::default();
        let mut ram = vec![0u8; 4096];
        u.open = true;
        u.stage = Stage::Enumerating;
        u.cdc_in = Some(2);
        // EP2 IN at DPRAM 0x180, holding "hi", armed.
        put32(&mut ram, 0x08 + 8, 1 << 31 | 0x180);
        ram[0x180..0x182].copy_from_slice(b"hi");
        put32(&mut ram, buf_ctrl_at(2, true), BUF_FULL | BUF_AVAILABLE | 2);
        u.update(0, &mut ram);
        assert_eq!(u.next_event(), Some(packet_ns(2)));
        u.update(packet_ns(2), &mut ram);
        assert_eq!(u.take_received(), b"hi");
        assert_eq!(u.read(0x58), Some(1 << 4), "BUFF_STATUS bit for EP2 IN");
        assert_eq!(
            get32(&ram, buf_ctrl_at(2, true)) & (BUF_FULL | BUF_AVAILABLE),
            0
        );
    }
}
