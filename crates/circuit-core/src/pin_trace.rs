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
//! * The watcher [`read`](PinTraces::read)s the trace in `step_finished` and
//!   replays it in order. A node can have several watchers (two chips on one
//!   clock line); each keeps its own cursor and reads every trace once.
//!
//! Wiring still decides everything: only a pin wired straight to the node —
//! through wires, not through a resistor — shares its number, and a trace
//! only says what the *pin* did. A pin that is an input ([`PinDrive::PullUp`],
//! [`PinDrive::PullDown`],
//! [`PinDrive::Released`]) does not decide its node, so a watcher reads the
//! node's voltage for those stretches, as it would with no board at all.
//!
//! Element order decides whether a watcher sees the trace of the step it is
//! in or of the step before: `step_finished` runs down the element list, and
//! a watcher ahead of the board reads before the board has published. A
//! trace therefore stays readable for one more step, and two a reader has
//! not seen yet are joined. A reader whose inputs come from producers at
//! different lags lines them up by cycle stamp ([`LogicInputs`]).
//!
//! Nodes a labelled node joins are one signal under two numbers
//! ([`PinTraces::join`]); watching, publishing and reading all go by the
//! group, so a trace crosses a label the way the voltage does.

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
    /// An input with its pull-down on: a weak low (the ESP32-C3 has these;
    /// the AVR does not).
    PullDown,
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
            PinDrive::PullUp | PinDrive::PullDown | PinDrive::Released => None,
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
    /// Each node something will publish traces for, with the step it was
    /// last announced in.
    announced: Vec<(NodeRef, u64)>,
    /// Recent traces: the node, the step and sequence number they were
    /// published with, and the trace.
    published: Vec<(NodeRef, u64, u64, PinTrace)>,
    /// The sequence number the next published trace gets; readers remember
    /// the last one they have read.
    next_seq: u64,
    /// Nodes that carry one signal under two numbers (a labelled node and its
    /// post), as a parent link towards the group's lowest node.
    joined: Vec<(NodeRef, NodeRef)>,
    /// Nodes bridged by a series resistor (such as an LED's current-limiting
    /// resistor), recorded during `stamp` so LED displays can follow a board
    /// pin across a single series resistor without altering `canonical`.
    resistors: Vec<(NodeRef, NodeRef)>,
}

impl PinTraces {
    /// Start a timestep. Called by the simulation loop before any element's
    /// `start_iteration`: a node stays watched only if something watched it
    /// in the step before or watches it again, and a trace published two
    /// steps ago has had its chance to be read by every watcher.
    pub fn begin_step(&mut self) {
        self.step += 1;
        let step = self.step;
        self.watchers.retain(|&(_, last)| last + 1 >= step);
        self.announced.retain(|&(_, last)| last + 1 >= step);
        self.published
            .retain(|(_, published, _, _)| published + 1 >= step);
    }

    /// Record that `a` and `b` are one signal: an ideal connection the node
    /// numbering keeps apart, like a labelled node's post and its label.
    /// Called from `stamp`, so it is rebuilt after every analysis.
    pub fn join(&mut self, a: NodeRef, b: NodeRef) {
        let (ra, rb) = (self.canonical(a), self.canonical(b));
        if ra != rb {
            let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
            self.joined.push((hi, lo));
        }
    }

    /// Record a resistor between `a` and `b` during `stamp`. Does not merge
    /// nodes in [`PinTraces::canonical`]; only queried explicitly via
    /// [`PinTraces::series_peer`].
    pub fn note_resistor(&mut self, a: NodeRef, b: NodeRef) {
        if a != b {
            self.resistors.push((a, b));
        }
    }

    /// If `node` (after `join` canonicalisation) is attached to exactly one
    /// other distinct node through registered resistors, return that peer.
    /// Junctions with multiple resistors (such as a divider) return `None`.
    pub fn series_peer(&self, node: NodeRef) -> Option<NodeRef> {
        let c = self.canonical(node);
        let mut peer: Option<NodeRef> = None;
        for &(a, b) in &self.resistors {
            let ca = self.canonical(a);
            let cb = self.canonical(b);
            let other = if ca == c && cb != c {
                cb
            } else if cb == c && ca != c {
                ca
            } else {
                continue;
            };
            match peer {
                None => peer = Some(other),
                Some(prev) if prev == other => {}
                Some(_) => return None,
            }
        }
        peer
    }

