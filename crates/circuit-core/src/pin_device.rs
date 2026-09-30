// SPDX-License-Identifier: GPL-2.0-or-later
//! Parts that answer a board's firmware inside a timestep.
//!
//! CircuitJS1 has no counterpart; this is the other half of
//! [`crate::pin_trace`]. Traces carry what a board's pins did to the parts
//! that listen, a step at a time, which is enough for a part that only
//! listens. It is not enough for one the firmware waits on: an ultrasonic
//! sensor's echo, which `pulseIn` times microseconds after the trigger; a
//! 74HC165 whose next bit `shiftIn` reads right after the clock edge; a DHT22
//! answering a start signal. All of that happens inside one timestep, while
//! the board meets the solver only at the step's end.
//!
//! So such a part offers a [`PinDevice`]: a model of what it does at its pins,
//! which the board runs its core against. The simulation runs firmware last in
//! each step, after every element's `step_finished`, and hands each board the
//! pin device of every other element. The board keeps the ones with a pin on
//! the same node as one of its own ([`attach`]) and, while its core runs
//! ([`crate::avr::Avr::run_attended`]):
//!
//! * tells each device where the attached pins stand when the run begins, and
//!   every change the firmware makes to them, with the cycle it happened on;
//! * stops the core on the cycle a device wants to change an output by itself
//!   (an echo pulse ending) and lets it;
//! * after either, sets its input bits from what is on the wire
//!   ([`wire_level`]).
//!
//! The part keeps its model: its own `do_step` drives its outputs into the
//! solver from wherever the run left them, so the node voltages catch up a
//! step later, as a board's own pins do. Wiring decides who hears whom, as for
//! traces: only pins sharing a node, through wires or labels, are attached.

use crate::elm::NodeRef;
use crate::pin_trace::PinDrive;

/// What a part does at the pins a board can drive or read.
pub trait PinDevice {
    /// The nodes of those pins, in the device's own order.
    fn device_nodes(&self) -> Vec<NodeRef>;

    /// A board drives pin `pin` to `drive` from cycle `cycle` on, on a clock
    /// of `hz` cycles a second. Called for every attached pin when a run
    /// begins, whether or not it changed, and then for each change.
    fn pin_driven(&mut self, pin: usize, drive: PinDrive, cycle: u64, hz: u64);

    /// The cycle at which the device next changes an output by itself.
    fn next_change(&self) -> Option<u64> {
        None
    }

    /// Let everything the device had coming happen, up to `cycle`.
    fn advance_to(&mut self, _cycle: u64) {}

    /// What the device does to pin `pin` now.
    fn pin_output(&self, pin: usize) -> PinDrive;
}

/// What a wire does when several things are on it: the board's own drive if
/// it drives; else low if anything pulls low, as on a wired-AND line; else
/// high if anything drives high; else pulled up if anything pulls up (a
/// part's pull-up is taken to beat a chip's weak pull-down); else pulled down
/// if anything pulls down; else released, and the node's voltage decides.
pub fn combine(board: PinDrive, others: impl IntoIterator<Item = PinDrive>) -> PinDrive {
    if board.level().is_some() {
        return board;
    }
    let mut out = board;
    for d in others {
        out = match (out, d) {
            (_, PinDrive::Low) | (PinDrive::Low, _) => PinDrive::Low,
            (_, PinDrive::High) | (PinDrive::High, _) => PinDrive::High,
            (_, PinDrive::PullUp) | (PinDrive::PullUp, _) => PinDrive::PullUp,
            (_, PinDrive::PullDown) | (PinDrive::PullDown, _) => PinDrive::PullDown,
            _ => PinDrive::Released,
        };
    }
    out
}

/// The level a board reads on a pin: [`combine`]d, with `settled` — the
/// node's voltage as last solved — for a wire nothing drives.
pub fn wire_level(
    board: PinDrive,
    devices: impl IntoIterator<Item = PinDrive>,
    settled: bool,
) -> bool {
    match combine(board, devices) {
        PinDrive::High | PinDrive::PullUp => true,
        PinDrive::Low | PinDrive::PullDown => false,
        PinDrive::Released => settled,
    }
}

