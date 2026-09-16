// SPDX-License-Identifier: GPL-2.0-or-later
//! The I²C bus between elements, carried one transaction at a time.
//!
//! CircuitJS1 has nothing like this — it is an original addition that exists
//! for one reason: **SDA and SCL cannot carry I²C in this simulator.** The
//! Arduino element runs its core once per accepted timestep
//! ([`crate::elm::arduino`]), so the CPU only meets the outside world at
//! timestep boundaries, and the TWI peripheral drives no pins at all
//! ([`crate::avr::twi`]). At the Arduino core's own `Wire.begin()` an SCL
//! period is 160 CPU cycles — two timesteps at the default 5 µs — and a byte
//! is nine of those. Reconstructing bits off two sampled wires at that rate
//! would need the TWI rewritten to drive open-drain pins *and* a timestep
//! under a microsecond, and it would still be sampling, not listening.
//!
//! So the wires stay wires and the protocol moves up a level:
//!
//! * A slave [`attach`](I2cBus::attach)es itself each timestep to the pair of
//!   **nodes** its SDA and SCL posts sit on, together with the address it
//!   answers to. Wiring therefore still decides everything — a slave the
//!   sketch has not wired to A4/A5 is on a different node pair and is as
//!   invisible as it is today.
//! * A master takes a [`snapshot`](I2cBus::snapshot) of its own node pair
//!   before it runs, which is all its core ever sees of the circuit: an
//!   address either answers or it does not. That is what makes the
//!   acknowledge synchronous without handing [`crate::avr::Avr`] a reference
//!   to the solver.
//! * What the master did comes back as a stream of [`I2cEvent`]s, which
//!   [`deliver`](I2cBus::deliver) routes to whichever slave each transaction
//!   addressed. The slave replays the stream in its own `step_finished`.
//!
//! What this costs is recorded with the project's other deliberate
//! deviations: no bus capacitance, no clock stretching, no arbitration, no
//! bit-level timing. What it keeps is the part a sketch can tell apart —
//! byte order, transaction boundaries, and an acknowledge that depends on
//! something really being wired to those two pins.
//!
//! Reads are one timestep stale by construction: a slave queues bytes with
//! [`set_readable`](I2cBus::set_readable) and the master reads them out of
//! its snapshot. For the devices this was built for that is exact — a
//! PCF8574 reads back a port that only the master changes — and the module
//! comment on each slave says so where it is not.

use std::collections::VecDeque;

use crate::elm::NodeRef;

/// A byte clocked in off a bus nobody drives: released SDA is pulled high.
/// The same value [`crate::avr::twi`] uses, for the same reason.
pub const RELEASED: u8 = 0xFF;

/// One thing a master did on the wire, in the order it happened.
///
/// A slave replays this stream instead of watching SDA and SCL — see the
/// module comment for why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum I2cEvent {
    /// An address byte went out. `read` is its lowest bit, and `ack` says
    /// whether anything on this bus answered to `addr`.
    Addressed { addr: u8, read: bool, ack: bool },
    /// A data byte written to whatever was addressed last.
    Written(u8),
    /// A byte the master clocked in. `ack` is the master's own acknowledge,
    /// which it leaves clear on the last byte it wants.
    Read { byte: u8, ack: bool },
    /// A STOP condition ended the transaction.
    Stopped,
}

/// What a master can see of the bus for the span of one timestep: which
/// addresses answer, and what each of them has queued up to be read.
///
/// The master works from this copy rather than from the slaves themselves,
/// which is what keeps [`crate::avr::Avr`] free of the solver: the core never
/// learns that nodes, elements or a matrix exist.
#[derive(Clone, Debug, Default)]
pub struct I2cSnapshot {
    /// One bit per 7-bit address.
    present: u128,
    /// Bytes each slave has queued, in address order.
    readable: Vec<(u8, VecDeque<u8>)>,
}

impl I2cSnapshot {
    /// Put a slave into the snapshot with the bytes it has ready.
    pub fn add(&mut self, addr: u8, readable: impl IntoIterator<Item = u8>) {
        let addr = addr & 0x7F;
        self.present |= 1u128 << addr;
        let queue: VecDeque<u8> = readable.into_iter().collect();
        match self.readable.iter_mut().find(|(a, _)| *a == addr) {
            Some((_, q)) => q.extend(queue),
            None => self.readable.push((addr, queue)),
        }
    }