    /// The node a group of joined nodes is known by.
    pub fn canonical(&self, node: NodeRef) -> NodeRef {
        let mut n = node;
        while let Some(&(_, parent)) = self.joined.iter().find(|(child, _)| *child == n) {
            n = parent;
        }
        n
    }

    /// Ask for the edges of the pin wired to `node`.
    pub fn watch(&mut self, node: NodeRef) {
        let node = self.canonical(node);
        let step = self.step;
        match self.watchers.iter_mut().find(|(n, _)| *n == node) {
            Some(w) => w.1 = step,
            None => self.watchers.push((node, step)),
        }
    }

    /// Does anything want the edges on `node`?
    pub fn watched(&self, node: NodeRef) -> bool {
        let node = self.canonical(node);
        self.watchers.iter().any(|&(n, _)| n == node)
    }

    /// Say, in `start_iteration`, that this element publishes the traces of
    /// `node` — every step, even when the span is empty. A reader of the node
    /// then waits for those traces instead of reading its voltage, however
    /// late in the element list the publisher runs.
    pub fn announce(&mut self, node: NodeRef) {
        let node = self.canonical(node);
        let step = self.step;
        match self.announced.iter_mut().find(|(n, _)| *n == node) {
            Some(a) => a.1 = step,
            None => self.announced.push((node, step)),
        }
    }

    /// Will something publish the traces of `node`?
    pub fn announced(&self, node: NodeRef) -> bool {
        let node = self.canonical(node);
        self.announced.iter().any(|&(n, _)| n == node)
    }

    /// Hand over a pin's trace for this step. A node nobody watches keeps
    /// nothing, so a board need not check first.
    pub fn publish(&mut self, node: NodeRef, trace: PinTrace) {
        if self.watched(node) {
            let node = self.canonical(node);
            self.next_seq += 1;
            self.published.push((node, self.step, self.next_seq, trace));
        }
    }

    /// What has been published for `node` since this reader last looked,
    /// joined into one trace in publishing order. `cursor` is the reader's
    /// own: a node can have several readers (two chips on one clock line),
    /// and each of them reads every trace once.
    pub fn read(&self, node: NodeRef, cursor: &mut u64) -> Option<PinTrace> {
        self.read_with_step(node, cursor).map(|(_, trace)| trace)
    }

    /// [`PinTraces::read`], with the step the trace began in: the one whose
    /// solution saw the pins as the trace's `start` has them.
    pub fn read_with_step(&self, node: NodeRef, cursor: &mut u64) -> Option<(u64, PinTrace)> {
        let node = self.canonical(node);
        let mut out: Option<(u64, PinTrace)> = None;
        for (n, step, seq, trace) in &self.published {
            if *n != node || *seq <= *cursor {
                continue;
            }
            *cursor = *seq;
            match out.as_mut() {
                Some((_, t)) => t.join(trace.clone()),
                None => out = Some((*step, trace.clone())),
            }
        }
        out
    }

    /// The step the simulation is in, counted by [`PinTraces::begin_step`].
    pub fn current_step(&self) -> u64 {
        self.step
    }

    /// Forget every watcher and trace. Node numbers are reassigned when the
    /// circuit is analysed, so nothing keyed by the old ones may survive it.
    pub fn clear(&mut self) {
        self.watchers.clear();
        self.announced.clear();
        self.published.clear();
        self.joined.clear();
        self.resistors.clear();
    }
}

// ---------------------------------------------------------------------------
// The receiving end
// ---------------------------------------------------------------------------

/// One change of one of an element's logic inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputEdge {
    /// The cycle stamp the change took effect on, or `None` when the input
    /// was only seen as its node's voltage at the end of the step.
    pub cycle: Option<u64>,
    /// Which input, in the order the element listed its nodes.
    pub input: usize,
    pub high: bool,
}

/// How many steps an input that was traced waits for its next trace before
/// it goes back to reading its node's voltage: a producer later in the element
/// list publishes one step late, and one spare step covers a producer that is
/// itself waiting on a late input.
pub const TRACE_GRACE_STEPS: u32 = 2;

/// How many steps of settled levels a reader keeps: a trace is readable
/// until the step after the one it was published in.
const SETTLED_HISTORY: u64 = 2;

/// What has arrived for one input and not yet been released.
#[derive(Clone, Debug, Default)]
struct Feed {
    /// Drives in cycle order, not yet released. For a drive that leaves the
    /// node alone, the level the node is known to have had then, if the
    /// trace says when that was; otherwise the voltage it is released
    /// against decides.
    pending: Vec<(u64, PinDrive, Option<bool>)>,
    /// How far this input's traces reach, while it is being traced.
    covered: Option<u64>,
    /// Steps since the last trace arrived.
    missed: u32,
    /// The last trace this input has read ([`PinTraces::read`]).
    cursor: u64,
}

