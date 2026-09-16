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

/// One board pin sharing a node with one device pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// Index into the board's pin nodes.
    pub board_pin: usize,
    /// Index into the devices.
    pub device: usize,
    /// The device's own pin index.
    pub pin: usize,
}

/// Which board pins share a node with which device pins. `canonical` maps a
/// node to the one its group is known by, so a label joins pins as a wire
/// does ([`crate::pin_trace::PinTraces::canonical`]). Ground is nobody's
/// signal and joins nothing.
pub fn attach(
    board_nodes: &[NodeRef],
    device_nodes: &[Vec<NodeRef>],
    canonical: impl Fn(NodeRef) -> NodeRef,
) -> Vec<Attachment> {
    let mut out = Vec::new();
    for (board_pin, &b) in board_nodes.iter().enumerate() {
        if b <= 0 {
            continue;
        }
        let b = canonical(b);
        for (device, nodes) in device_nodes.iter().enumerate() {
            for (pin, &n) in nodes.iter().enumerate() {
                if n > 0 && canonical(n) == b {
                    out.push(Attachment {
                        board_pin,
                        device,
                        pin,
                    });
                }
            }
        }
    }
    out
}

/// The level a board reads on a pin: its own drive if it drives one; else
/// low if anything attached pulls low, high if anything drives or pulls high
/// (the board's own pull-up included); else the node's voltage as last
/// solved, `settled`.
pub fn wire_level(
    board: PinDrive,
    devices: impl IntoIterator<Item = PinDrive>,
    settled: bool,
) -> bool {
    if let Some(level) = board.level() {
        return level;
    }
    let mut high = board == PinDrive::PullUp;
    for d in devices {
        match d {
            PinDrive::Low => return false,
            PinDrive::High | PinDrive::PullUp => high = true,
            PinDrive::Released => {}
        }
    }
    high || settled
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
    fn pins_on_one_node_are_attached_and_labels_count_as_wires() {
        // Board pins on nodes 3, 4, 0 (grounded) and 9; a device with pins on
        // 4 and 7, another on 0 and 8. Node 9 is labelled into node 8.
        let canonical = |n: NodeRef| if n == 9 { 8 } else { n };
        let atts = attach(&[3, 4, 0, 9], &[vec![4, 7], vec![0, 8]], canonical);
        assert_eq!(
            atts,
            vec![
                Attachment {
                    board_pin: 1,
                    device: 0,
                    pin: 0
                },
                Attachment {
                    board_pin: 3,
                    device: 1,
                    pin: 1
                },
            ]
        );
    }
}