    /// Does anything on this bus answer to `addr`? This is the whole of the
    /// acknowledge decision.
    pub fn responds(&self, addr: u8) -> bool {
        addr < 128 && self.present & (1u128 << addr) != 0
    }

    /// Nothing is wired to this master's two pins.
    pub fn is_empty(&self) -> bool {
        self.present == 0
    }

    /// Take the next byte `addr` has queued. An addressed slave that has run
    /// out reads as [`RELEASED`] — the same all-ones an absent one gives,
    /// since in both cases nobody is pulling SDA down.
    pub fn take_readable(&mut self, addr: u8) -> u8 {
        let addr = addr & 0x7F;
        match self.readable.iter_mut().find(|(a, _)| *a == addr) {
            Some((_, q)) => q.pop_front().unwrap_or(RELEASED),
            None => RELEASED,
        }
    }
}

/// A slave's handle on its own seat.
///
/// Deliberately not an index: seats are dropped when the element behind them
/// goes away, which moves every later one. A handle that survives that is the
/// difference between a display reading its own traffic and reading its
/// neighbour's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct I2cSeat(u64);

/// One slave's seat on the bus.
#[derive(Clone, Debug)]
struct I2cSlave {
    id: u64,
    sda: NodeRef,
    scl: NodeRef,
    addr: u8,
    /// Traffic addressed to it that it has not replayed yet.
    inbox: Vec<I2cEvent>,
    /// What it has ready for a master to read.
    readable: VecDeque<u8>,
    /// Attached again this timestep. An element that has been deleted stops
    /// refreshing this and drops off the bus.
    live: bool,
}

/// Every I²C slave in the circuit, keyed by the nodes its two wires sit on.
///
/// This lives on [`crate::sim::State`], which is the one thing every element
/// gets a mutable reference to, so it is how two elements that are wired
/// together reach each other without either of them knowing the other exists.
#[derive(Clone, Debug, Default)]
pub struct I2cBus {
    slaves: Vec<I2cSlave>,
    next_id: u64,
    /// Which slave each bus is in the middle of talking to, by seat id.
    ///
    /// A transaction does not arrive all at once. One transfer at the Arduino
    /// core's 100 kHz is 1440 CPU cycles and a timestep is 80, so a master
    /// hands over its traffic in fragments — the address in one step, each
    /// data byte twenty steps later, the STOP later still. Who was addressed
    /// therefore has to outlive a single [`I2cBus::deliver`], or every byte
    /// after the address goes nowhere.
    addressed: Vec<(NodeRef, NodeRef, u64)>,
}

impl I2cBus {
    /// Start a timestep: everything on the bus has to attach again to stay.
    ///
    /// Called once per timestep by the simulation loop, before any element's
    /// `start_iteration`. No grace period is needed, and none is given: every
    /// element's `start_iteration` runs before any element's `step_finished`,
    /// so a slave has always attached by the time a master looks.
    pub fn begin_step(&mut self) {
        self.slaves.retain(|s| s.live);
        for s in &mut self.slaves {
            s.live = false;
        }
        // A transaction aimed at a slave that has just left the circuit has
        // nowhere to go; drop the bookmark with it.
        let live: Vec<u64> = self.slaves.iter().map(|s| s.id).collect();
        self.addressed.retain(|(_, _, id)| live.contains(id));
    }

    /// A slave announces itself on the node pair its two posts sit on, and
    /// gets back the slot to collect its traffic from.
    ///
    /// Two wires on the same node are not a bus — they are a short — so that
    /// case never attaches, which also keeps a pair of unconnected posts from
    /// pretending to be wired together.
    pub fn attach(&mut self, sda: NodeRef, scl: NodeRef, addr: u8) -> Option<I2cSeat> {
        if sda == scl {
            return None;
        }
        let addr = addr & 0x7F;
        let slot = match self
            .slaves
            .iter()
            .position(|s| s.sda == sda && s.scl == scl && s.addr == addr)
        {
            Some(i) => i,
            None => {
                self.next_id += 1;
                self.slaves.push(I2cSlave {
                    id: self.next_id,
                    sda,
                    scl,
                    addr,
                    inbox: Vec::new(),
                    readable: VecDeque::new(),
                    live: false,
                });
                self.slaves.len() - 1
            }
        };
        self.slaves[slot].live = true;
        Some(I2cSeat(self.slaves[slot].id))
    }