/// An element's logic inputs, replayed one timestep at a time.
///
/// What every device that reads fast pins needs, in one place: watch the
/// input nodes, take each node's trace once (two inputs can share a node),
/// fall back to the node's voltage where no board drives it, and hand back
/// every change in the order it happened. Changes on the same cycle come in
/// input order, so an element lists its data inputs before its clocks to get
/// data that is set up by the time the clock edge is processed.
///
/// Traces from different producers need not cover the same span: a chip
/// feeding this one from later in the element list is a step behind the
/// board. So edges are only released up to the point every traced input has
/// reached ([`LogicInputs::reached`]); the rest wait for the step that
/// brings the laggard past them. That keeps a daisy chain in order whatever
/// order its parts were placed in.
#[derive(Clone, Debug, Default)]
pub struct LogicInputs {
    high: Vec<bool>,
    feeds: Vec<Feed>,
    reached: Option<u64>,
    hz: u64,
    /// Each input's level as read from its voltage in the last few steps,
    /// by step number.
    settled: Vec<(u64, Vec<bool>)>,
}

impl LogicInputs {
    pub fn new(count: usize) -> Self {
        LogicInputs {
            high: vec![false; count],
            feeds: vec![Feed::default(); count],
            reached: None,
            hz: 0,
            settled: Vec::new(),
        }
    }

    /// The cycle stamp this step's edges were released up to, while any
    /// input is traced; `None` when every input is read from its voltage.
    pub fn reached(&self) -> Option<u64> {
        self.reached
    }

    /// The clock the traces were stamped against, in cycles per second (0
    /// until a trace has arrived).
    pub fn hz(&self) -> u64 {
        self.hz
    }

    /// The level input `i` was left at.
    pub fn high(&self, i: usize) -> bool {
        self.high.get(i).copied().unwrap_or(false)
    }

    /// Ask for the traces of every input node; call from `start_iteration`.
    pub fn watch(traces: &mut PinTraces, nodes: &[NodeRef]) {
        for &n in nodes {
            traces.watch(n);
        }
    }

