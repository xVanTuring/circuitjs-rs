// SPDX-License-Identifier: GPL-2.0-or-later
//! What a firmware pin did inside a timestep, for the elements wired to it.
//!
//! CircuitJS1 has no counterpart; this exists for the same reason as
//! [`crate::i2c`]. A microcontroller element runs its core once per accepted
//! timestep and meets the solver only at the step's end, where a pin is a
//! voltage source at whatever level it was left. At 8000 cycles a step that is
//! half a millisecond of firmware between looks, so a pulse the firmware
//! finishes in between — `shiftOut`'s clock, a parallel LCD's enable strobe,
//! the width of a servo pulse — never reaches the circuit at all.
//!
//! The core keeps a cycle-stamped log of every pin change
//! ([`crate::avr::PortChange`]), and this is how it gets to the elements
//! that need it, keyed by node the way the I²C bus is:
//!
//! * An element that wants a node's edges [`watch`](PinTraces::watch)es it in
//!   `start_iteration`, every step.
//! * A board that drives pins [`publish`](PinTraces::publish)es, after its
//!   core has run, a [`PinTrace`] for each of its pins whose node is watched:
//!   what the pin was doing when the step began and every change since, with
//!   cycle stamps.
//! * The watcher [`take`](PinTraces::take)s the trace in `step_finished` and
//!   replays it in order.
//!
//! Wiring still decides everything: only a pin wired straight to the node —
//! through wires, not through a resistor — shares its number, and a trace
//! only says what the *pin* did. A pin that is an input ([`PinDrive::PullUp`],
//! [`PinDrive::Released`]) does not decide its node, so a watcher reads the
//! node's voltage for those stretches, as it would with no board at all.
//!
//! Element order decides whether a watcher sees the trace of the step it is
//! in or of the step before: `step_finished` runs down the element list, and
//! a watcher ahead of the board takes before the board has published. A
//! trace therefore waits one step to be taken, and two that pile up are
//! joined. The order is the same every step, so the lag is fixed and the
//! replay stays in sequence.

use crate::elm::NodeRef;

/// What a pin does to the node it is wired to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinDrive {
    /// An output driven low.
    Low,
    /// An output driven high.
    High,
    /// An input with its pull-up on: a weak high that anything else wins.
    PullUp,
    /// An input: the pin leaves the node alone.
    Released,
}

impl PinDrive {
    /// A pin as the AVR's registers describe it: its `DDRx` bit, and its
    /// level bit (the `PORTx` bit, or the compare output driving it).
    pub fn from_bits(output: bool, level: bool) -> Self {
        match (output, level) {
            (true, true) => PinDrive::High,
            (true, false) => PinDrive::Low,
            (false, true) => PinDrive::PullUp,
            (false, false) => PinDrive::Released,
        }
    }

    /// The logic level the pin forces on its node, when it forces one.
    pub fn level(self) -> Option<bool> {
        match self {
            PinDrive::High => Some(true),
            PinDrive::Low => Some(false),
            PinDrive::PullUp | PinDrive::Released => None,
        }
    }
}

/// One change of a pin, stamped with the CPU cycle it took effect on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinEdge {
    pub cycle: u64,
    pub drive: PinDrive,
}

/// A pin across a span of cycles: how it started and every change after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinTrace {
    /// The cycle stamps the span starts and ends at.
    pub from: u64,
    pub to: u64,
    /// The firmware's clock, in cycles per second.
    pub hz: u64,
    /// What the pin was doing at `from`.
    pub start: PinDrive,
    /// Changes in cycle order; each takes effect on its own cycle.
    pub edges: Vec<PinEdge>,
}

impl PinTrace {
    /// What the pin was doing at `cycle`.
    pub fn drive_at(&self, cycle: u64) -> PinDrive {
        self.edges
            .iter()
            .take_while(|e| e.cycle <= cycle)
            .last()
            .map_or(self.start, |e| e.drive)
    }

    /// What the pin was left doing at the end of the span.
    pub fn end(&self) -> PinDrive {
        self.edges.last().map_or(self.start, |e| e.drive)
    }

    /// A number of cycles as seconds of firmware time.
    pub fn seconds(&self, cycles: u64) -> f64 {
        cycles as f64 / self.hz as f64
    }

    /// Append a later span of the same pin.
    fn join(&mut self, later: PinTrace) {
        self.to = later.to;
        self.edges.extend(later.edges);
    }
}

/// Every watched node and the traces waiting for it. Lives on
/// [`crate::sim::State`], the one thing every element can reach.
#[derive(Clone, Debug, Default)]
pub struct PinTraces {
    /// Counts [`PinTraces::begin_step`] calls.
    step: u64,
    /// Each watched node, with the step it was last watched in.
    watchers: Vec<(NodeRef, u64)>,
    /// Traces not yet taken, with the step they were published in.
    published: Vec<(NodeRef, u64, PinTrace)>,
}

impl PinTraces {
    /// Start a timestep. Called by the simulation loop before any element's
    /// `start_iteration`: a node stays watched only if something watched it
    /// in the step before or watches it again, and a trace nobody took for
    /// two steps is dropped.
    pub fn begin_step(&mut self) {
        self.step += 1;
        let step = self.step;
        self.watchers.retain(|&(_, last)| last + 1 >= step);
        self.published
            .retain(|(_, published, _)| published + 1 >= step);
    }