    fn seat_mut(&mut self, seat: I2cSeat) -> Option<&mut I2cSlave> {
        self.slaves.iter_mut().find(|s| s.id == seat.0)
    }

    /// Collect the traffic addressed to one slave since it last looked.
    pub fn take_inbox(&mut self, seat: I2cSeat) -> Vec<I2cEvent> {
        match self.seat_mut(seat) {
            Some(s) => std::mem::take(&mut s.inbox),
            None => Vec::new(),
        }
    }

    /// Replace what a slave has ready to be read.
    pub fn set_readable(&mut self, seat: I2cSeat, bytes: impl IntoIterator<Item = u8>) {
        if let Some(s) = self.seat_mut(seat) {
            s.readable = bytes.into_iter().collect();
        }
    }

    /// What a master wired to `sda`/`scl` can see of the bus right now.
    pub fn snapshot(&self, sda: NodeRef, scl: NodeRef) -> I2cSnapshot {
        let mut snap = I2cSnapshot::default();
        if sda == scl {
            return snap;
        }
        for s in &self.slaves {
            if s.sda == sda && s.scl == scl {
                snap.add(s.addr, s.readable.iter().copied());
            }
        }
        snap
    }

    /// Route a master's traffic to the slaves it was talking to.
    ///
    /// Addressing is what selects a slave, and everything up to the next
    /// address or STOP belongs to it — exactly the rule the wire itself
    /// enforces. Traffic for an address nobody answers is dropped, since on
    /// a real bus nothing was listening either.
    ///
    /// A repeated START ends the previous slave's transaction as surely as a
    /// STOP does — it lets go of the bus either way — so one arrives in its
    /// inbox as [`I2cEvent::Stopped`].
    pub fn deliver(&mut self, sda: NodeRef, scl: NodeRef, traffic: &[I2cEvent]) {
        if sda == scl || traffic.is_empty() {
            return;
        }
        // Pick up where the last fragment left off — see `addressed`.
        let mut target: Option<u64> = self
            .addressed
            .iter()
            .find(|(a, b, _)| *a == sda && *b == scl)
            .map(|(_, _, id)| *id);

        for ev in traffic {
            match *ev {
                I2cEvent::Addressed { addr, .. } => {
                    if let Some(id) = target {
                        self.push_to(id, I2cEvent::Stopped);
                    }
                    target = self
                        .slaves
                        .iter()
                        .find(|s| s.sda == sda && s.scl == scl && s.addr == addr)
                        .map(|s| s.id);
                    if let Some(id) = target {
                        self.push_to(id, *ev);
                    }
                }
                I2cEvent::Stopped => {
                    if let Some(id) = target {
                        self.push_to(id, *ev);
                    }
                    target = None;
                }
                _ => {
                    if let Some(id) = target {
                        self.push_to(id, *ev);
                    }
                }
            }
        }

        self.addressed.retain(|(a, b, _)| !(*a == sda && *b == scl));
        if let Some(id) = target {
            self.addressed.push((sda, scl, id));
        }
    }

