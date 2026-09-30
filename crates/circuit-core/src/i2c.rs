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
//! A slave offers its reads one of two ways:
//!
//! * a queue ([`set_readable`](I2cBus::set_readable)): the bytes a read
//!   returns, whatever was written before it. Exact for a device like the
//!   PCF8574, which reads back a port only the master changes.
//! * a register file behind an address pointer
//!   ([`set_registers`](I2cBus::set_registers)), as nearly every sensor and
//!   clock has: the first byte written after the address sets the pointer,
//!   later ones land in registers, reads come from the pointer, and each
//!   byte moves it on. The master tells its snapshot what it does as it
//!   happens ([`I2cSnapshot::note`]), so "write the register number, then
//!   read" is answered from the right register inside the same run. The
//!   slave follows the same rules when it replays the traffic
//!   ([`RegisterPointer`]), so its own registers end up where the
//!   snapshot's did.
//!
//! Either way the values are the slave's as of the start of the step: a
//! reading that changes with time changes between steps.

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

/// The address pointer in front of a register file, as a transaction moves
/// it: set by the first byte written after the address, moved on by every
/// byte written or read after that, wrapping at the end of the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegisterPointer {
    pub ptr: u8,
    /// A write transaction has begun and its first byte is still to come.
    expect_pointer: bool,
}

impl RegisterPointer {
    /// Follow one event of traffic addressed to this device, whose file is
    /// `len` registers long. Returns the (register, value) a written byte
    /// lands in.
    pub fn follow(&mut self, ev: &I2cEvent, len: usize) -> Option<(u8, u8)> {
        let len = len.clamp(1, 256);
        let step = |p: u8| ((p as usize + 1) % len) as u8;
        match *ev {
            I2cEvent::Addressed { read, .. } => {
                self.expect_pointer = !read;
                None
            }
            I2cEvent::Written(b) => {
                if std::mem::take(&mut self.expect_pointer) {
                    self.ptr = ((b as usize) % len) as u8;
                    None
                } else {
                    let at = self.ptr;
                    self.ptr = step(at);
                    Some((at, b))
                }
            }
            I2cEvent::Read { .. } => {
                self.ptr = step(self.ptr);
                None
            }
            I2cEvent::Stopped => {
                self.expect_pointer = false;
                None
            }
        }
    }
}

/// A slave that answers reads from its own logic, not from a queue: a
/// device model the snapshot holds a copy of and drives as the master works,
/// so a write that changes what a later read returns (a register pointer, a
/// range, waking up) is answered within the same run. The element replays
/// the same traffic on its own model afterwards ([`I2cBus::take_inbox`]),
/// which leaves the two in the same state.
pub trait I2cTarget: std::fmt::Debug {
    /// Follow one event of traffic addressed to this device. For a
    /// [`I2cEvent::Read`] that means moving on past the byte read.
    fn event(&mut self, ev: &I2cEvent);
    /// The byte a master clocks in next, moving on past it.
    fn read(&mut self) -> u8;
    fn box_clone(&self) -> Box<dyn I2cTarget>;
}

impl Clone for Box<dyn I2cTarget> {
    fn clone(&self) -> Self {
        self.box_clone()
    }
}

/// The plain register file behind a pointer, as a target.
#[derive(Clone, Debug)]
pub struct RegisterFile {
    pub mem: Vec<u8>,
    pub pointer: RegisterPointer,
}

impl I2cTarget for RegisterFile {
    fn event(&mut self, ev: &I2cEvent) {
        if let Some((at, v)) = self.pointer.follow(ev, self.mem.len()) {
            if let Some(slot) = self.mem.get_mut(at as usize) {
                *slot = v;
            }
        }
    }

    fn read(&mut self) -> u8 {
        let byte = self
            .mem
            .get(self.pointer.ptr as usize)
            .copied()
            .unwrap_or(RELEASED);
        self.event(&I2cEvent::Read { byte, ack: true });
        byte
    }

    fn box_clone(&self) -> Box<dyn I2cTarget> {
        Box::new(self.clone())
    }
}

/// What a master can see of the bus for the span of one timestep: which
/// addresses answer, and what each of them has to be read — a queue, or a
/// copy of the device's model.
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
    /// Slaves with a model, which take precedence over a queue.
    targets: Vec<(u8, Box<dyn I2cTarget>)>,
    /// The address of the transaction under way, while one is — carried in
    /// from the last step when a transaction spans the boundary.
    current: Option<u8>,
}

impl I2cSnapshot {
    /// Put a slave with a model into the snapshot.
    pub fn add_target(&mut self, addr: u8, target: Box<dyn I2cTarget>) {
        let addr = addr & 0x7F;
        self.present |= 1u128 << addr;
        self.targets.retain(|(a, _)| *a != addr);
        self.targets.push((addr, target));
    }