    /// Ask for the edges of the pin wired to `node`.
    pub fn watch(&mut self, node: NodeRef) {
        let step = self.step;
        match self.watchers.iter_mut().find(|(n, _)| *n == node) {
            Some(w) => w.1 = step,
            None => self.watchers.push((node, step)),
        }
    }

    /// Does anything want the edges on `node`?
    pub fn watched(&self, node: NodeRef) -> bool {
        self.watchers.iter().any(|&(n, _)| n == node)
    }

    /// Hand over a pin's trace for this step. A node nobody watches keeps
    /// nothing, so a board need not check first.
    pub fn publish(&mut self, node: NodeRef, trace: PinTrace) {
        if self.watched(node) {
            self.published.push((node, self.step, trace));
        }
    }

    /// Collect what has been published for `node`, joined into one trace in
    /// the order it was published.
    pub fn take(&mut self, node: NodeRef) -> Option<PinTrace> {
        let mut out: Option<PinTrace> = None;
        let mut i = 0;
        while i < self.published.len() {
            if self.published[i].0 != node {
                i += 1;
                continue;
            }
            let (_, _, trace) = self.published.remove(i);
            match out.as_mut() {
                Some(t) => t.join(trace),
                None => out = Some(trace),
            }
        }
        out
    }

    /// Forget every watcher and trace. Node numbers are reassigned when the
    /// circuit is analysed, so nothing keyed by the old ones may survive it.
    pub fn clear(&mut self) {
        self.watchers.clear();
        self.published.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(from: u64, to: u64, start: PinDrive, edges: &[(u64, PinDrive)]) -> PinTrace {
        PinTrace {
            from,
            to,
            hz: 16_000_000,
            start,
            edges: edges
                .iter()
                .map(|&(cycle, drive)| PinEdge { cycle, drive })
                .collect(),
        }
    }

    #[test]
    fn only_a_watched_node_is_published_and_taking_it_empties_it() {
        let mut t = PinTraces::default();
        t.begin_step();
        assert!(!t.watched(3));
        t.watch(3);
        assert!(t.watched(3));
        assert!(!t.watched(4));

        let one = trace(
            0,
            8000,
            PinDrive::Low,
            &[(100, PinDrive::High), (180, PinDrive::Low)],
        );
        t.publish(3, one.clone());
        t.publish(4, trace(0, 8000, PinDrive::Low, &[])); // nobody asked
        assert_eq!(t.take(3), Some(one));
        assert_eq!(t.take(3), None, "taken once");
        assert_eq!(t.take(4), None, "an unwatched node keeps nothing");
    }

    #[test]
    fn a_watcher_that_stops_watching_drops_off_after_a_step() {
        // Watching happens in `start_iteration`, after `begin_step`; a watch
        // made in one step still counts for the step after it (a host that
        // watches just before stepping), and not for the one after that.
        let mut t = PinTraces::default();
        t.watch(7);
        t.begin_step();
        assert!(t.watched(7));
        t.begin_step();
        assert!(!t.watched(7));
    }

    #[test]
    fn a_trace_waits_one_step_for_a_watcher_that_runs_before_the_publisher() {
        // A consumer earlier in the element list takes in its `step_finished`
        // before the board has published this step, so it gets last step's
        // trace — and two traces pile up if it misses one, which `take` joins.
        let mut t = PinTraces::default();
        t.begin_step();
        t.watch(1);
        t.publish(1, trace(0, 8000, PinDrive::Low, &[(10, PinDrive::High)]));
        t.begin_step();
        t.watch(1);
        t.publish(
            1,
            trace(8000, 16000, PinDrive::High, &[(8010, PinDrive::Low)]),
        );
        assert_eq!(
            t.take(1),
            Some(trace(
                0,
                16000,
                PinDrive::Low,
                &[(10, PinDrive::High), (8010, PinDrive::Low)]
            ))
        );

        // Nobody takes this one: it is gone two steps later.
        t.publish(1, trace(16000, 24000, PinDrive::Low, &[]));
        t.begin_step();
        t.watch(1);
        t.begin_step();
        t.watch(1);
        assert_eq!(t.take(1), None);
    }

    #[test]
    fn clearing_forgets_everything_keyed_by_the_old_node_numbers() {
        let mut t = PinTraces::default();
        t.begin_step();
        t.watch(2);
        t.publish(2, trace(0, 80, PinDrive::Low, &[]));
        t.clear();
        assert!(!t.watched(2));
        assert_eq!(t.take(2), None);
    }

    #[test]
    fn a_trace_answers_what_the_pin_was_doing_at_any_cycle() {
        let tr = trace(
            1000,
            9000,
            PinDrive::Released,
            &[
                (1200, PinDrive::High),
                (1400, PinDrive::Low),
                (2000, PinDrive::PullUp),
            ],
        );
        assert_eq!(tr.drive_at(1000), PinDrive::Released);
        assert_eq!(
            tr.drive_at(1200),
            PinDrive::High,
            "a change takes effect on its cycle"
        );
        assert_eq!(tr.drive_at(1399), PinDrive::High);
        assert_eq!(tr.drive_at(5000), PinDrive::PullUp);
        assert_eq!(tr.end(), PinDrive::PullUp);
        assert_eq!(tr.seconds(1400 - 1200), 200.0 / 16e6);
        // Only a pin that drives decides its node; the others leave it to
        // whatever else is wired there.
        assert_eq!(PinDrive::High.level(), Some(true));
        assert_eq!(PinDrive::Low.level(), Some(false));
        assert_eq!(PinDrive::PullUp.level(), None);
        assert_eq!(PinDrive::Released.level(), None);
    }
}