    fn push_to(&mut self, id: u64, ev: I2cEvent) {
        if let Some(s) = self.slaves.iter_mut().find(|s| s.id == id) {
            s.inbox.push(ev);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SDA: NodeRef = 4;
    const SCL: NodeRef = 5;
    const ADDR: u8 = 0x27;

    #[test]
    fn a_master_sees_the_slave_wired_to_its_own_two_nodes() {
        let mut bus = I2cBus::default();
        bus.begin_step();
        bus.attach(SDA, SCL, ADDR).unwrap();

        // Wired together: the address answers.
        assert!(bus.snapshot(SDA, SCL).responds(ADDR));
        // Only that address does.
        assert!(!bus.snapshot(SDA, SCL).responds(0x3F));
        // A master on any other pair of nodes is on a different bus, which is
        // how "you forgot to wire SDA" stays indistinguishable from "there is
        // no display": both NACK.
        assert!(bus.snapshot(SDA, 9).is_empty());
        assert!(bus.snapshot(7, SCL).is_empty());
    }

    #[test]
    fn two_posts_on_one_node_are_a_short_not_a_bus() {
        // Unconnected posts can share a node number in degenerate circuits,
        // and a slave whose own SDA and SCL are shorted is miswired either
        // way. Neither end of the bus accepts it.
        let mut bus = I2cBus::default();
        assert_eq!(bus.attach(SDA, SDA, ADDR), None);
        assert!(bus.snapshot(SDA, SDA).is_empty());
    }

    #[test]
    fn traffic_reaches_the_slave_that_was_addressed() {
        let mut bus = I2cBus::default();
        bus.begin_step();
        let a = bus.attach(SDA, SCL, ADDR).unwrap();
        let b = bus.attach(SDA, SCL, 0x3F).unwrap();

        bus.deliver(
            SDA,
            SCL,
            &[
                I2cEvent::Addressed {
                    addr: ADDR,
                    read: false,
                    ack: true,
                },
                I2cEvent::Written(0x41),
                I2cEvent::Stopped,
                // A second transaction, to the other slave.
                I2cEvent::Addressed {
                    addr: 0x3F,
                    read: false,
                    ack: true,
                },
                I2cEvent::Written(0x42),
                I2cEvent::Stopped,
            ],
        );

        assert_eq!(
            bus.take_inbox(a),
            vec![
                I2cEvent::Addressed {
                    addr: ADDR,
                    read: false,
                    ack: true
                },
                I2cEvent::Written(0x41),
                I2cEvent::Stopped,
            ]
        );
        assert_eq!(
            bus.take_inbox(b),
            vec![
                I2cEvent::Addressed {
                    addr: 0x3F,
                    read: false,
                    ack: true
                },
                I2cEvent::Written(0x42),
                I2cEvent::Stopped,
            ]
        );
        // Taking it empties it.
        assert!(bus.take_inbox(a).is_empty());
    }

    #[test]
    fn a_repeated_start_closes_the_previous_slave_s_transaction() {
        // No STOP between the two addressings — the master kept the bus and
        // named someone else. The first slave has to see its transaction end
        // there anyway, or a half-finished command would still be open when
        // the master comes back to it.
        let mut bus = I2cBus::default();
        bus.begin_step();
        let a = bus.attach(SDA, SCL, ADDR).unwrap();
        let b = bus.attach(SDA, SCL, 0x3F).unwrap();

        bus.deliver(
            SDA,
            SCL,
            &[
                I2cEvent::Addressed {
                    addr: ADDR,
                    read: false,
                    ack: true,
                },
                I2cEvent::Written(0x41),
                I2cEvent::Addressed {
                    addr: 0x3F,
                    read: false,
                    ack: true,
                },
                I2cEvent::Written(0x42),
                I2cEvent::Stopped,
            ],
        );

        assert_eq!(
            bus.take_inbox(a),
            vec![
                I2cEvent::Addressed {
                    addr: ADDR,
                    read: false,
                    ack: true
                },
                I2cEvent::Written(0x41),
                I2cEvent::Stopped,
            ]
        );
        assert_eq!(
            bus.take_inbox(b),
            vec![
                I2cEvent::Addressed {
                    addr: 0x3F,
                    read: false,
                    ack: true
                },
                I2cEvent::Written(0x42),
                I2cEvent::Stopped,
            ]
        );
    }

    #[test]
    fn a_transaction_spread_over_several_timesteps_arrives_whole() {
        // This is how traffic really shows up. A transfer at 100 kHz is 1440
        // CPU cycles and a timestep is 80, so a master delivers the address
        // in one call, each data byte around eighteen calls later, and the
        // STOP later still. `deliver` used to start each call with nobody
        // addressed, which threw away every byte after the address — the
        // display stayed blank while the bus looked perfectly healthy.
        let mut bus = I2cBus::default();
        bus.begin_step();
        let a = bus.attach(SDA, SCL, ADDR).unwrap();

        let fragments = [
            vec![I2cEvent::Addressed {
                addr: ADDR,
                read: false,
                ack: true,
            }],
            vec![I2cEvent::Written(0x41)],
            vec![I2cEvent::Written(0x42)],
            vec![I2cEvent::Stopped],
        ];
        for frag in &fragments {
            bus.begin_step();
            bus.attach(SDA, SCL, ADDR).unwrap();
            bus.deliver(SDA, SCL, frag);
        }

        assert_eq!(
            bus.take_inbox(a),
            vec![
                I2cEvent::Addressed {
                    addr: ADDR,
                    read: false,
                    ack: true
                },
                I2cEvent::Written(0x41),
                I2cEvent::Written(0x42),
                I2cEvent::Stopped,
            ]
        );

        // And once the STOP has gone by, a stray byte belongs to nobody.
        bus.begin_step();
        bus.attach(SDA, SCL, ADDR).unwrap();
        bus.deliver(SDA, SCL, &[I2cEvent::Written(0x43)]);
        assert!(
            bus.take_inbox(a).is_empty(),
            "a byte outside a transaction is not addressed to anyone"
        );
    }

    #[test]
    fn traffic_for_an_address_nobody_answers_is_dropped() {
        let mut bus = I2cBus::default();
        bus.begin_step();
        let a = bus.attach(SDA, SCL, ADDR).unwrap();
        bus.deliver(
            SDA,
            SCL,
            &[
                I2cEvent::Addressed {
                    addr: 0x50,
                    read: false,
                    ack: false,
                },
                I2cEvent::Written(0x41),
                I2cEvent::Stopped,
            ],
        );
        assert!(bus.take_inbox(a).is_empty());
    }

    #[test]
    fn a_slave_that_stops_attaching_drops_off_the_bus() {
        let mut bus = I2cBus::default();
        bus.begin_step();
        bus.attach(SDA, SCL, ADDR).unwrap();
        assert!(bus.snapshot(SDA, SCL).responds(ADDR));

        // The step it attached in still counts — a master's `step_finished`
        // comes after every element's `start_iteration`.
        bus.begin_step();
        assert!(bus.snapshot(SDA, SCL).responds(ADDR));
        // The next step without an `attach` is a deleted element.
        bus.begin_step();
        assert!(bus.snapshot(SDA, SCL).is_empty());
    }

    #[test]
    fn a_master_reads_what_the_slave_queued_and_ones_after_that() {
        let mut bus = I2cBus::default();
        bus.begin_step();
        let a = bus.attach(SDA, SCL, ADDR).unwrap();
        bus.set_readable(a, [0x12, 0x34]);

        let mut snap = bus.snapshot(SDA, SCL);
        assert_eq!(snap.take_readable(ADDR), 0x12);
        assert_eq!(snap.take_readable(ADDR), 0x34);
        // Queue exhausted: SDA is released, so the master clocks in all ones —
        // the same thing an absent slave gives it.
        assert_eq!(snap.take_readable(ADDR), RELEASED);
        assert_eq!(snap.take_readable(0x50), RELEASED);
    }

    #[test]
    fn a_seat_still_names_its_own_slave_after_a_neighbour_leaves() {
        // Seats were once handed out as indices into the list, which the
        // `retain` in `begin_step` quietly renumbers: delete the first of two
        // displays and the second one's handle started naming the gap the
        // first one left. Whatever a slave holds has to keep meaning the same
        // slave.
        let mut bus = I2cBus::default();
        bus.begin_step();
        bus.attach(SDA, SCL, ADDR).unwrap();
        let second = bus.attach(SDA, SCL, 0x3F).unwrap();

        // The next step, only the second one attaches — the first element is
        // gone — so the first seat is dropped and the list shifts under it.
        bus.begin_step();
        let second_again = bus.attach(SDA, SCL, 0x3F).unwrap();
        assert_eq!(second, second_again, "the same slave keeps the same seat");

        bus.deliver(
            SDA,
            SCL,
            &[
                I2cEvent::Addressed {
                    addr: 0x3F,
                    read: false,
                    ack: true,
                },
                I2cEvent::Written(0x42),
            ],
        );
        assert_eq!(
            bus.take_inbox(second),
            vec![
                I2cEvent::Addressed {
                    addr: 0x3F,
                    read: false,
                    ack: true
                },
                I2cEvent::Written(0x42),
            ],
            "the surviving slave reads its own traffic, not the departed one's"
        );
    }

    #[test]
    fn attaching_twice_keeps_one_seat() {
        let mut bus = I2cBus::default();
        bus.begin_step();
        let first = bus.attach(SDA, SCL, ADDR).unwrap();
        // `start_iteration` runs once per timestep, but a re-analysis can put
        // an element through it again; the seat is keyed by wiring and
        // address, so it is the same seat.
        let again = bus.attach(SDA, SCL, ADDR).unwrap();
        assert_eq!(first, again);
        assert_eq!(bus.slaves.len(), 1);
    }
}