    /// This step's changes, in order, with `volts[i]` the voltage input `i`'s
    /// node settled at (read against `threshold`) for whatever no trace
    /// covers.
    pub fn step(
        &mut self,
        traces: &mut PinTraces,
        nodes: &[NodeRef],
        volts: &[f64],
        threshold: f64,
    ) -> Vec<InputEdge> {
        if self.feeds.len() < nodes.len() {
            self.feeds.resize(nodes.len(), Feed::default());
            self.high.resize(nodes.len(), false);
        }

        // Remember how each input read this step. A trace that starts with
        // the pin leaving its node alone is read against the voltage of the
        // step it began in, which for a reader ahead of the board in the
        // element list is not this one.
        let now = traces.current_step();
        let levels: Vec<bool> = (0..nodes.len())
            .map(|i| volts.get(i).copied().unwrap_or(0.0) > threshold)
            .collect();
        self.settled
            .retain(|&(step, _)| step + SETTLED_HISTORY > now && step != now);
        self.settled.push((now, levels));

        // Each node's trace can be taken once; inputs sharing a node (or two
        // nodes joined into one signal) share it.
        let nodes: Vec<NodeRef> = nodes.iter().map(|&n| traces.canonical(n)).collect();
        let mut taken: Vec<(NodeRef, Option<(u64, PinTrace)>)> = Vec::new();
        for (i, &n) in nodes.iter().enumerate() {
            if !taken.iter().any(|(m, _)| *m == n) {
                taken.push((n, traces.read_with_step(n, &mut self.feeds[i].cursor)));
            }
        }
        let released = self.reached.unwrap_or(0);
        for (i, &n) in nodes.iter().enumerate() {
            let feed = &mut self.feeds[i];
            match taken
                .iter()
                .find(|(m, _)| *m == n)
                .and_then(|(_, t)| t.as_ref())
            {
                Some((began, tr)) => {
                    let then = self
                        .settled
                        .iter()
                        .find(|(step, _)| step == began)
                        .and_then(|(_, levels)| levels.get(i).copied());
                    feed.pending.push((tr.from, tr.start, then));
                    feed.pending
                        .extend(tr.edges.iter().map(|e| (e.cycle, e.drive, None)));
                    feed.covered = Some(tr.to);
                    feed.missed = 0;
                    self.hz = tr.hz;
                }
                // A producer has said it publishes this node: its traces are
                // late, not missing. Hold the others back to where this input
                // has got to, which before its first trace is where the
                // release last stopped.
                None if traces.announced(n) => {
                    feed.covered.get_or_insert(released);
                    feed.missed = 0;
                }
                None if feed.covered.is_some() => {
                    feed.missed += 1;
                    if feed.missed > TRACE_GRACE_STEPS {
                        feed.covered = None;
                    }
                }
                None => {}
            }
        }

        // Release traced edges up to what every traced input has reached;
        // an input no longer traced lets go of everything it held and reads
        // its voltage instead.
        let reached = self.feeds.iter().filter_map(|f| f.covered).min();
        // Each candidate with the key it sorts by. A voltage is this whole
        // timestep's solution, so a level read from one holds from the start
        // of the step — ahead of every traced edge — except right after an
        // input stops being traced, when the edges it was still holding
        // happened first.
        let mut candidates: Vec<(u64, InputEdge)> = Vec::new();
        for (i, feed) in self.feeds.iter_mut().enumerate().take(nodes.len()) {
            let settled = volts.get(i).copied().unwrap_or(0.0) > threshold;
            let limit = match feed.covered {
                Some(_) => reached.unwrap_or(u64::MAX),
                None => u64::MAX,
            };
            let keep = feed
                .pending
                .iter()
                .position(|&(c, _, _)| c > limit)
                .unwrap_or(feed.pending.len());
            let flushed = feed.covered.is_none() && keep > 0;
            for (cycle, drive, then) in feed.pending.drain(..keep) {
                let edge = InputEdge {
                    cycle: Some(cycle),
                    input: i,
                    high: drive.level().or(then).unwrap_or(settled),
                };
                candidates.push((cycle, edge));
            }
            if feed.covered.is_none() {
                let edge = InputEdge {
                    cycle: None,
                    input: i,
                    high: settled,
                };
                candidates.push((if flushed { u64::MAX } else { 0 }, edge));
            }
        }
        self.reached = reached;
        // Stable: candidates were pushed input by input, so equal keys keep
        // input order.
        candidates.sort_by_key(|&(key, _)| key);

        let mut out = Vec::new();
        for (_, c) in candidates {
            if self.high[c.input] != c.high {
                self.high[c.input] = c.high;
                out.push(c);
            }
        }
        out
    }
}

/// An element's own outputs, recorded as it replays its inputs and published
/// for whatever reads them in turn — a 74HC595's serial output into the next
/// chip of a chain.
#[derive(Clone, Debug, Default)]
pub struct OutputTraces {
    /// What each output was doing at the start of the span being recorded.
    start: Vec<PinDrive>,
    /// What each output is doing now.
    now: Vec<PinDrive>,
    /// Changes in the span so far. `None` is a change made from a voltage
    /// reading before any traced edge: a voltage holds for the whole step,
    /// so it is stamped at the span's start.
    edges: Vec<Vec<(Option<u64>, PinDrive)>>,
    /// The last cycle an output was set at in this span. A change made from a
    /// voltage after that is stamped here, so the edges stay in the order
    /// the element made them.
    latest: Option<u64>,
}

impl OutputTraces {
    pub fn new(count: usize) -> Self {
        OutputTraces {
            start: vec![PinDrive::Low; count],
            now: vec![PinDrive::Low; count],
            edges: vec![Vec::new(); count],
            latest: None,
        }
    }

    /// Output `i` changes to `drive` at `cycle`, or, for a change made from a
    /// voltage reading, wherever the element's replay has got to. No change,
    /// no edge.
    pub fn set(&mut self, i: usize, cycle: Option<u64>, drive: PinDrive) {
        if cycle.is_some() {
            self.latest = cycle;
        }
        if self.now[i] != drive {
            self.now[i] = drive;
            self.edges[i].push((cycle.or(self.latest), drive));
        }
    }

    /// Drop the span without publishing it: an element whose inputs were all
    /// read from voltages has no span to publish, and its changes must not
    /// pile up until it has.
    pub fn discard(&mut self) {
        for i in 0..self.now.len() {
            self.edges[i].clear();
            self.start[i] = self.now[i];
        }
        self.latest = None;
    }