/// One node with device pins on it, and what each was last told.
#[derive(Clone, Debug)]
struct Net {
    /// The board pin on this node, if any, and what it drives.
    board_pin: Option<usize>,
    board: PinDrive,
    /// (device, pin) on the node.
    members: Vec<(usize, usize)>,
    told: Vec<Option<PinDrive>>,
}

/// How a board's pins and the device pins in a circuit share nodes, for one
/// run of its core.
///
/// A net is a node with a board pin and at least one device pin, or with two
/// device pins and no board pin (one 74HC165's Q7 into the next one's DS).
/// Each device pin is told what everything *else* on its net does to the wire
/// — never its own output — whenever that changes: at the cycle the board
/// changed a pin, or, for a change of a device's own outputs, when the board
/// next stops. The core stops after the instruction that made a change, so a
/// device's answer reaches another device at least a cycle after the edge that
/// caused it: on a clock shared down a chain, every part takes its neighbour's
/// old bit, whatever order they are listed in.
#[derive(Clone, Debug)]
pub struct Wiring {
    nets: Vec<Net>,
    /// Devices on any net, in index order.
    parts: Vec<usize>,
}

impl Wiring {
    /// The nets between `board_nodes` and the devices' pins, or `None` when no
    /// device shares a node with the board. `canonical` maps a node to the one
    /// its group is known by, so a label joins pins as a wire does
    /// ([`crate::pin_trace::PinTraces::canonical`]). Ground is nobody's signal
    /// and joins nothing.
    pub fn new(
        board_nodes: &[NodeRef],
        devices: &[&mut dyn PinDevice],
        canonical: impl Fn(NodeRef) -> NodeRef,
    ) -> Option<Wiring> {
        let mut nets: Vec<(NodeRef, Net)> = Vec::new();
        let net_for = |nets: &mut Vec<(NodeRef, Net)>, node: NodeRef| -> usize {
            match nets.iter().position(|(n, _)| *n == node) {
                Some(i) => i,
                None => {
                    nets.push((
                        node,
                        Net {
                            board_pin: None,
                            board: PinDrive::Released,
                            members: Vec::new(),
                            told: Vec::new(),
                        },
                    ));
                    nets.len() - 1
                }
            }
        };
        for (p, &b) in board_nodes.iter().enumerate() {
            if b > 0 {
                let i = net_for(&mut nets, canonical(b));
                nets[i].1.board_pin.get_or_insert(p);
            }
        }
        for (d, device) in devices.iter().enumerate() {
            for (k, &n) in device.device_nodes().iter().enumerate() {
                if n > 0 {
                    let i = net_for(&mut nets, canonical(n));
                    nets[i].1.members.push((d, k));
                }
            }
        }
        let mut nets: Vec<Net> = nets
            .into_iter()
            .map(|(_, net)| net)
            .filter(|net| match net.board_pin {
                Some(_) => !net.members.is_empty(),
                None => net.members.len() >= 2,
            })
            .collect();

        // The parts the board reaches, directly or through other parts.
        let mut parts: Vec<usize> = nets
            .iter()
            .filter(|net| net.board_pin.is_some())
            .flat_map(|net| net.members.iter().map(|&(d, _)| d))
            .collect();
        if parts.is_empty() {
            return None;
        }
        loop {
            let before = parts.len();
            for net in &nets {
                if net.members.iter().any(|(d, _)| parts.contains(d)) {
                    parts.extend(net.members.iter().map(|&(d, _)| d));
                }
            }
            parts.sort_unstable();
            parts.dedup();
            if parts.len() == before {
                break;
            }
        }
        nets.retain(|net| net.members.iter().all(|(d, _)| parts.contains(d)));
        for net in &mut nets {
            net.told = vec![None; net.members.len()];
        }
        Some(Wiring { nets, parts })
    }

    /// The board pins that share a net with a device, in order.
    pub fn board_pins(&self) -> Vec<usize> {
        let mut pins: Vec<usize> = self.nets.iter().filter_map(|n| n.board_pin).collect();
        pins.sort_unstable();
        pins
    }

    /// Board pin `p` drives `drive` from `cycle` on. The devices on its net
    /// catch up to `cycle` and hear what changed.
    pub fn board_drove(
        &mut self,
        devices: &mut [&mut dyn PinDevice],
        p: usize,
        drive: PinDrive,
        cycle: u64,
        hz: u64,
    ) {
        for net in &mut self.nets {
            if net.board_pin == Some(p) {
                net.board = drive;
                Self::tell(net, devices, cycle, hz, true);
            }
        }
    }

