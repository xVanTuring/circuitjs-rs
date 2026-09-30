// SPDX-License-Identifier: GPL-2.0-or-later
//! Serial (UART) frames between elements, carried a byte at a time.
//!
//! CircuitJS1 has nothing like this; it is an original addition, for the
//! same reason as [`crate::i2c`]: a board meets the circuit once per
//! timestep, and at the Arduino core's `Serial.begin(9600)` a bit is 1667 CPU
//! cycles — twenty timesteps at the default 5 µs, but a fraction of one at
//! the step sizes firmware-heavy circuits run at. Decoding frames off step-end
//! voltages would only work at some step sizes.
//!
//! So a transmitter posts each byte it finishes, with its baud rate, on the
//! **node** its TX pin sits on, and a receiver reads, on the node its RX pin
//! sits on, the bytes posted there since it last looked. Wiring decides who
//! hears whom, as on the bench; callers hand in canonical nodes
//! ([`crate::pin_trace::PinTraces::canonical`]) so a label carries a line as
//! a wire does. A receiver set to a different baud rate (more than 5 % off)
//! would see garbage on the bench; here it counts a framing error and gets
//! nothing. Parity, stop bits and break conditions are not carried.
//!
//! Bytes are kept for two timesteps, so a receiver placed before the
//! transmitter in the element list still reads them, a step later.

use crate::elm::NodeRef;

/// How far apart two baud rates may be and still understand each other.
pub const BAUD_TOLERANCE: f64 = 0.05;

/// One byte on a line.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Posted {
    node: NodeRef,
    byte: u8,
    baud: f64,
    step: u64,
    seq: u64,
}

/// What a receiver makes of what arrived.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Received {
    pub bytes: Vec<u8>,
    /// Frames sent at a baud rate this receiver does not understand.
    pub framing_errors: u32,
}

/// Every serial line in the circuit, keyed by node.
#[derive(Clone, Debug, Default)]
pub struct UartBus {
    posted: Vec<Posted>,
    step: u64,
    next_seq: u64,
}

impl UartBus {
    /// Start a timestep: bytes older than the last step are dropped.
    pub fn begin_step(&mut self) {
        self.step += 1;
        let step = self.step;
        self.posted.retain(|p| p.step + 1 >= step);
    }

    /// Put `byte` on the line at `node`, sent at `baud` bits a second.
    pub fn send(&mut self, node: NodeRef, byte: u8, baud: f64) {
        self.next_seq += 1;
        self.posted.push(Posted {
            node,
            byte,
            baud,
            step: self.step,
            seq: self.next_seq,
        });
    }

    /// What has arrived at `node` for a receiver at `baud` since `cursor`
    /// (which it keeps between calls; start it at 0).
    pub fn receive(&self, node: NodeRef, baud: f64, cursor: &mut u64) -> Received {
        let mut out = Received::default();
        let since = *cursor;
        for p in self.posted.iter().filter(|p| p.seq > since) {
            *cursor = p.seq;
            if p.node != node {
                continue;
            }
            if (p.baud - baud).abs() <= BAUD_TOLERANCE * baud {
                out.bytes.push(p.byte);
            } else {
                out.framing_errors += 1;
            }
        }
        out
    }

    /// Forget everything, as an analysis renumbers the nodes.
    pub fn clear(&mut self) {
        self.posted.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receiver_on_the_same_node_gets_the_bytes_in_order_once() {
        let mut bus = UartBus::default();
        bus.begin_step();
        bus.send(3, b'h', 9600.0);
        bus.send(3, b'i', 9600.0);
        bus.send(4, b'x', 9600.0);
        let mut cursor = 0;
        assert_eq!(bus.receive(3, 9600.0, &mut cursor).bytes, b"hi");
        assert!(bus.receive(3, 9600.0, &mut cursor).bytes.is_empty());
    }

    #[test]
    fn a_receiver_at_another_baud_rate_counts_framing_errors() {
        let mut bus = UartBus::default();
        bus.begin_step();
        bus.send(3, b'a', 9600.0);
        // 2 % off (the Uno's 115200 is really 117647): still understood.
        bus.send(3, b'b', 117_647.0);
        let mut c = 0;
        assert_eq!(
            bus.receive(3, 9600.0, &mut c),
            Received {
                bytes: b"a".to_vec(),
                framing_errors: 1
            }
        );
        let mut c = 0;
        assert_eq!(bus.receive(3, 115_200.0, &mut c).bytes, b"b");
    }

    #[test]
    fn bytes_last_a_step_for_a_receiver_that_looks_first() {
        let mut bus = UartBus::default();
        bus.begin_step();
        let mut c = 0;
        assert!(bus.receive(3, 9600.0, &mut c).bytes.is_empty());
        bus.send(3, b'z', 9600.0);
        bus.begin_step();
        assert_eq!(bus.receive(3, 9600.0, &mut c).bytes, b"z");
        bus.begin_step();
        bus.begin_step();
        let mut late = 0;
        assert!(bus.receive(3, 9600.0, &mut late).bytes.is_empty(), "gone");
    }
}