    /// Hand the span `from..to` to every watched output node, and start the
    /// next span where this one left each output.
    pub fn publish(
        &mut self,
        traces: &mut PinTraces,
        nodes: &[NodeRef],
        from: u64,
        to: u64,
        hz: u64,
    ) {
        for (i, &n) in nodes.iter().enumerate().take(self.now.len()) {
            if traces.watched(n) {
                let edges = self.edges[i]
                    .iter()
                    .map(|&(c, drive)| PinEdge {
                        cycle: c.unwrap_or(from).clamp(from, to),
                        drive,
                    })
                    .collect();
                traces.publish(
                    n,
                    PinTrace {
                        from,
                        to,
                        hz,
                        start: self.start[i],
                        edges,
                    },
                );
            }
            self.edges[i].clear();
            self.start[i] = self.now[i];
        }
        self.latest = None;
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
        let mut cursor = 0;
        assert_eq!(t.read(3, &mut cursor), Some(one.clone()));
        assert_eq!(t.read(3, &mut cursor), None, "a reader reads a trace once");
        assert_eq!(t.read(4, &mut 0), None, "an unwatched node keeps nothing");

        // A second reader of the same node has its own cursor and gets it too:
        // two chips on one clock line.
        assert_eq!(t.read(3, &mut 0), Some(one));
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
        // A consumer earlier in the element list reads in its `step_finished`
        // before the board has published this step, so it gets last step's
        // trace — and two traces pile up if it misses one, which `read` joins.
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
        let mut cursor = 0;
        assert_eq!(
            t.read(1, &mut cursor),
            Some(trace(
                0,
                16000,
                PinDrive::Low,
                &[(10, PinDrive::High), (8010, PinDrive::Low)]
            ))
        );

        // Nobody reads this one: it is gone two steps later.
        t.publish(1, trace(16000, 24000, PinDrive::Low, &[]));
        t.begin_step();
        t.watch(1);
        t.begin_step();
        t.watch(1);
        assert_eq!(t.read(1, &mut cursor), None);
    }

    #[test]
    fn nodes_joined_by_a_label_share_their_traces() {
        // A labelled node connects its post to the label's node through a
        // 0 V source, so the two are different node numbers carrying one
        // signal. A watcher on one end hears a board on the other.
        let mut t = PinTraces::default();
        t.join(12, 40);
        t.join(50, 40);
        t.begin_step();
        t.watch(50);
        assert!(
            t.watched(12),
            "the board's side of the label is watched too"
        );
        t.publish(12, trace(0, 8000, PinDrive::Low, &[(5, PinDrive::High)]));
        assert_eq!(t.canonical(50), t.canonical(12));
        assert!(t.read(50, &mut 0).is_some());

        // Two inputs on the two ends of one label read the trace once between
        // them, and both get it.
        t.begin_step();
        t.watch(12);
        t.publish(
            12,
            trace(8000, 16000, PinDrive::High, &[(8100, PinDrive::Low)]),
        );
        let mut inputs = LogicInputs::new(2);
        assert_eq!(inputs.step(&mut t, &[50, 12], &[0.0, 0.0], 2.5).len(), 4);

        t.clear();
        assert_ne!(
            t.canonical(50),
            t.canonical(12),
            "joins go with the analysis"
        );
    }