    /// Every part catches up to `now`, and each passes what its outputs now do
    /// to the others on its nets, until nothing changes any more.
    pub fn settle(&mut self, devices: &mut [&mut dyn PinDevice], now: u64, hz: u64) {
        for &d in &self.parts {
            devices[d].advance_to(now);
        }
        // A pass can only move what the previous pass moved on, so as many
        // passes as there are nets is enough for anything acyclic.
        for _ in 0..=self.nets.len() {
            let mut moved = false;
            for net in &mut self.nets {
                moved |= Self::tell(net, devices, now, hz, false);
            }
            if !moved {
                break;
            }
        }
    }

    /// Tell each member of `net` what the rest of it does to the wire, where
    /// that changed. Returns whether anyone was told.
    fn tell(
        net: &mut Net,
        devices: &mut [&mut dyn PinDevice],
        cycle: u64,
        hz: u64,
        catch_up: bool,
    ) -> bool {
        let mut told = false;
        for m in 0..net.members.len() {
            let others = net
                .members
                .iter()
                .enumerate()
                .filter(|&(i, _)| i != m)
                .map(|(_, &(d, k))| devices[d].pin_output(k));
            let drive = combine(net.board, others);
            if net.told[m] != Some(drive) {
                net.told[m] = Some(drive);
                let (d, k) = net.members[m];
                if catch_up {
                    devices[d].advance_to(cycle);
                }
                devices[d].pin_driven(k, drive, cycle, hz);
                told = true;
            }
        }
        told
    }

    /// The level board pin `p` reads, with `settled` for a wire nothing
    /// drives.
    pub fn level(&self, devices: &[&mut dyn PinDevice], p: usize, settled: bool) -> bool {
        match self.nets.iter().find(|n| n.board_pin == Some(p)) {
            Some(net) => wire_level(
                net.board,
                net.members.iter().map(|&(d, k)| devices[d].pin_output(k)),
                settled,
            ),
            None => settled,
        }
    }