    /// Put a plain register file into the snapshot: its registers and where
    /// its pointer stands.
    pub fn add_registers(&mut self, addr: u8, mem: &[u8], pointer: RegisterPointer) {
        let file = RegisterFile {
            mem: mem.to_vec(),
            pointer,
        };
        self.add_target(addr, Box::new(file));
    }

    /// Tell the snapshot what the master just did — every address, byte
    /// written and STOP, as it happens — so a slave's model moves with it.
    /// Reads move it through [`I2cSnapshot::take_readable`].
    pub fn note(&mut self, ev: &I2cEvent) {
        if let I2cEvent::Addressed { addr, ack, .. } = *ev {
            self.current = ack.then_some(addr & 0x7F);
        }
        let Some(addr) = self.current else {
            return;
        };
        if matches!(ev, I2cEvent::Read { .. }) {
            return;
        }
        if let Some((_, t)) = self.targets.iter_mut().find(|(a, _)| *a == addr) {
            t.event(ev);
        }
        if matches!(ev, I2cEvent::Stopped) {
            self.current = None;
        }
    }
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
        if let Some((_, t)) = self.targets.iter_mut().find(|(a, _)| *a == addr) {
            return t.read();
        }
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
    /// Or a copy of its model, for a slave that has one.
    target: Option<Box<dyn I2cTarget>>,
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
    /// Nodes that are one signal under two numbers (a labelled node and its
    /// post), as a link towards the group's lowest node — the same joins
    /// [`crate::pin_trace::PinTraces`] keeps, so a bus can run through labels.
    joined: Vec<(NodeRef, NodeRef)>,
}

impl I2cBus {
    /// Record that `a` and `b` are one signal. Called from `stamp`, so the
    /// joins are rebuilt after every analysis ([`I2cBus::clear_joins`]).
    pub fn join(&mut self, a: NodeRef, b: NodeRef) {
        let (ra, rb) = (self.canonical(a), self.canonical(b));
        if ra != rb {
            let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
            self.joined.push((hi, lo));
        }
    }

    /// Forget the joins, before an analysis stamps them again.
    pub fn clear_joins(&mut self) {
        self.joined.clear();
    }

    /// The node a group of joined nodes is known by.
    fn canonical(&self, node: NodeRef) -> NodeRef {
        let mut n = node;
        while let Some(&(_, parent)) = self.joined.iter().find(|(child, _)| *child == n) {
            n = parent;
        }
        n
    }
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
        let (sda, scl) = (self.canonical(sda), self.canonical(scl));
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
                    target: None,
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

    /// Answer reads from a copy of the slave's model instead of a queue
    /// ([`I2cTarget`]), as it stands after the slave replayed its traffic.
    pub fn set_target(&mut self, seat: I2cSeat, target: Box<dyn I2cTarget>) {
        if let Some(s) = self.seat_mut(seat) {
            s.target = Some(target);
        }
    }

    /// Answer reads from a plain register file: the registers as they stand
    /// and the slave's pointer ([`RegisterPointer`]).
    pub fn set_registers(&mut self, seat: I2cSeat, mem: &[u8], pointer: RegisterPointer) {
        let file = RegisterFile {
            mem: mem.to_vec(),
            pointer,
        };
        self.set_target(seat, Box::new(file));
    }