    #[test]
    fn clearing_forgets_everything_keyed_by_the_old_node_numbers() {
        let mut t = PinTraces::default();
        t.begin_step();
        t.watch(2);
        t.publish(2, trace(0, 80, PinDrive::Low, &[]));
        t.clear();
        assert!(!t.watched(2));
        assert_eq!(t.read(2, &mut 0), None);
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

    /// Publish `tr` for `node` as a board would, with the node watched.
    fn published(t: &mut PinTraces, node: NodeRef, tr: PinTrace) {
        t.watch(node);
        t.publish(node, tr);
    }

    #[test]
    fn traced_inputs_come_back_as_one_stream_in_cycle_order() {
        // Input 0 (data) on node 5 and input 1 (clock) on node 6, both driven
        // by a board: data rises at 100, the clock pulses at 150..160, data
        // falls at 200.
        let mut t = PinTraces::default();
        t.begin_step();
        published(
            &mut t,
            5,
            trace(
                0,
                8000,
                PinDrive::Low,
                &[(100, PinDrive::High), (200, PinDrive::Low)],
            ),
        );
        published(
            &mut t,
            6,
            trace(
                0,
                8000,
                PinDrive::Low,
                &[(150, PinDrive::High), (160, PinDrive::Low)],
            ),
        );
        let mut inputs = LogicInputs::new(2);
        let edges = inputs.step(&mut t, &[5, 6], &[0.0, 0.0], 2.5);
        assert_eq!(
            edges,
            vec![
                InputEdge {
                    cycle: Some(100),
                    input: 0,
                    high: true
                },
                InputEdge {
                    cycle: Some(150),
                    input: 1,
                    high: true
                },
                InputEdge {
                    cycle: Some(160),
                    input: 1,
                    high: false
                },
                InputEdge {
                    cycle: Some(200),
                    input: 0,
                    high: false
                },
            ]
        );
        assert!(!inputs.high(0) && !inputs.high(1));
    }

    #[test]
    fn an_input_no_board_drives_is_read_from_its_voltage_at_the_step_end() {
        let mut t = PinTraces::default();
        t.begin_step();
        let mut inputs = LogicInputs::new(1);
        assert_eq!(
            inputs.step(&mut t, &[9], &[4.2], 2.5),
            vec![InputEdge {
                cycle: None,
                input: 0,
                high: true
            }]
        );
        assert_eq!(
            inputs.step(&mut t, &[9], &[4.9], 2.5),
            vec![],
            "no change, no edge"
        );
        assert!(inputs.high(0));
    }

    #[test]
    fn a_level_read_from_a_voltage_holds_from_the_start_of_the_step() {
        // A 74HC595's MR tied to VCC is a voltage; its clock comes from a
        // board. The voltage is the solution for this whole timestep, so the
        // chip must see MR high before the first clock edge, not after the
        // last one.
        let mut t = PinTraces::default();
        t.begin_step();
        published(
            &mut t,
            6,
            trace(0, 8000, PinDrive::Low, &[(100, PinDrive::High)]),
        );
        let mut inputs = LogicInputs::new(2);
        assert_eq!(
            inputs.step(&mut t, &[7, 6], &[5.0, 0.0], 2.5),
            vec![
                InputEdge {
                    cycle: None,
                    input: 0,
                    high: true
                },
                InputEdge {
                    cycle: Some(100),
                    input: 1,
                    high: true
                },
            ]
        );
    }

    #[test]
    fn two_inputs_on_one_node_both_see_its_trace() {
        // 74HC595 with both clocks tied to one pin: a node's trace can only be
        // taken once, and both inputs need it.
        let mut t = PinTraces::default();
        t.begin_step();
        published(
            &mut t,
            3,
            trace(0, 8000, PinDrive::Low, &[(40, PinDrive::High)]),
        );
        let mut inputs = LogicInputs::new(2);
        let edges = inputs.step(&mut t, &[3, 3], &[0.0, 0.0], 2.5);
        assert_eq!(
            edges,
            vec![
                InputEdge {
                    cycle: Some(40),
                    input: 0,
                    high: true
                },
                InputEdge {
                    cycle: Some(40),
                    input: 1,
                    high: true
                },
            ],
            "on the same cycle, in input order"
        );
    }

    #[test]
    fn a_pin_that_stops_driving_hands_the_input_back_to_the_voltage() {
        // The board releases the pin at 500: from there the node's voltage
        // (here held high by something else) decides.
        let mut t = PinTraces::default();
        t.begin_step();
        published(
            &mut t,
            2,
            trace(0, 8000, PinDrive::Low, &[(500, PinDrive::Released)]),
        );
        let mut inputs = LogicInputs::new(1);
        assert_eq!(
            inputs.step(&mut t, &[2], &[5.0], 2.5),
            vec![InputEdge {
                cycle: Some(500),
                input: 0,
                high: true
            }]
        );
    }

    #[test]
    fn a_lagging_input_holds_back_the_others_until_its_trace_catches_up() {
        // Input 0 comes straight from a board and is traced to 8000; input 1
        // comes from a chip that has only replayed up to 4000 so far. An edge
        // at 6000 on input 0 cannot be placed against input 1 yet, so it
        // waits for the step that brings input 1 past it.
        let mut t = PinTraces::default();
        t.begin_step();
        published(
            &mut t,
            1,
            trace(
                0,
                8000,
                PinDrive::Low,
                &[(2000, PinDrive::High), (6000, PinDrive::Low)],
            ),
        );
        published(
            &mut t,
            2,
            trace(0, 4000, PinDrive::Low, &[(3000, PinDrive::High)]),
        );
        let mut inputs = LogicInputs::new(2);
        assert_eq!(
            inputs.step(&mut t, &[1, 2], &[0.0, 0.0], 2.5),
            vec![
                InputEdge {
                    cycle: Some(2000),
                    input: 0,
                    high: true
                },
                InputEdge {
                    cycle: Some(3000),
                    input: 1,
                    high: true
                },
            ]
        );
        assert_eq!(inputs.reached(), Some(4000));

        t.begin_step();
        published(&mut t, 1, trace(8000, 16000, PinDrive::Low, &[]));
        published(
            &mut t,
            2,
            trace(4000, 12000, PinDrive::High, &[(7000, PinDrive::Low)]),
        );
        assert_eq!(
            inputs.step(&mut t, &[1, 2], &[0.0, 0.0], 2.5),
            vec![
                InputEdge {
                    cycle: Some(6000),
                    input: 0,
                    high: false
                },
                InputEdge {
                    cycle: Some(7000),
                    input: 1,
                    high: false
                },
            ]
        );
        assert_eq!(inputs.reached(), Some(12000));
    }

    #[test]
    fn an_announced_input_holds_everything_back_until_its_first_trace() {
        // Placed as [second chip, first chip, board]: the second chip hears
        // the board's clock a step late, and the first chip's Q7S a step later
        // still. The first chip announced its output, so the second knows DS
        // is coming and must not replay the clock against DS's voltage.
        let mut t = PinTraces::default();
        t.begin_step();
        t.announce(2); // the first chip will trace node 2 (DS here)
        published(
            &mut t,
            1,
            trace(0, 8000, PinDrive::Low, &[(100, PinDrive::High)]),
        );
        let mut inputs = LogicInputs::new(2);
        assert_eq!(inputs.step(&mut t, &[2, 1], &[5.0, 0.0], 2.5), vec![]);
        assert_eq!(inputs.reached(), Some(0), "nothing released, but traced");

        t.begin_step();
        t.announce(2);
        published(
            &mut t,
            2,
            trace(0, 8000, PinDrive::Low, &[(50, PinDrive::High)]),
        );
        assert_eq!(
            inputs.step(&mut t, &[2, 1], &[5.0, 0.0], 2.5),
            vec![
                InputEdge {
                    cycle: Some(50),
                    input: 0,
                    high: true
                },
                InputEdge {
                    cycle: Some(100),
                    input: 1,
                    high: true
                },
            ]
        );
    }

    #[test]
    fn an_input_whose_traces_stop_coming_falls_back_to_its_voltage() {
        // A board that is deleted stops publishing. The input waits out a
        // short grace (a producer later in the element list is one step
        // late), then lets go of what it was holding and reads the voltage.
        let mut t = PinTraces::default();
        t.begin_step();
        published(
            &mut t,
            8,
            trace(0, 8000, PinDrive::Low, &[(100, PinDrive::High)]),
        );
        let mut inputs = LogicInputs::new(1);
        assert_eq!(inputs.step(&mut t, &[8], &[0.0], 2.5).len(), 1);
        for _ in 0..TRACE_GRACE_STEPS {
            t.begin_step();
            assert_eq!(
                inputs.step(&mut t, &[8], &[0.0], 2.5),
                vec![],
                "still waiting"
            );
        }
        t.begin_step();
        assert_eq!(
            inputs.step(&mut t, &[8], &[0.0], 2.5),
            vec![InputEdge {
                cycle: None,
                input: 0,
                high: false
            }]
        );
        assert_eq!(inputs.reached(), None);
    }

    #[test]
    fn an_elements_own_outputs_are_published_with_the_cycles_they_changed_on() {
        let mut t = PinTraces::default();
        t.begin_step();
        t.watch(20); // something reads output 1
        let mut outs = OutputTraces::new(2);
        outs.set(0, Some(500), PinDrive::High);
        outs.set(1, Some(600), PinDrive::High);
        outs.set(1, Some(700), PinDrive::Low);
        outs.set(1, Some(800), PinDrive::Low); // no change
        outs.publish(&mut t, &[10, 20], 0, 8000, 16_000_000);
        let mut cursor = 0;
        assert_eq!(t.read(10, &mut 0), None, "nobody watches output 0");
        assert_eq!(
            t.read(20, &mut cursor),
            Some(trace(
                0,
                8000,
                PinDrive::Low,
                &[(600, PinDrive::High), (700, PinDrive::Low)]
            ))
        );

        // The next span starts where the last one left each output.
        t.begin_step();
        t.watch(20);
        outs.publish(&mut t, &[10, 20], 8000, 16000, 16_000_000);
        assert_eq!(
            t.read(20, &mut cursor),
            Some(trace(8000, 16000, PinDrive::Low, &[]))
        );
    }

    #[test]
    fn a_late_trace_that_starts_released_reads_the_voltage_of_the_step_it_began_in() {
        // A reader ahead of the board in the element list reads each trace a
        // step late. Here the pin was still an input when the step began (a
        // sketch before `pinMode`) and was driven high inside it. The voltage
        // the reader has now is the solution after that, with the pin high;
        // the start of the trace belongs to the step before, when the node
        // was low. Reading it high would be a rising edge that never happened.
        let mut t = PinTraces::default();
        let mut inputs = LogicInputs::new(1);
        t.begin_step();
        t.watch(3);
        t.announce(3);
        assert_eq!(inputs.step(&mut t, &[3], &[0.0], 2.5), vec![]);
        t.publish(
            3,
            trace(
                0,
                8000,
                PinDrive::Released,
                &[(100, PinDrive::Low), (5000, PinDrive::High)],
            ),
        );
        t.begin_step();
        t.watch(3);
        t.announce(3);
        assert_eq!(
            inputs.step(&mut t, &[3], &[5.0], 2.5),
            vec![InputEdge {
                cycle: Some(5000),
                input: 0,
                high: true
            }]
        );
    }

    #[test]
    fn a_change_seen_in_a_voltage_is_stamped_where_the_replay_had_got_to() {
        // A driver powers up (its supply is a voltage, so no cycle) and then
        // replays a clock edge at 500 in the same step. Power holds from the
        // start of the step; stamping it at the end would put it after the
        // edge and leave the output at the wrong level.
        let mut t = PinTraces::default();
        t.begin_step();
        t.watch(10);
        let mut outs = OutputTraces::new(1);
        outs.set(0, None, PinDrive::High);
        outs.set(0, Some(500), PinDrive::Low);
        // A voltage change processed after that edge happened after it.
        outs.set(0, None, PinDrive::High);
        outs.publish(&mut t, &[10], 100, 8000, 16_000_000);
        assert_eq!(
            t.read(10, &mut 0),
            Some(trace(
                100,
                8000,
                PinDrive::Low,
                &[
                    (100, PinDrive::High),
                    (500, PinDrive::Low),
                    (500, PinDrive::High)
                ]
            ))
        );
    }

    #[test]
    fn a_span_that_is_never_published_is_dropped() {
        // A chip clocked by hand publishes nothing; its changes must not pile
        // up, and the next published span starts where the outputs stand.
        let mut t = PinTraces::default();
        t.begin_step();
        t.watch(10);
        let mut outs = OutputTraces::new(1);
        for i in 0..10 {
            let drive = if i % 2 == 0 {
                PinDrive::High
            } else {
                PinDrive::Low
            };
            outs.set(0, None, drive);
            outs.discard();
        }
        assert!(outs.edges[0].is_empty());
        outs.publish(&mut t, &[10], 0, 80, 16_000_000);
        assert_eq!(t.read(10, &mut 0), Some(trace(0, 80, PinDrive::Low, &[])));
    }

    #[test]
    fn a_trace_that_starts_elsewhere_than_the_input_stood_is_an_edge_at_its_start() {
        // The input was last known low from its voltage; the first trace says
        // the pin was already high when the span began.
        let mut t = PinTraces::default();
        t.begin_step();
        let mut inputs = LogicInputs::new(1);
        assert_eq!(inputs.step(&mut t, &[4], &[0.0], 2.5), vec![]);
        published(&mut t, 4, trace(8000, 16000, PinDrive::High, &[]));
        assert_eq!(
            inputs.step(&mut t, &[4], &[0.0], 2.5),
            vec![InputEdge {
                cycle: Some(8000),
                input: 0,
                high: true
            }]
        );
    }

    #[test]
    fn series_peer_finds_a_single_resistor_and_ignores_junctions() {
        let mut t = PinTraces::default();
        // Node 10 joined with label node 20, bridged by one resistor to node 30.
        t.join(10, 20);
        t.note_resistor(20, 30);
        assert_eq!(t.series_peer(30), Some(10));
        assert_eq!(t.series_peer(10), Some(30));

        // Adding a second resistor to a different peer turns node 30 into a
        // junction (e.g. a voltage divider), so series_peer must return None.
        t.note_resistor(30, 40);
        assert_eq!(t.series_peer(30), None);
        // Node 10 still has only one peer (30).
        assert_eq!(t.series_peer(10), Some(30));
    }
}