    /// The first cycle any part has an output change of its own due.
    pub fn next_change(&self, devices: &[&mut dyn PinDevice]) -> Option<u64> {
        self.parts
            .iter()
            .filter_map(|&d| devices[d].next_change())
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_the_board_drives_reads_what_the_board_drives() {
        assert!(wire_level(PinDrive::High, [PinDrive::Low], false));
        assert!(!wire_level(PinDrive::Low, [PinDrive::High], true));
    }

    #[test]
    fn an_input_reads_the_parts_on_its_wire_before_the_voltage() {
        use PinDrive::*;
        // An open-drain part pulling low wins over the board's pull-up.
        assert!(!wire_level(PullUp, [Low], true));
        // Released everywhere: the pull-up, and without it the voltage.
        assert!(wire_level(PullUp, [Released], false));
        assert!(!wire_level(Released, [Released], false));
        assert!(wire_level(Released, [Released], true));
        // A part driving high.
        assert!(wire_level(Released, [High], false));
        // Two parts disagreeing: low wins, as on a wired-AND line.
        assert!(!wire_level(Released, [High, Low], true));
        // Nothing attached at all.
        assert!(wire_level(Released, [], true));
    }

    #[test]
    fn an_esp32_pull_down_reads_low_unless_something_pulls_harder() {
        use PinDrive::*;
        // The ESP32-C3's pull-down on a wire nothing else drives.
        assert!(!wire_level(PullDown, [Released], true));
        assert_eq!(combine(Released, [PullDown]), PullDown);
        // A part driving high wins, and so does a part's pull-up.
        assert!(wire_level(PullDown, [High], false));
        assert_eq!(combine(PullDown, [PullUp]), PullUp);
        assert_eq!(combine(PullUp, [PullDown]), PullUp);
    }

    /// A D flip-flop on clock (pin 0), data (pin 1) and Q (pin 2), which
    /// remembers everything it was told.
    struct Flop {
        nodes: Vec<NodeRef>,
        clock: bool,
        data: bool,
        q: bool,
        heard: Vec<(usize, PinDrive, u64)>,
    }

    impl Flop {
        fn new(nodes: [NodeRef; 3], q: bool) -> Self {
            Flop {
                nodes: nodes.to_vec(),
                clock: false,
                data: false,
                q,
                heard: Vec::new(),
            }
        }
    }

    impl PinDevice for Flop {
        fn device_nodes(&self) -> Vec<NodeRef> {
            self.nodes.clone()
        }
        fn pin_driven(&mut self, pin: usize, drive: PinDrive, cycle: u64, _hz: u64) {
            self.heard.push((pin, drive, cycle));
            let high = drive.level().unwrap_or(false);
            match pin {
                0 => {
                    if high && !self.clock {
                        self.q = self.data;
                    }
                    self.clock = high;
                }
                1 => self.data = high,
                _ => {}
            }
        }
        fn pin_output(&self, pin: usize) -> PinDrive {
            match (pin, self.q) {
                (2, true) => PinDrive::High,
                (2, false) => PinDrive::Low,
                _ => PinDrive::Released,
            }
        }
    }

    #[test]
    fn a_chain_on_a_shared_clock_takes_the_old_bit_whatever_order_it_is_in() {
        // The board clocks node 10 and reads node 20. Flop `near` has Q on
        // 20 and data on 30; flop `far` drives 30 and starts with Q high. On
        // each clock edge `near` must take what `far` held before the edge.
        for near_first in [true, false] {
            let mut near = Flop::new([10, 30, 20], false);
            let mut far = Flop::new([10, 40, 30], true);
            let mut devices: Vec<&mut dyn PinDevice> = if near_first {
                vec![&mut near, &mut far]
            } else {
                vec![&mut far, &mut near]
            };
            let mut w = Wiring::new(&[10, 20], &devices, |n| n).expect("attached");
            assert_eq!(w.board_pins(), vec![0, 1]);

            w.board_drove(&mut devices, 0, PinDrive::Low, 0, 16);
            w.board_drove(&mut devices, 1, PinDrive::Released, 0, 16);
            w.settle(&mut devices, 0, 16);
            assert!(!w.level(&devices, 1, false), "near's Q starts low");

            w.board_drove(&mut devices, 0, PinDrive::High, 100, 16);
            w.settle(&mut devices, 101, 16);
            assert!(w.level(&devices, 1, false), "near took far's old high");
            w.board_drove(&mut devices, 0, PinDrive::Low, 200, 16);
            w.board_drove(&mut devices, 0, PinDrive::High, 300, 16);
            w.settle(&mut devices, 301, 16);
            assert!(!w.level(&devices, 1, false), "and then far's low");
        }
    }

    #[test]
    fn a_part_hears_what_the_others_do_to_its_wire_not_its_own_output() {
        // One flop's Q on the board's input pin: the flop is told the wire is
        // released, not driven low by itself; the board reads the low.
        let mut flop = Flop::new([10, 11, 20], false);
        let mut devices: Vec<&mut dyn PinDevice> = vec![&mut flop];
        let mut w = Wiring::new(&[20], &devices, |n| n).expect("attached");
        w.board_drove(&mut devices, 0, PinDrive::PullUp, 5, 16);
        w.settle(&mut devices, 5, 16);
        assert!(!w.level(&devices, 0, true), "Q low beats the pull-up");
        drop(devices);
        assert_eq!(flop.heard, vec![(2, PinDrive::PullUp, 5)]);
    }

    #[test]
    fn nets_go_by_node_labels_join_them_and_ground_joins_nothing() {
        // Board pins on 3, 0 (grounded) and 9, which a label joins to 8. One
        // flop has pins on 3, 0 and 8; another sits on 50, 51 and 52, wired to
        // nothing the board or the first one is on.
        let canonical = |n: NodeRef| if n == 9 { 8 } else { n };
        let mut a = Flop::new([3, 0, 8], false);
        let mut b = Flop::new([50, 51, 52], false);
        let devices: Vec<&mut dyn PinDevice> = vec![&mut a, &mut b];
        let w = Wiring::new(&[3, 0, 9], &devices, canonical).expect("attached");
        assert_eq!(w.board_pins(), vec![0, 2]);
        assert_eq!(w.parts, vec![0], "the second flop is not involved");

        let mut c = Flop::new([60, 61, 62], false);
        let devices: Vec<&mut dyn PinDevice> = vec![&mut c];
        assert!(Wiring::new(&[3, 9], &devices, canonical).is_none());
    }
}