    /// What a master wired to `sda`/`scl` can see of the bus right now.
    pub fn snapshot(&self, sda: NodeRef, scl: NodeRef) -> I2cSnapshot {
        let (sda, scl) = (self.canonical(sda), self.canonical(scl));
        let mut snap = I2cSnapshot::default();
        if sda == scl {
            return snap;
        }
        for s in &self.slaves {
            if s.sda == sda && s.scl == scl {
                match &s.target {
                    Some(t) => snap.add_target(s.addr, t.clone()),
                    None => snap.add(s.addr, s.readable.iter().copied()),
                }
            }
        }
        // A transaction the last step left open goes on to the same slave.
        snap.current = self
            .addressed
            .iter()
            .find(|(a, b, _)| *a == sda && *b == scl)
            .and_then(|(_, _, id)| self.slaves.iter().find(|s| s.id == *id))
            .map(|s| s.addr);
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
        let (sda, scl) = (self.canonical(sda), self.canonical(scl));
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

    fn addressed(addr: u8, read: bool) -> I2cEvent {
        I2cEvent::Addressed {
            addr,
            read,
            ack: true,
        }
    }

    #[test]
    fn a_register_read_after_a_pointer_write_is_answered_in_the_same_run() {
        // The usual register read: write the register number, then a
        // repeated START and read from it, auto-incrementing. All inside one
        // run of the master, so the snapshot has to follow the pointer.
        let mut bus = I2cBus::default();
        bus.begin_step();
        let seat = bus.attach(SDA, SCL, 0x68).unwrap();
        bus.set_registers(seat, &[10, 11, 12, 13], RegisterPointer::default());
        let mut snap = bus.snapshot(SDA, SCL);
        assert!(snap.responds(0x68));
        snap.note(&addressed(0x68, false));
        snap.note(&I2cEvent::Written(2));
        snap.note(&addressed(0x68, true));
        assert_eq!(snap.take_readable(0x68), 12);
        assert_eq!(snap.take_readable(0x68), 13);
        // Past the end the pointer wraps to the first register.
        assert_eq!(snap.take_readable(0x68), 10);
    }

    #[test]
    fn bytes_written_after_the_pointer_land_in_the_snapshots_registers() {
        let mut bus = I2cBus::default();
        bus.begin_step();
        let seat = bus.attach(SDA, SCL, 0x68).unwrap();
        bus.set_registers(seat, &[0; 4], RegisterPointer::default());
        let mut snap = bus.snapshot(SDA, SCL);
        snap.note(&addressed(0x68, false));
        snap.note(&I2cEvent::Written(1));
        snap.note(&I2cEvent::Written(0xAB));
        snap.note(&I2cEvent::Written(0xCD));
        snap.note(&I2cEvent::Stopped);
        snap.note(&addressed(0x68, false));
        snap.note(&I2cEvent::Written(1));
        snap.note(&addressed(0x68, true));
        assert_eq!(snap.take_readable(0x68), 0xAB);
        assert_eq!(snap.take_readable(0x68), 0xCD);
    }

    #[test]
    fn a_register_pointer_follows_the_same_rules_on_the_slave_side() {
        let mut p = RegisterPointer::default();
        let len = 4;
        assert_eq!(p.follow(&addressed(0x68, false), len), None);
        assert_eq!(p.follow(&I2cEvent::Written(3), len), None, "the pointer");
        assert_eq!(p.follow(&I2cEvent::Written(7), len), Some((3, 7)));
        assert_eq!(p.ptr, 0, "wrapped");
        assert_eq!(p.follow(&I2cEvent::Stopped, len), None);
        assert_eq!(p.follow(&addressed(0x68, true), len), None);
        p.follow(&I2cEvent::Read { byte: 0, ack: true }, len);
        assert_eq!(p.ptr, 1, "a read moves the pointer on");
    }

    #[test]
    fn a_transaction_that_spans_two_steps_goes_on_to_the_same_slave() {
        // The address goes out at the end of one step; the register number
        // and the read come in the next. The slave replays the first step's
        // traffic on its own model before the second snapshot is taken.
        let mut bus = I2cBus::default();
        let mut model = RegisterFile {
            mem: vec![10, 11, 12, 13],
            pointer: RegisterPointer::default(),
        };
        bus.begin_step();
        let seat = bus.attach(SDA, SCL, 0x68).unwrap();
        bus.set_target(seat, Box::new(model.clone()));
        let mut snap = bus.snapshot(SDA, SCL);
        let first = [addressed(0x68, false)];
        for ev in &first {
            snap.note(ev);
        }
        bus.deliver(SDA, SCL, &first);

        bus.begin_step();
        let seat = bus.attach(SDA, SCL, 0x68).unwrap();
        for ev in bus.take_inbox(seat) {
            model.event(&ev);
        }
        bus.set_target(seat, Box::new(model.clone()));
        let mut snap = bus.snapshot(SDA, SCL);
        snap.note(&I2cEvent::Written(3));
        snap.note(&addressed(0x68, true));
        assert_eq!(snap.take_readable(0x68), 13);
    }

    #[test]
    fn a_label_joins_a_slave_to_a_masters_bus() {
        // A labelled node and its post are one signal under two numbers.
        let mut bus = I2cBus::default();
        bus.join(SDA, 9);
        bus.begin_step();
        let seat = bus.attach(9, SCL, ADDR).unwrap();
        assert!(bus.snapshot(SDA, SCL).responds(ADDR));
        bus.deliver(SDA, SCL, &[addressed(ADDR, false), I2cEvent::Written(7)]);
        assert_eq!(bus.take_inbox(seat).len(), 2);
        // A new analysis forgets the joins until the labels stamp again; the
        // seat taken through the join lapses a step later, as any does.
        bus.clear_joins();
        for _ in 0..2 {
            bus.begin_step();
            bus.attach(9, SCL, ADDR).unwrap();
        }
        assert!(!bus.snapshot(SDA, SCL).responds(ADDR));
    }

    #[test]
    fn a_queue_slave_is_unchanged_by_the_register_mode() {
        let mut bus = I2cBus::default();
        bus.begin_step();
        let seat = bus.attach(SDA, SCL, ADDR).unwrap();
        bus.set_readable(seat, [0x5A]);
        let mut snap = bus.snapshot(SDA, SCL);
        snap.note(&addressed(ADDR, false));
        snap.note(&I2cEvent::Written(1));
        assert_eq!(snap.take_readable(ADDR), 0x5A);
        assert_eq!(snap.take_readable(ADDR), RELEASED);
    }
}
