//! The simulator: node analysis, matrix stamping, and the time-stepping loop.
//!
//! This is a close port of the corresponding parts of the original `CirSim`,
//! with two deliberate structural changes:
//!
//! * **The singleton is gone.** Elements used to call `sim.stampResistor(...)`
//!   through a `static CirSim sim`. Here the solver state is [`State`] and is
//!   passed in explicitly.
//! * **Frame pacing is out.** The original mixed wall-clock checks into
//!   `runCircuit` to decide how many timesteps to take per animation frame.
//!   [`Simulator::run_circuit`] takes an iteration budget instead, which makes
//!   the numerics independent of the host clock and therefore testable.
//!
//! Everything that determines the numerical result is preserved, including:
//!
//! * node identity being *coordinate based* rather than index based,
//! * the `RowInfo`-mediated matrix simplification (a dropped row becomes a
//!   constant that later stamps fold into the right-hand side),
//! * wire removal plus the separate wire-current propagation pass,
//! * the exact Crout LU factorisation and its pivoting tie-breaking,
//! * the convergence protocol: a single boolean that elements clear, plus
//!   per-element Newton limiting and gmin stepping.

use std::collections::HashMap;

use crate::draw::DrawSettings;
use crate::elm::{is_a, Elm, ElmKind, ElmRef, NodeRef};
use crate::geom::Point;
use crate::matrix::Matrix;
use crate::rng::Rng;

/// A node in the circuit. `node_list[0]` is ground.
#[derive(Clone, Debug, Default)]
pub struct CircuitNode {
    pub links: Vec<NodeLink>,
    pub internal: bool,
}

/// Binds one element post to a node.
#[derive(Clone, Copy, Debug)]
pub struct NodeLink {
    /// Index of the post (or internal node) within the element.
    pub num: usize,
    pub elm: ElmRef,
}

/// Per row/column bookkeeping used by [`Simulator::simplify_matrix`].
#[derive(Clone, Debug)]
pub struct RowInfo {
    pub typ: i32,
    pub map_col: i32,
    pub map_row: i32,
    pub value: f64,
    pub rs_changes: bool,
    pub ls_changes: bool,
    pub drop_row: bool,
}

pub const ROW_NORMAL: i32 = 0;
pub const ROW_CONST: i32 = 1;

impl Default for RowInfo {
    fn default() -> Self {
        RowInfo {
            typ: ROW_NORMAL,
            map_col: 0,
            map_row: 0,
            value: 0.0,
            rs_changes: false,
            ls_changes: false,
            drop_row: false,
        }
    }
}

/// One wire and the neighbours used to derive its current.
#[derive(Clone, Debug)]
pub struct WireInfo {
    pub wire: ElmRef,
    pub neighbors: Vec<ElmRef>,
    pub post: usize,
}

/// Solver state — the object the Java elements knew as `sim`.
///
/// Beyond the matrix this carries the handful of globals elements consult
/// (timestep, convergence flag, UI options that affect geometry such as the
/// grid size, and the RNG).
#[derive(Clone)]
pub struct State {
    // --- topology ------------------------------------------------------
    pub node_list: Vec<CircuitNode>,
    pub voltage_sources: Vec<ElmRef>,
    pub voltage_source_count: usize,
    pub non_linear: bool,

    // --- linear system -------------------------------------------------
    pub matrix: Matrix,
    pub right_side: Vec<f64>,
    pub orig_matrix: Vec<f64>,
    pub orig_right_side: Vec<f64>,
    pub row_info: Vec<RowInfo>,
    pub permute: Vec<i32>,
    pub matrix_size: usize,
    pub matrix_full_size: usize,
    pub needs_map: bool,

    // --- solution ------------------------------------------------------
    pub node_voltages: Vec<f64>,
    pub last_node_voltages: Vec<f64>,
    /// Solved current of each voltage source, indexed by `volt_source`.
    /// Read by SPICE-style CCVS/CCCS elements that borrow a sibling
    /// `VoltageElm`'s source.
    pub voltage_source_currents: Vec<f64>,

    // --- iteration control ---------------------------------------------
    pub converged: bool,
    pub sub_iterations: usize,

    // --- time ----------------------------------------------------------
    pub t: f64,
    pub time_step: f64,
    pub max_time_step: f64,
    pub min_time_step: f64,
    pub time_step_accum: f64,
    pub time_step_count: usize,
    pub adjust_time_step: bool,
    pub dc_analysis: bool,

    // --- options elements read -----------------------------------------
    /// Grid pitch in circuit units; 8 when "small grid" is selected.
    pub grid_size: i32,
    pub voltage_range: f64,
    pub euro_resistors: bool,
    pub euro_gates: bool,
    pub dots: bool,
    pub volts_check: bool,
    pub power_check: bool,
    pub show_values: bool,
    pub conventional_current: bool,
    pub white_background: bool,
    /// Simulation speed scrollbar position (0..260).
    pub speed_bar: f64,
    pub current_bar: f64,
    pub power_bar: f64,
    /// How far the current dots advance per drawn frame, per amp.
    pub current_mult: f64,
    /// Power-display brightness multiplier.
    pub power_mult: f64,
    /// Whether the previous frame ran, i.e. `CirSim.lastTime != 0`: the current
    /// multiplier needs two frames to span a frame time.
    pub last_frame_ran: bool,
    pub show_resistance_in_voltage_sources: bool,

    pub rand: Rng,
    /// Set when the simulator has aborted; holds an untranslated message key
    /// (the GUI localises it).
    pub stop_message: Option<String>,

    /// Where elements wired to each other over I²C meet. The matrix carries
    /// no I²C traffic — see [`crate::i2c`] for why the protocol sits here
    /// instead of on SDA and SCL.
    pub i2c: crate::i2c::I2cBus,

    /// Where a board hands the cycle-stamped edges of its pins to the
    /// elements wired to them — see [`crate::pin_trace`].
    pub pin_traces: crate::pin_trace::PinTraces,

    /// Where serial transmitters post their bytes for the receivers wired
    /// to them — see [`crate::uart`].
    pub uart: crate::uart::UartBus,
}

impl Default for State {
    fn default() -> Self {
        State {
            node_list: Vec::new(),
            voltage_sources: Vec::new(),
            voltage_source_count: 0,
            non_linear: false,
            matrix: Matrix::new(0),
            right_side: Vec::new(),
            orig_matrix: Vec::new(),
            orig_right_side: Vec::new(),
            row_info: Vec::new(),
            permute: Vec::new(),
            matrix_size: 0,
            matrix_full_size: 0,
            needs_map: false,
            node_voltages: Vec::new(),
            last_node_voltages: Vec::new(),
            voltage_source_currents: Vec::new(),
            converged: true,
            sub_iterations: 0,
            t: 0.0,
            time_step: 0.0,
            max_time_step: 5e-6,
            min_time_step: 50e-12,
            time_step_accum: 0.0,
            time_step_count: 0,
            adjust_time_step: false,
            dc_analysis: false,
            grid_size: 16,
            voltage_range: 5.0,
            euro_resistors: false,
            euro_gates: false,
            dots: true,
            volts_check: true,
            power_check: false,
            show_values: true,
            conventional_current: true,
            white_background: false,
            speed_bar: 117.0,
            current_bar: 50.0,
            power_bar: 50.0,
            current_mult: 1.0,
            power_mult: 1.0,
            last_frame_ran: false,
            show_resistance_in_voltage_sources: true,
            rand: Rng::default_seeded(),
            stop_message: None,
            i2c: crate::i2c::I2cBus::default(),
            pin_traces: crate::pin_trace::PinTraces::default(),
            uart: crate::uart::UartBus::default(),
        }
    }
}

impl State {
    /// `nodeList.size()` — the row offset for voltage sources.
    #[inline]
    pub fn node_count(&self) -> i32 {
        self.node_list.len() as i32
    }

    #[inline]
    pub fn getrand(&mut self, x: i32) -> i32 {
        self.rand.getrand(x)
    }

    /// Port of `CirSim.getIterCount`.
    pub fn iter_count(&self) -> f64 {
        if self.speed_bar == 0.0 {
            return 0.0;
        }
        0.1 * ((self.speed_bar - 61.0) / 24.0).exp()
    }

    /// Inverse of [`State::iter_count`], used when loading the `$` options line.
    pub fn set_speed_from_iter_count(&mut self, it: f64) {
        if it <= 0.0 {
            self.speed_bar = 0.0;
            return;
        }
        self.speed_bar = (10.0 * it).ln() * 24.0 + 61.5;
    }

    /// Update the two display multipliers for a frame that took `elapsed_ms`.
    ///
    /// Port of the multiplier block at the top of `CirSim.paint`:
    ///
    /// ```text
    /// if (simRunning) {
    ///     if (lastTime != 0) {
    ///         int inc = (int)(sysTime - lastTime);
    ///         currentMult = 1.7 * inc * exp(currentBar/3.5 - 14.2);
    ///         if (!conventionCheckItem.getState()) currentMult = -currentMult;
    ///     }
    ///     lastTime = sysTime;
    /// } else lastTime = 0;
    /// powerMult = exp(powerBar/4.762 - 7);
    /// ```
    ///
    /// The current dots advance once per *drawn frame* by `current * currentMult`
    /// (`CircuitElm.updateDotCount`), so the multiplier has to carry the frame
    /// time: without it the animation speed is set by the frame rate instead of
    /// by the current, and milliamp circuits appear frozen. `elapsed_ms` is that
    /// frame time — the original read it off the wall clock, which the core
    /// never does.
    ///
    /// While the simulation is stopped the dots do not advance and the original
    /// left `currentMult` alone (it zeroes `lastTime`, so the first frame after
    /// resuming does not jump ahead); `powerMult` is refreshed either way.
    ///
    /// `sim_running` is passed in for the same reason [`State::draw_settings`]
    /// takes it: the flag lives on the [`Simulator`], next to the elements.
    pub fn update_display_multipliers(&mut self, sim_running: bool, elapsed_ms: f64) {
        if sim_running {
            if self.last_frame_ran {
                // Java truncates the frame time to whole milliseconds.
                let inc = elapsed_ms as i32 as f64;
                let c = (self.current_bar / 3.5 - 14.2).exp();
                let mut mult = 1.7 * inc * c;
                if !self.conventional_current {
                    mult = -mult;
                }
                self.current_mult = mult;
            }
            self.last_frame_ran = true;
        } else {
            self.last_frame_ran = false;
        }
        self.power_mult = (self.power_bar / 4.762 - 7.0).exp();
    }

    // ---- stamping helpers ---------------------------------------------

    /// Port of `stampMatrix`.
    pub fn stamp_matrix(&mut self, i: i32, j: i32, x: f64) {
        if i <= 0 || j <= 0 {
            return;
        }
        let mut i = i as usize;
        let mut j = j as usize;
        if self.needs_map {
            let mr = self.row_info[i - 1].map_row;
            // Dropped rows are never stamped again: a row is only droppable
            // when it has no `doStep` changes, so nothing can write to it.
            // Java would index the matrix with -1 here; guard instead.
            if mr < 0 {
                return;
            }
            i = mr as usize;
            let ri = self.row_info[j - 1].clone();
            if ri.typ == ROW_CONST {
                self.right_side[i] -= x * ri.value;
                return;
            }
            j = ri.map_col as usize;
        } else {
            i -= 1;
            j -= 1;
        }
        let n = self.matrix_size;
        if i < n && j < n {
            self.matrix[(i, j)] += x;
        }
    }

    /// Port of `stampRightSide(i, x)`.
    pub fn stamp_right_side(&mut self, i: i32, x: f64) {
        if i <= 0 {
            return;
        }
        let mut i = i as usize;
        if self.needs_map {
            let mr = self.row_info[i - 1].map_row;
            if mr < 0 {
                return;
            }
            i = mr as usize;
        } else {
            i -= 1;
        }
        if i < self.right_side.len() {
            self.right_side[i] += x;
        }
    }

    /// Port of `stampRightSide(i)`: mark the row's right side as changing.
    pub fn stamp_right_side_changes(&mut self, i: i32) {
        if i > 0 {
            self.row_info[i as usize - 1].rs_changes = true;
        }
    }

    /// Port of `stampNonLinear(i)`: mark the row's left side as changing.
    pub fn stamp_non_linear(&mut self, i: i32) {
        if i > 0 {
            self.row_info[i as usize - 1].ls_changes = true;
        }
    }

    /// Port of `stampResistor`.
    pub fn stamp_resistor(&mut self, n1: i32, n2: i32, r: f64) {
        let r0 = 1.0 / r;
        // The original deliberately divides by zero here to raise an error in
        // the browser console. There is no equivalent in a library, so report
        // it through the stop channel instead.
        if r0.is_nan() || r0.is_infinite() {
            self.stop_message = Some(format!("bad resistance {r}"));
            return;
        }
        self.stamp_matrix(n1, n1, r0);
        self.stamp_matrix(n2, n2, r0);
        self.stamp_matrix(n1, n2, -r0);
        self.stamp_matrix(n2, n1, -r0);
    }

    /// Port of `stampConductance`.
    pub fn stamp_conductance(&mut self, n1: i32, n2: i32, r0: f64) {
        self.stamp_matrix(n1, n1, r0);
        self.stamp_matrix(n2, n2, r0);
        self.stamp_matrix(n1, n2, -r0);
        self.stamp_matrix(n2, n1, -r0);
    }

    /// Port of `stampVoltageSource(n1, n2, vs, v)`.
    pub fn stamp_voltage_source(&mut self, n1: i32, n2: i32, vs: usize, v: f64) {
        let vn = self.node_count() + vs as i32;
        self.stamp_matrix(vn, n1, -1.0);
        self.stamp_matrix(vn, n2, 1.0);
        self.stamp_right_side(vn, v);
        self.stamp_matrix(n1, vn, 1.0);
        self.stamp_matrix(n2, vn, -1.0);
    }

    /// Port of `stampVoltageSource(n1, n2, vs)` — voltage supplied later by
    /// [`State::update_voltage_source`].
    pub fn stamp_voltage_source_dynamic(&mut self, n1: i32, n2: i32, vs: usize) {
        let vn = self.node_count() + vs as i32;
        self.stamp_matrix(vn, n1, -1.0);
        self.stamp_matrix(vn, n2, 1.0);
        self.stamp_right_side_changes(vn);
        self.stamp_matrix(n1, vn, 1.0);
        self.stamp_matrix(n2, vn, -1.0);
    }

    /// Port of `updateVoltageSource`.
    pub fn update_voltage_source(&mut self, _n1: i32, _n2: i32, vs: usize, v: f64) {
        let vn = self.node_count() + vs as i32;
        self.stamp_right_side(vn, v);
    }

    /// Port of `stampCurrentSource`.
    pub fn stamp_current_source(&mut self, n1: i32, n2: i32, i: f64) {
        self.stamp_right_side(n1, -i);
        self.stamp_right_side(n2, i);
    }

    /// Port of `stampVCVS`.
    pub fn stamp_vcvs(&mut self, n1: i32, n2: i32, coef: f64, vs: usize) {
        let vn = self.node_count() + vs as i32;
        self.stamp_matrix(vn, n1, coef);
        self.stamp_matrix(vn, n2, -coef);
    }

    /// Port of `stampVCCurrentSource`.
    pub fn stamp_vccs(&mut self, cn1: i32, cn2: i32, vn1: i32, vn2: i32, g: f64) {
        self.stamp_matrix(cn1, vn1, g);
        self.stamp_matrix(cn2, vn2, g);
        self.stamp_matrix(cn1, vn2, -g);
        self.stamp_matrix(cn2, vn1, -g);
    }

    /// Port of `stampCCCS`.
    pub fn stamp_cccs(&mut self, n1: i32, n2: i32, vs: usize, gain: f64) {
        let vn = self.node_count() + vs as i32;
        self.stamp_matrix(n1, vn, gain);
        self.stamp_matrix(n2, vn, -gain);
    }

    /// Build the [`DrawSettings`] a renderer needs for one frame.
    pub fn draw_settings(&self, sim_running: bool) -> DrawSettings {
        let mut s = DrawSettings {
            voltage_range: self.voltage_range,
            volts_check: self.volts_check,
            power_check: self.power_check,
            show_values: self.show_values,
            dots_check: self.dots,
            conventional_current: self.conventional_current,
            sim_running,
            power_mult: self.power_mult,
            current_mult: self.current_mult,
            euro_resistors: self.euro_resistors,
            euro_gates: self.euro_gates,
            white_background: self.white_background,
            ..DrawSettings::default()
        };
        if self.white_background {
            s.white_color = crate::color::Color::BLACK;
            s.light_gray_color = crate::color::Color::BLACK;
        }
        s.rebuild_color_scale(
            &crate::color::Color::GREEN,
            &crate::color::Color::RED,
            &crate::color::Color::GRAY,
        );
        s
    }
}

/// Flags for [`Simulator::read_circuit`], mirroring `CirSim.RC_*`.
pub const RC_RETAIN: u32 = 1;
pub const RC_NO_CENTER: u32 = 2;
pub const RC_SUBCIRCUITS: u32 = 4;
pub const RC_KEEP_TITLE: u32 = 8;

/// The circuit document plus its solver.
pub struct Simulator {
    pub elms: Vec<Box<dyn Elm>>,
    pub st: State,

    /// Docked scopes (up to 20 in the original).
    pub scopes: Vec<crate::scope::Scope>,
    /// Slider definitions bound to element fields.
    pub adjustables: Vec<Adjustable>,

    pub hint_type: i32,
    pub hint_item1: i32,
    pub hint_item2: i32,

    pub analyze_flag: bool,
    pub sim_running: bool,

    /// Posts that should be drawn (shared by exactly one element).
    pub post_draw_list: Vec<Point>,
    /// Posts that are only connected to one element but sit inside another.
    pub bad_connection_list: Vec<Point>,

    pub title: String,
    /// Bumped whenever the document changes, so a GUI can invalidate caches.
    pub revision: u64,

    // analysis scratch
    node_map: HashMap<Point, usize>,
    node_groups: Vec<usize>,
    group_node: Vec<i32>,
    post_count_map: HashMap<Point, i32>,
    wire_info_list: Vec<WireInfo>,
    pub unconnected_nodes: Vec<NodeRef>,
    /// Shared registry for `LabeledNodeElm`: label → node. Reset per analysis.
    pub labeled_nodes: HashMap<String, NodeRef>,

    /// Named model registries (diode, transistor, logic, subcircuit).
    pub models: crate::models::ModelStore,

    /// Step counter for display.
    pub steps: u64,
}

/// One slider bound to an element field.
#[derive(Clone, Debug)]
pub struct Adjustable {
    pub elm: ElmRef,
    pub edit_item: usize,
    pub min_value: f64,
    pub max_value: f64,
    pub slider_text: String,
    /// 0..1 position, as shown by the slider widget.
    pub position: f64,
}

impl Adjustable {
    /// Port of `Adjustable.getSliderValue` semantics, inverted.
    pub fn value_from_position(&self, pos: f64) -> f64 {
        self.min_value + (self.max_value - self.min_value) * pos
    }
}

impl Default for Simulator {
    fn default() -> Self {
        Self::new()
    }
}

impl Simulator {
    pub fn new() -> Self {
        Simulator {
            elms: Vec::new(),
            st: State::default(),
            scopes: Vec::new(),
            adjustables: Vec::new(),
            hint_type: -1,
            hint_item1: 0,
            hint_item2: 0,
            analyze_flag: true,
            sim_running: true,
            post_draw_list: Vec::new(),
            bad_connection_list: Vec::new(),
            title: String::new(),
            revision: 0,
            node_map: HashMap::new(),
            node_groups: Vec::new(),
            group_node: Vec::new(),
            post_count_map: HashMap::new(),
            wire_info_list: Vec::new(),
            unconnected_nodes: Vec::new(),
            labeled_nodes: HashMap::new(),
            models: crate::models::ModelStore::new(),
            steps: 0,
        }
    }

    pub fn need_analyze(&mut self) {
        self.analyze_flag = true;
    }

    pub fn add_elm(&mut self, e: Box<dyn Elm>) -> ElmRef {
        self.elms.push(e);
        self.revision += 1;
        self.need_analyze();
        self.elms.len() - 1
    }

    pub fn get_elm(&self, n: usize) -> Option<&dyn Elm> {
        self.elms.get(n).map(|b| b.as_ref())
    }

    pub fn get_elm_mut(&mut self, n: usize) -> Option<&mut Box<dyn Elm>> {
        self.elms.get_mut(n)
    }

    pub fn count_scope_elms(&self) -> usize {
        self.elms
            .iter()
            .filter(|e| is_a(e.kind(), ElmKind::Scope))
            .count()
    }

    // =====================================================================
    // Analysis
    // =====================================================================

    /// Port of `analyzeCircuit`.
    pub fn analyze_circuit(&mut self) {
        if self.elms.is_empty() {
            self.post_draw_list.clear();
            self.bad_connection_list.clear();
            return;
        }
        self.st.stop_message = None;
        self.st.node_list = Vec::new();
        // Traces are keyed by node number, and the numbers are about to be
        // handed out again.
        self.st.pin_traces.clear();
        self.st.i2c.clear_joins();
        self.st.uart.clear();
        self.post_count_map = HashMap::new();

        self.calculate_wire_closure();
        self.set_ground_node();

        self.labeled_nodes.clear();
        self.make_node_list();
        self.make_post_draw_list();
        if !self.calc_wire_info() {
            return;
        }
        self.node_map = HashMap::new();
        self.node_groups = Vec::new();
        self.group_node = Vec::new();

        let mut vscount = 0usize;
        self.st.non_linear = false;

        for i in 0..self.elms.len() {
            if self.elms[i].non_linear() {
                self.st.non_linear = true;
            }
            let ivs = self.elms[i].voltage_source_count();
            for j in 0..ivs {
                self.st.voltage_sources.push(i);
                self.elms[i].set_voltage_source(j, vscount as i32);
                vscount += 1;
            }
        }
        self.st.voltage_source_count = vscount;

        // Show resistance in voltage sources only when there is a single one.
        let mut got_voltage_source = false;
        self.st.show_resistance_in_voltage_sources = true;
        for e in self.elms.iter() {
            if is_a(e.kind(), ElmKind::VoltageElm) {
                if got_voltage_source {
                    self.st.show_resistance_in_voltage_sources = false;
                } else {
                    got_voltage_source = true;
                }
            }
        }

        self.find_unconnected_nodes();
        if !self.validate_circuit() {
            return;
        }

        self.st.time_step = self.st.max_time_step;
        self.stamp_circuit();
    }

    /// Port of `calculateWireClosure`.
    ///
    /// The Java version used a `HashMap<Point, NodeMapEntry>` whose entries were
    /// merged by reassigning shared references. Here the same equivalence
    /// classes are maintained with a union-find over entry indices, which is
    /// order independent and gives the identical partition.
    fn calculate_wire_closure(&mut self) {
        self.node_map.clear();
        self.node_groups.clear();
        self.group_node.clear();
        self.wire_info_list.clear();

        for i in 0..self.elms.len() {
            if !is_a(self.elms[i].kind(), ElmKind::Wire) {
                continue;
            }
            self.elms[i].set_wire_info_gathered(false);
            self.wire_info_list.push(WireInfo {
                wire: i,
                neighbors: Vec::new(),
                post: 0,
            });
            let p0 = self.elms[i].post(0);
            let p1 = self.elms[i].post(1);
            let cn = self.node_map.get(&p0).copied();
            let cn2 = self.node_map.get(&p1).copied();
            match (cn, cn2) {
                (Some(a), Some(b)) => {
                    let ra = self.find_group(a);
                    let rb = self.find_group(b);
                    if ra != rb {
                        self.node_groups[rb] = ra;
                    }
                }
                (Some(a), None) => {
                    self.node_map.insert(p1, a);
                }
                (None, Some(b)) => {
                    self.node_map.insert(p0, b);
                }
                (None, None) => {
                    let g = self.node_groups.len();
                    self.node_groups.push(g);
                    self.group_node.push(-1);
                    self.node_map.insert(p0, g);
                    self.node_map.insert(p1, g);
                }
            }
        }
    }

    fn find_group(&mut self, mut g: usize) -> usize {
        while self.node_groups[g] != g {
            let parent = self.node_groups[g];
            self.node_groups[g] = self.node_groups[parent];
            g = self.node_groups[g];
        }
        g
    }

    fn get_group_node(&mut self, g: usize) -> i32 {
        let r = self.find_group(g);
        self.group_node[r]
    }

    fn set_group_node(&mut self, g: usize, n: i32) {
        let r = self.find_group(g);
        self.group_node[r] = n;
    }

    /// Port of `calcWireInfo`.
    fn calc_wire_info(&mut self) -> bool {
        let mut moved = 0usize;
        let mut i = 0usize;
        while i < self.wire_info_list.len() {
            let wi_wire = self.wire_info_list[i].wire;
            let node0 = self.elms[wi_wire].get_node(0) as usize;
            let (wx, wy) = {
                let b = self.elms[wi_wire].base();
                (b.x, b.y)
            };
            let (wx2, wy2) = {
                let b = self.elms[wi_wire].base();
                (b.x2, b.y2)
            };

            let mut neighbors0: Vec<ElmRef> = Vec::new();
            let mut neighbors1: Vec<ElmRef> = Vec::new();
            let mut is_ready0 = true;
            let mut is_ready1 = true;

            let links = self.st.node_list[node0].links.clone();
            for l in links.iter() {
                if l.elm == wi_wire {
                    continue;
                }
                let pt = self.elms[l.elm].post(l.num);
                let not_ready = is_a(self.elms[l.elm].kind(), ElmKind::Wire)
                    && !self.elms[l.elm].wire_info_gathered();
                if pt.x == wx && pt.y == wy {
                    neighbors0.push(l.elm);
                    if not_ready {
                        is_ready0 = false;
                    }
                } else if pt.x == wx2 && pt.y == wy2 {
                    neighbors1.push(l.elm);
                    if not_ready {
                        is_ready1 = false;
                    }
                }
            }

            if is_ready0 {
                self.wire_info_list[i].neighbors = neighbors0;
                self.wire_info_list[i].post = 0;
                self.elms[wi_wire].set_wire_info_gathered(true);
                moved = 0;
                i += 1;
            } else if is_ready1 {
                self.wire_info_list[i].neighbors = neighbors1;
                self.wire_info_list[i].post = 1;
                self.elms[wi_wire].set_wire_info_gathered(true);
                moved = 0;
                i += 1;
            } else {
                let w = self.wire_info_list.remove(i);
                self.wire_info_list.push(w);
                moved += 1;
                if moved > self.wire_info_list.len() * 2 {
                    self.stop("wire loop detected", Some(wi_wire));
                    return false;
                }
            }
        }
        true
    }

    /// Port of `setGroundNode`.
    fn set_ground_node(&mut self) {
        let mut got_ground = false;
        let mut got_rail = false;
        let mut volt: Option<ElmRef> = None;

        for i in 0..self.elms.len() {
            if is_a(self.elms[i].kind(), ElmKind::Ground) {
                got_ground = true;
                break;
            }
            if is_a(self.elms[i].kind(), ElmKind::RailElm) {
                got_rail = true;
            }
            if volt.is_none() && is_a(self.elms[i].kind(), ElmKind::VoltageElm) {
                volt = Some(i);
            }
        }

        if let (Some(vi), false, false) = (volt, got_ground, got_rail) {
            let pt = self.elms[vi].post(0);
            self.st.node_list.push(CircuitNode::default());
            match self.node_map.get(&pt).copied() {
                Some(g) => self.set_group_node(g, 0),
                None => {
                    let g = self.node_groups.len();
                    self.node_groups.push(g);
                    self.group_node.push(0);
                    self.node_map.insert(pt, g);
                }
            }
        } else {
            self.st.node_list.push(CircuitNode::default());
        }
    }

    /// Port of `makeNodeList`.
    ///
    /// Node numbering follows `elm_list` order, exactly as in the original;
    /// changing it changes circuit behaviour, so this order is load-bearing.
    fn make_node_list(&mut self) {
        let mut vscount = 0usize;
        for i in 0..self.elms.len() {
            let inodes = self.elms[i].internal_node_count_with(&self.labeled_nodes);
            let ivs = self.elms[i].voltage_source_count();
            let posts = self.elms[i].post_count();

            for j in 0..posts {
                let pt = self.elms[i].post(j);
                let g = self.post_count_map.entry(pt).or_insert(0);
                *g += 1;

                let entry = self.node_map.get(&pt).copied();
                let existing = match entry {
                    Some(e) => self.get_group_node(e),
                    None => -1,
                };
                if existing < 0 {
                    let newn = self.st.node_list.len() as i32;
                    let mut cn = CircuitNode::default();
                    cn.links.push(NodeLink { num: j, elm: i });
                    self.st.node_list.push(cn);
                    self.elms[i].set_node_with(j, newn, &mut self.labeled_nodes);
                    match entry {
                        Some(e) => self.set_group_node(e, newn),
                        None => {
                            let g = self.node_groups.len();
                            self.node_groups.push(g);
                            self.group_node.push(newn);
                            self.node_map.insert(pt, g);
                        }
                    }
                } else {
                    let n = existing as usize;
                    self.st.node_list[n].links.push(NodeLink { num: j, elm: i });
                    self.elms[i].set_node_with(j, existing, &mut self.labeled_nodes);
                    if existing == 0 {
                        let mut st = std::mem::take(&mut self.st);
                        self.elms[i].set_node_voltage(j, 0.0, &mut st);
                        self.st = st;
                    }
                }
            }
            for j in 0..inodes {
                let num = j + posts;
                let cn = CircuitNode {
                    internal: true,
                    links: vec![NodeLink { num, elm: i }],
                };
                let newn = self.st.node_list.len() as i32;
                self.st.node_list.push(cn);
                self.elms[i].set_node_with(num, newn, &mut self.labeled_nodes);
            }

            vscount += ivs;
        }

        self.st.voltage_sources = Vec::with_capacity(vscount);
    }

    /// Port of `findUnconnectedNodes`.
    fn find_unconnected_nodes(&mut self) {
        let mut closure = vec![false; self.st.node_list.len()];
        let mut changed = true;
        self.unconnected_nodes.clear();
        if closure.is_empty() {
            return;
        }
        closure[0] = true;
        while changed {
            changed = false;
            for i in 0..self.elms.len() {
                if is_a(self.elms[i].kind(), ElmKind::Wire) {
                    continue;
                }
                let ccount = self.elms[i].connection_node_count();
                for j in 0..ccount {
                    let cnj = self.elms[i].connection_node(j) as usize;
                    if cnj >= closure.len() {
                        continue;
                    }
                    if !closure[cnj] {
                        if self.elms[i].has_ground_connection(j) {
                            closure[cnj] = true;
                            changed = true;
                        }
                        continue;
                    }
                    for k in 0..ccount {
                        if j == k {
                            continue;
                        }
                        let kn = self.elms[i].connection_node(k) as usize;
                        if kn >= closure.len() {
                            continue;
                        }
                        if self.elms[i].connection(j, k) && !closure[kn] {
                            closure[kn] = true;
                            changed = true;
                        }
                    }
                }
            }
            if changed {
                continue;
            }
            for (i, c) in closure.iter_mut().enumerate() {
                if !*c && !self.st.node_list[i].internal {
                    self.unconnected_nodes.push(i as i32);
                    *c = true;
                    changed = true;
                    break;
                }
            }
        }
    }

    /// Port of `connectUnconnectedNodes`.
    fn connect_unconnected_nodes(&mut self) {
        for i in 0..self.unconnected_nodes.len() {
            let n = self.unconnected_nodes[i];
            let mut st = std::mem::take(&mut self.st);
            st.stamp_resistor(0, n, 1e8);
            self.st = st;
        }
    }

    /// Port of `validateCircuit`.
    fn validate_circuit(&mut self) -> bool {
        for i in 0..self.elms.len() {
            let kind = self.elms[i].kind();

            if is_a(kind, ElmKind::Inductor) {
                let dest = self.elms[i].get_node(1);
                let start = self.elms[i].get_node(0);
                if !find_path(&self.elms, FindKind::Induct, i, dest, start) {
                    self.elms[i].reset();
                }
            }
            if is_a(kind, ElmKind::CurrentElm) {
                let dest = self.elms[i].get_node(1);
                let start = self.elms[i].get_node(0);
                let broken = !find_path(&self.elms, FindKind::Induct, i, dest, start);
                self.elms[i].set_broken(broken);
            }
            if is_a(kind, ElmKind::VCCSElm) {
                let out0 = self.elms[i].output_node(0);
                let out1 = self.elms[i].output_node(1);
                let broken = if self.elms[i].has_current_output() {
                    !find_path(&self.elms, FindKind::Induct, i, out1, out0)
                } else {
                    false
                };
                self.elms[i].set_broken(broken);
            }

            let post_count = self.elms[i].post_count();
            if post_count == 2 {
                if is_a(kind, ElmKind::VoltageElm)
                    || (self.elms[i].is_wire() && !is_a(kind, ElmKind::Wire))
                {
                    let dest = self.elms[i].get_node(1);
                    let start = self.elms[i].get_node(0);
                    if find_path(&self.elms, FindKind::Voltage, i, dest, start) {
                        self.stop("Voltage source/wire loop with no resistance!", Some(i));
                        return false;
                    }
                }
            } else if is_a(kind, ElmKind::Switch2) {
                let start = self.elms[i].get_node(0);
                for j in 1..post_count {
                    if self.elms[i].connection(0, j) {
                        let dest = self.elms[i].get_node(j);
                        if find_path(&self.elms, FindKind::Voltage, i, dest, start) {
                            self.stop("Voltage source/wire loop with no resistance!", Some(i));
                            return false;
                        }
                    }
                }
            }

            if is_a(kind, ElmKind::RailElm) || is_a(kind, ElmKind::LogicInput) {
                let start = self.elms[i].get_node(0);
                if find_path(&self.elms, FindKind::Voltage, i, 0, start) {
                    self.stop("Path to ground with no resistance!", Some(i));
                    return false;
                }
            }

            if is_a(kind, ElmKind::CapacitorElm) {
                let dest = self.elms[i].get_node(1);
                let start = self.elms[i].get_node(0);
                if find_path(&self.elms, FindKind::Short, i, dest, start) {
                    let mut st = std::mem::take(&mut self.st);
                    self.elms[i].shorted(&mut st);
                    self.st = st;
                } else if find_path(&self.elms, FindKind::CapV, i, dest, start) {
                    self.stop("Capacitor loop with no resistance!", Some(i));
                    return false;
                }
            }
        }
        true
    }

    fn stop(&mut self, msg: &str, _ce: Option<ElmRef>) {
        self.st.stop_message = Some(msg.to_string());
        self.st.matrix = Matrix::new(0);
        self.st.matrix_size = 0;
        self.sim_running = false;
        self.analyze_flag = false;
    }

    /// Port of `makePostDrawList`.
    fn make_post_draw_list(&mut self) {
        self.post_draw_list.clear();
        self.bad_connection_list.clear();
        let mut keys: Vec<(Point, i32)> =
            self.post_count_map.iter().map(|(p, c)| (*p, *c)).collect();
        // Deterministic order; the original relied on HashMap iteration, which
        // only affected the order posts are painted in.
        keys.sort_by_key(|(p, _)| (p.x, p.y));

        for (cn, count) in keys {
            if count != 2 {
                self.post_draw_list.push(cn);
            }
            if count == 1 {
                let mut bad = false;
                for j in 0..self.elms.len() {
                    if bad {
                        break;
                    }
                    if self.elms[j].is_graphic() {
                        continue;
                    }
                    if !self.elms[j].bounding_box().contains(cn.x, cn.y) {
                        continue;
                    }
                    let pc = self.elms[j].post_count();
                    let mut k = 0;
                    while k < pc {
                        if self.elms[j].post(k) == cn {
                            break;
                        }
                        k += 1;
                    }
                    if k == pc {
                        bad = true;
                    }
                }
                if bad {
                    self.bad_connection_list.push(cn);
                }
            }
        }
        self.post_count_map.clear();
    }

    // =====================================================================
    // Matrix assembly
    // =====================================================================

    /// Port of `stampCircuit`.
    pub fn stamp_circuit(&mut self) {
        let matrix_size = self.st.node_list.len().saturating_sub(1) + self.st.voltage_source_count;
        self.st.matrix = Matrix::new(matrix_size);
        self.st.right_side = vec![0.0; matrix_size];
        self.st.node_voltages = vec![0.0; self.st.node_list.len().saturating_sub(1)];
        self.st.last_node_voltages = vec![0.0; self.st.node_voltages.len()];
        self.st.voltage_source_currents = vec![0.0; self.st.voltage_source_count];
        self.st.orig_matrix = vec![0.0; matrix_size * matrix_size];
        self.st.orig_right_side = vec![0.0; matrix_size];
        self.st.matrix_size = matrix_size;
        self.st.matrix_full_size = matrix_size;
        self.st.row_info = vec![RowInfo::default(); matrix_size];
        self.st.permute = vec![0; matrix_size];
        self.st.needs_map = false;

        self.connect_unconnected_nodes();

        let siblings = crate::elm::collect_sibling_voltage_sources(&self.elms);
        for e in self.elms.iter_mut() {
            e.set_parent_list(&siblings);
        }

        for i in 0..self.elms.len() {
            let mut st = std::mem::take(&mut self.st);
            self.elms[i].stamp(&mut st);
            self.st = st;
        }

        if !self.simplify_matrix(matrix_size) {
            return;
        }
        if self.st.matrix_size == 0 && self.st.stop_message.is_some() {
            return;
        }

        if !self.st.non_linear && !self.st.matrix.lu_factor(&mut self.st.permute) {
            self.stop("Singular matrix!", None);
        }
    }

    /// Port of `simplifyMatrix`.
    ///
    /// Rows with a single non-constant entry become constants and are dropped;
    /// later stamps fold them into the right-hand side through
    /// [`State::stamp_matrix`].
    fn simplify_matrix(&mut self, matrix_size: usize) -> bool {
        let n = matrix_size;
        {
            let mut i: i64 = 0;
            while (i as usize) < n {
                let iu = i as usize;
                let mut qp: i64 = -1;
                let mut qv = 0.0f64;
                let re = self.st.row_info[iu].clone();
                if re.ls_changes || re.drop_row || re.rs_changes {
                    i += 1;
                    continue;
                }
                let mut rsadd = 0.0f64;
                let mut j = 0usize;
                while j < n {
                    let q = self.st.matrix[(iu, j)];
                    if self.st.row_info[j].typ == ROW_CONST {
                        rsadd -= self.st.row_info[j].value * q;
                        j += 1;
                        continue;
                    }
                    if q == 0.0 {
                        j += 1;
                        continue;
                    }
                    if qp == -1 {
                        qp = j as i64;
                        qv = q;
                        j += 1;
                        continue;
                    }
                    break;
                }
                if j == n {
                    if qp == -1 {
                        self.stop("Matrix error", None);
                        return false;
                    }
                    let qpu = qp as usize;
                    if self.st.row_info[qpu].typ != ROW_NORMAL {
                        // The original printed a diagnostic and continued.
                        i += 1;
                        continue;
                    }
                    self.st.row_info[qpu].typ = ROW_CONST;
                    self.st.row_info[qpu].value = (self.st.right_side[iu] + rsadd) / qv;
                    self.st.row_info[iu].drop_row = true;
                    i = -1;
                }
                i += 1;
            }
        }

        // Find the size of the reduced matrix.
        let mut nn = 0usize;
        for i in 0..n {
            if self.st.row_info[i].typ == ROW_NORMAL {
                self.st.row_info[i].map_col = nn as i32;
                nn += 1;
            } else if self.st.row_info[i].typ == ROW_CONST {
                self.st.row_info[i].map_col = -1;
            }
        }

        let newsize = nn;
        let mut newmatx = vec![0.0f64; newsize * newsize];
        let mut newrs = vec![0.0f64; newsize];
        let mut ii = 0usize;
        for i in 0..n {
            if self.st.row_info[i].drop_row {
                self.st.row_info[i].map_row = -1;
                continue;
            }
            newrs[ii] = self.st.right_side[i];
            self.st.row_info[i].map_row = ii as i32;
            for j in 0..n {
                if self.st.row_info[j].typ == ROW_CONST {
                    newrs[ii] -= self.st.row_info[j].value * self.st.matrix[(i, j)];
                } else {
                    let col = self.st.row_info[j].map_col as usize;
                    newmatx[ii * newsize + col] += self.st.matrix[(i, j)];
                }
            }
            ii += 1;
        }

        self.st.matrix = Matrix::from_flat(newsize, newmatx);
        self.st.right_side = newrs;
        self.st.matrix_size = newsize;
        self.st.orig_right_side = self.st.right_side.clone();
        self.st.orig_matrix = self.st.matrix.as_flat().to_vec();
        self.st.needs_map = true;
        true
    }

    // =====================================================================
    // Time stepping
    // =====================================================================

    /// Port of `runCircuit`.
    ///
    /// `max_outer_iters` bounds how many timesteps to take; the original
    /// derived the same number from wall-clock time each animation frame.
    pub fn run_circuit(&mut self, max_outer_iters: u32) {
        self.run_circuit_until(max_outer_iters, &mut || false);
    }

    /// `run_circuit`, but asking `out_of_time` after every finished step and
    /// dropping the rest of the frame's iterations as soon as it says yes.
    ///
    /// The original checked the clock the same way (`tm - lastFrameTime >
    /// 500` in `runCircuit`), so a machine that cannot keep up slows the
    /// simulation down instead of freezing the page. The core has no clock of
    /// its own; the host brings one.
    pub fn run_circuit_until(
        &mut self,
        max_outer_iters: u32,
        out_of_time: &mut dyn FnMut() -> bool,
    ) {
        // Note: a zero-size matrix is *not* a reason to stop. `simplifyMatrix`
        // reduces a purely resistive circuit to row constants, leaving
        // `matrix_size == 0`, and the solved values are then read back out of
        // `row_info` by `apply_solved_right_side`. The original only bailed out
        // when the element list was empty.
        if self.elms.is_empty() {
            return;
        }
        if self.st.stop_message.is_some() {
            return;
        }

        let delay_wire_processing = self.can_delay_wire_processing();
        let time_step_count_at_frame_start = self.st.time_step_count;

        let mut good_iterations = 100i32;
        let mut good_iteration = true;

        let mut iter = 0u32;
        while iter < max_outer_iters {
            iter += 1;

            if good_iterations >= 3 && self.st.time_step < self.st.max_time_step && good_iteration {
                self.st.time_step = (self.st.time_step * 2.0).min(self.st.max_time_step);
                self.stamp_circuit();
                good_iterations = 0;
            }
            if self.st.stop_message.is_some() {
                return;
            }

            // Everything on the I²C bus has to announce itself again this
            // step; an element that has been deleted stops doing so and drops
            // off. Slaves attach in `start_iteration`, masters run in
            // `step_finished`, so this has to come before both.
            self.st.i2c.begin_step();
            // The same for pin traces: watchers watch again in
            // `start_iteration`, boards publish in `step_finished`.
            self.st.pin_traces.begin_step();
            // Serial bytes are kept for the step they were sent in and the
            // next.
            self.st.uart.begin_step();

            for i in 0..self.elms.len() {
                let mut st = std::mem::take(&mut self.st);
                self.elms[i].start_iteration(&mut st);
                self.st = st;
            }
            self.steps += 1;

            let subiter_count: usize =
                if self.st.adjust_time_step && self.st.time_step / 2.0 > self.st.min_time_step {
                    100
                } else {
                    5000
                };
            let mut subiter = 0usize;
            while subiter < subiter_count {
                self.st.converged = true;
                self.st.sub_iterations = subiter;

                self.st.right_side.copy_from_slice(&self.st.orig_right_side);
                if self.st.non_linear {
                    self.st
                        .matrix
                        .copy_from_flat(&self.st.orig_matrix, self.st.matrix_size);
                }

                for i in 0..self.elms.len() {
                    let mut st = std::mem::take(&mut self.st);
                    self.elms[i].do_step(&mut st);
                    self.st = st;
                }
                if self.st.stop_message.is_some() {
                    return;
                }

                let n = self.st.matrix_size;
                let mut bad = false;
                'scan: for j in 0..n {
                    for i in 0..n {
                        let x = self.st.matrix[(i, j)];
                        if x.is_nan() || x.is_infinite() {
                            bad = true;
                            break 'scan;
                        }
                    }
                }
                if bad {
                    self.stop("nan/infinite matrix!", None);
                    return;
                }

                if self.st.non_linear {
                    if self.st.converged && subiter > 0 {
                        break;
                    }
                    if !self.st.matrix.lu_factor(&mut self.st.permute) {
                        self.stop("Singular matrix!", None);
                        return;
                    }
                }
                self.st
                    .matrix
                    .lu_solve(&self.st.permute, &mut self.st.right_side);
                self.apply_solved_right_side();
                if !self.st.non_linear {
                    break;
                }
                subiter += 1;
            }

            if subiter == subiter_count {
                // Convergence failed.
                good_iterations = 0;
                if self.st.adjust_time_step {
                    self.st.time_step /= 2.0;
                }
                if self.st.time_step < self.st.min_time_step || !self.st.adjust_time_step {
                    self.stop("Convergence failed!", None);
                    break;
                }
                // Re-run this step with the smaller timestep.
                let lv = std::mem::take(&mut self.st.last_node_voltages);
                self.set_node_voltages_from(&lv);
                self.st.last_node_voltages = lv;
                self.stamp_circuit();
                continue;
            }

            if subiter < 3 && good_iteration {
                good_iterations += 1;
            } else {
                good_iterations = 0;
            }
            self.st.t += self.st.time_step;
            self.st.time_step_accum += self.st.time_step;
            good_iteration = true;
            if self.st.time_step_accum >= self.st.max_time_step {
                self.st.time_step_accum -= self.st.max_time_step;
                self.st.time_step_count += 1;
            }

            for i in 0..self.elms.len() {
                let mut st = std::mem::take(&mut self.st);
                self.elms[i].step_finished(&mut st);
                self.st = st;
            }
            self.run_firmware();
            if !delay_wire_processing {
                self.calc_wire_currents();
            }
            self.scopes_time_step();

            self.st
                .last_node_voltages
                .copy_from_slice(&self.st.node_voltages);

            if !self.sim_running || out_of_time() {
                break;
            }
            let _ = time_step_count_at_frame_start;
        }

        if delay_wire_processing {
            self.calc_wire_currents();
        }
    }

    /// Run every board's firmware over the step just taken: last, once every
    /// element has taken the step in, and with the pin device of every other
    /// element within reach ([`crate::pin_device`]). A board placed anywhere
    /// in the list sees the same step, and every part hears it a step later.
    fn run_firmware(&mut self) {
        for i in 0..self.elms.len() {
            if !self.elms[i].runs_firmware() {
                continue;
            }
            let (before, rest) = self.elms.split_at_mut(i);
            let Some((board, after)) = rest.split_first_mut() else {
                continue;
            };
            let mut devices: Vec<&mut dyn crate::pin_device::PinDevice> = before
                .iter_mut()
                .chain(after.iter_mut())
                .filter_map(|e| e.pin_device())
                .collect();
            let mut st = std::mem::take(&mut self.st);
            board.run_firmware(&mut st, &mut devices);
            self.st = st;
        }
    }

    fn can_delay_wire_processing(&self) -> bool {
        for s in &self.scopes {
            if s.viewing_wire(&self.elms) {
                return false;
            }
        }
        for e in &self.elms {
            if is_a(e.kind(), ElmKind::Scope) && e.scope_viewing_wire() {
                return false;
            }
        }
        true
    }

    fn scopes_time_step(&mut self) {
        let t = self.st.t;
        let max_ts = self.st.max_time_step;

        // Docked scopes: `scopes` and `elms` are disjoint fields, so reading
        // elements while mutating a scope is fine.
        for s in self.scopes.iter_mut() {
            s.time_step(&self.elms, t, max_ts);
            // Port of the 2D half of `Scope.timeStep`, which sampled the first
            // two plots into the X-Y trace after the plots themselves. In 2D
            // mode the first two visible plots are the first two plots (see
            // `Scope::visible_plots`), so indexing `plots` directly is what the
            // original's `plots = visiblePlots` left it doing.
            if s.plot_2d && s.plots.len() >= 2 {
                let x = s.plots[0].last_value;
                let y = s.plots[1].last_value;
                s.xy_push(x, y);
            }
        }

        // Undocked scopes are elements, so they cannot read their targets while
        // being mutated. Sample first, then hand the values over.
        let scope_idxs: Vec<usize> = (0..self.elms.len())
            .filter(|&i| is_a(self.elms[i].kind(), ElmKind::Scope))
            .collect();
        if scope_idxs.is_empty() {
            return;
        }
        let mut samples: Vec<(usize, Vec<f64>)> = Vec::with_capacity(scope_idxs.len());
        for &i in &scope_idxs {
            let targets = self.elms[i].scope_plot_targets();
            let vals: Vec<f64> = targets
                .iter()
                .map(|&(e, k)| {
                    self.elms
                        .get(e)
                        .map(|el| el.get_scope_value(k))
                        .unwrap_or(0.0)
                })
                .collect();
            samples.push((i, vals));
        }
        for (i, vals) in samples {
            self.elms[i].scope_apply_samples(&vals, t, max_ts);
        }
    }

    /// Port of `applySolvedRightSide`.
    fn apply_solved_right_side(&mut self) {
        let full = self.st.matrix_full_size;
        let node_count = self.st.node_list.len();
        let mut converged = self.st.converged;
        let mut voltages = std::mem::take(&mut self.st.node_voltages);

        for (j, ri) in self.st.row_info.iter().enumerate().take(full) {
            let res = if ri.typ == ROW_CONST {
                ri.value
            } else {
                let mc = ri.map_col;
                if mc < 0 {
                    continue;
                }
                self.st.right_side[mc as usize]
            };
            if res.is_nan() {
                converged = false;
                break;
            }
            if j < node_count - 1 {
                voltages[j] = res;
            } else {
                let ji = j - (node_count - 1);
                if ji < self.st.voltage_sources.len() {
                    if ji < self.st.voltage_source_currents.len() {
                        self.st.voltage_source_currents[ji] = res;
                    }
                    let elm = self.st.voltage_sources[ji];
                    self.elms[elm].set_current(ji as i32, res);
                }
            }
        }

        self.st.converged = converged;
        self.st.node_voltages = voltages;
        let nv = self.st.node_voltages.clone();
        self.set_node_voltages_from(&nv);
    }

    /// Port of `setNodeVoltages`.
    ///
    /// The original walked the node link lists; walking each element's posts is
    /// equivalent and avoids cloning the (possibly large) link lists every
    /// timestep.
    fn set_node_voltages_from(&mut self, nv: &[f64]) {
        let node_count = self.st.node_list.len();
        for i in 0..self.elms.len() {
            let total = self.elms[i].post_count() + self.elms[i].internal_node_count();
            let mut writes: Vec<(usize, f64)> = Vec::with_capacity(total);
            for p in 0..total {
                let n = self.elms[i].get_node(p);
                let v = if n <= 0 || n as usize >= node_count {
                    0.0
                } else {
                    let idx = n as usize - 1;
                    if idx < nv.len() {
                        nv[idx]
                    } else {
                        0.0
                    }
                };
                writes.push((p, v));
            }
            let mut st = std::mem::take(&mut self.st);
            for (p, v) in writes {
                self.elms[i].set_node_voltage(p, v, &mut st);
            }
            self.st = st;
        }
    }

    /// Public entry point for the same operation, used by `reset`.
    pub fn set_node_voltages(&mut self) {
        let nv = self.st.node_voltages.clone();
        self.set_node_voltages_from(&nv);
    }

    /// Port of `calcWireCurrents`.
    pub fn calc_wire_currents(&mut self) {
        for i in 0..self.wire_info_list.len() {
            let (wire, post, neighbors) = {
                let wi = &self.wire_info_list[i];
                (wi.wire, wi.post, wi.neighbors.clone())
            };
            let p = self.elms[wire].post(post);
            let mut cur = 0.0;
            for &ce in &neighbors {
                let n = self.elms[ce].node_at_point(p.x, p.y);
                cur += self.elms[ce].get_current_into_node(n);
            }
            let val = if post == 0 { cur } else { -cur };
            self.elms[wire].set_current(-1, val);
        }
    }

    /// Port of `resetAction` (the Reset button).
    pub fn reset_action(&mut self) {
        self.analyze_flag = true;
        if self.st.t == 0.0 {
            self.sim_running = true;
        }
        self.st.t = 0.0;
        self.st.time_step_accum = 0.0;
        self.st.time_step_count = 0;
        for i in 0..self.elms.len() {
            self.elms[i].reset();
        }
        for s in self.scopes.iter_mut() {
            s.reset_graph_full(self.st.t);
        }
        self.need_analyze();
    }

    /// Port of `CirSim.combineAll`: merge every docked scope's visible plots
    /// into the first scope. No-op when fewer than two scopes exist.
    pub fn combine_all_scopes(&mut self) {
        if self.scopes.len() < 2 {
            return;
        }
        let t = self.st.t;
        let printable = self.st.white_background;
        for i in (0..self.scopes.len() - 1).rev() {
            let (left, right) = self.scopes.split_at_mut(i + 1);
            left[i].combine(&mut right[0], t, printable);
        }
        self.scopes.truncate(1);
        self.scopes[0].position = 0;
        self.scopes[0].selected = false;
    }

    /// Port of `CirSim.separateAll`: split every docked scope's visible plots
    /// into separate scopes, re-pairing adjacent `(VAL_VOLTAGE, VAL_CURRENT)`
    /// plots for the same element.
    pub fn separate_all_scopes(&mut self) {
        if self.scopes.is_empty() {
            return;
        }
        let t = self.st.t;
        let printable = self.st.white_background;
        let mut next = Vec::new();
        for scope in &self.scopes {
            for mut separated in scope.separate(&self.elms, t, printable) {
                separated.position = next.len() as i32;
                next.push(separated);
            }
        }
        self.scopes = next;
    }
}

/// The `FindPathInfo` search modes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FindKind {
    Induct,
    Voltage,
    Short,
    CapV,
}

/// Port of `CirSim.FindPathInfo.findPath`.
///
/// Depth-first search for a path from `n1` back to `dest` through elements that
/// qualify for the given mode.
pub fn find_path(
    elms: &[Box<dyn Elm>],
    kind: FindKind,
    first_elm: ElmRef,
    dest: NodeRef,
    n1: NodeRef,
) -> bool {
    // Size the visited array from the highest node index any element refers to.
    let mut max_node = 1usize;
    for e in elms.iter() {
        for k in 0..e.connection_node_count() {
            let n = e.connection_node(k);
            if n >= 0 {
                max_node = max_node.max(n as usize + 1);
            }
        }
    }
    let mut visited = vec![false; max_node];
    find_path_rec(elms, kind, first_elm, dest, n1, &mut visited)
}

fn find_path_rec(
    elms: &[Box<dyn Elm>],
    kind: FindKind,
    first_elm: ElmRef,
    dest: NodeRef,
    n1: NodeRef,
    visited: &mut Vec<bool>,
) -> bool {
    if n1 == dest {
        return true;
    }
    let idx = n1 as usize;
    if idx >= visited.len() {
        visited.resize(idx + 1, false);
    }
    if visited[idx] {
        return false;
    }
    visited[idx] = true;

    let first_current = elms[first_elm].get_current();

    for (i, ce) in elms.iter().enumerate() {
        if i == first_elm {
            continue;
        }
        let ek = ce.kind();
        match kind {
            FindKind::Induct => {
                if is_a(ek, ElmKind::CurrentElm) {
                    continue;
                }
            }
            FindKind::Voltage => {
                if !(ce.is_wire() || is_a(ek, ElmKind::VoltageElm) || is_a(ek, ElmKind::Ground)) {
                    continue;
                }
            }
            FindKind::Short => {
                if !ce.is_wire() {
                    continue;
                }
            }
            FindKind::CapV => {
                if !(ce.is_wire()
                    || is_a(ek, ElmKind::CapacitorElm)
                    || is_a(ek, ElmKind::VoltageElm))
                {
                    continue;
                }
            }
        }

        let ccount = ce.connection_node_count();
        if n1 == 0 {
            for j in 0..ccount {
                if ce.has_ground_connection(j)
                    && find_path_rec(elms, kind, first_elm, dest, ce.connection_node(j), visited)
                {
                    return true;
                }
            }
        }

        let mut j = 0usize;
        while j < ccount {
            if ce.connection_node(j) == n1 {
                break;
            }
            j += 1;
        }
        if j == ccount {
            continue;
        }
        if ce.has_ground_connection(j) && find_path_rec(elms, kind, first_elm, dest, 0, visited) {
            return true;
        }
        if kind == FindKind::Induct && is_a(ek, ElmKind::Inductor) {
            let mut c = ce.get_current();
            if j == 0 {
                c = -c;
            }
            if (c - first_current).abs() > 1e-10 {
                continue;
            }
        }
        for k in 0..ccount {
            if j == k {
                continue;
            }
            if ce.connection(j, k)
                && find_path_rec(elms, kind, first_elm, dest, ce.connection_node(k), visited)
            {
                return true;
            }
        }
    }
    false
}

/// Wire elements carry a scratch flag used by the wire-current pass. It is
/// exposed through the trait so [`Simulator::calc_wire_info`] does not need to
/// downcast.
pub fn wire_has_info(e: &dyn Elm) -> bool {
    e.wire_info_gathered()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_info_defaults_are_normal() {
        let r = RowInfo::default();
        assert_eq!(r.typ, ROW_NORMAL);
        assert!(!r.drop_row);
    }

    #[test]
    fn stamping_ignores_ground_and_nonpositive_indices() {
        let mut st = State {
            matrix: Matrix::new(2),
            matrix_size: 2,
            right_side: vec![0.0; 2],
            ..State::default()
        };
        st.stamp_matrix(0, 1, 5.0);
        st.stamp_matrix(1, 0, 5.0);
        assert_eq!(st.matrix.as_flat(), &[0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn stamp_resistor_is_symmetric() {
        let mut st = State {
            matrix: Matrix::new(2),
            matrix_size: 2,
            right_side: vec![0.0; 2],
            ..State::default()
        };
        st.stamp_resistor(1, 2, 1000.0);
        let g = 1e-3;
        assert!((st.matrix[(0, 0)] - g).abs() < 1e-12);
        assert!((st.matrix[(1, 1)] - g).abs() < 1e-12);
        assert!((st.matrix[(0, 1)] + g).abs() < 1e-12);
    }

    #[test]
    fn speed_bar_is_stable_across_a_save_load_round_trip() {
        // `dumpCircuit` writes `iterCount()` and `readOptions` turns it back
        // into `speedBar`, so a save/load cycle must reach a fixed point or
        // every file would drift on each load. It is *not* the identity: the
        // original's `readOptions` adds 61.5 where `getIterCount` subtracts
        // 61, a deliberate half-step that keeps the scrollbar from sticking.
        let mut st = State {
            speed_bar: 73.0,
            ..State::default()
        };
        let it1 = st.iter_count();
        st.set_speed_from_iter_count(it1);
        st.speed_bar = st.speed_bar.trunc();
        let it2 = st.iter_count();
        st.set_speed_from_iter_count(it2);
        st.speed_bar = st.speed_bar.trunc();
        let it3 = st.iter_count();
        assert!((it2 - it3).abs() < 1e-9, "{it2} vs {it3}");
    }

    #[test]
    fn the_current_multiplier_carries_the_frame_time() {
        // `CirSim.paint`: currentMult = 1.7 * inc(ms) * exp(currentBar/3.5 - 14.2).
        // At the default scrollbar position (50, the value `$` lines carry) a
        // 16 ms frame — 60 Hz — gives 29.6343, i.e. dots that advance by
        // current*30 per frame rather than by the bare current.
        let mut st = State {
            current_bar: 50.0,
            ..State::default()
        };
        // The first frame has no predecessor, so the original leaves the
        // multiplier alone (`lastTime != 0`).
        st.update_display_multipliers(true, 16.0);
        assert_eq!(st.current_mult, 1.0);
        st.update_display_multipliers(true, 16.0);
        let want = 1.7 * 16.0 * (50.0f64 / 3.5 - 14.2).exp();
        assert!(
            (st.current_mult - want).abs() < 1e-9,
            "{} vs {want}",
            st.current_mult
        );
        // The frame time is a whole number of milliseconds, as Java's
        // `(int)(sysTime - lastTime)` was: 8.7 ms advances the phase by 8.
        st.update_display_multipliers(true, 8.7);
        let want8 = 1.7 * 8.0 * (50.0f64 / 3.5 - 14.2).exp();
        assert!(
            (st.current_mult - want8).abs() < 1e-9,
            "{} vs {want8}",
            st.current_mult
        );
    }

    #[test]
    fn the_current_multiplier_slides_with_the_scrollbar_and_flips_with_the_convention() {
        let mut st = State {
            current_bar: 50.0,
            ..State::default()
        };
        st.update_display_multipliers(true, 16.0);
        st.update_display_multipliers(true, 16.0);
        let at_50 = st.current_mult;
        // The scrollbar is exponential: ten more notches multiply by e^(10/3.5).
        st.current_bar = 60.0;
        st.update_display_multipliers(true, 16.0);
        let ratio = st.current_mult / at_50;
        let want = (10.0f64 / 3.5).exp();
        assert!((ratio - want).abs() < 1e-9, "{ratio} vs {want}");
        // Electron flow runs the dots the other way.
        st.conventional_current = false;
        st.update_display_multipliers(true, 16.0);
        assert!(st.current_mult < 0.0, "{}", st.current_mult);
    }

    #[test]
    fn a_stopped_simulation_keeps_the_current_multiplier_but_refreshes_the_power_one() {
        let mut st = State {
            current_bar: 50.0,
            ..State::default()
        };
        st.update_display_multipliers(true, 16.0);
        st.update_display_multipliers(true, 16.0);
        let running = st.current_mult;
        assert!(running > 1.0);
        st.update_display_multipliers(false, 500.0);
        assert_eq!(
            st.current_mult, running,
            "stopped frames must not move the dots"
        );
        // `powerMult = exp(powerBar/4.762 - 7)` is set whether or not the
        // simulation runs; at the default 50 that is 33.1085.
        assert!(
            (st.power_mult - 33.10849858297856).abs() < 1e-9,
            "{}",
            st.power_mult
        );
        st.power_bar = 100.0;
        st.update_display_multipliers(false, 500.0);
        assert!(st.power_mult > 1e6, "{}", st.power_mult);
    }

    #[test]
    fn the_dot_phase_advances_by_the_current_times_the_multiplier() {
        // `CircuitElm.updateDotCount`: every drawn frame adds `cur * currentMult`.
        // A 2.257 mA current at 60 Hz with the default scrollbar therefore moves
        // the dots 0.067 units per frame — about four units a second, which is
        // what makes the LRC circuit's dots visibly travel.
        let mut st = State {
            current_bar: 50.0,
            ..State::default()
        };
        st.update_display_multipliers(true, 16.0);
        st.update_display_multipliers(true, 16.0);
        let settings = st.draw_settings(true);
        let cur = 0.002257;
        let once = crate::elm::dot_count_add(cur, 0.0, &settings);
        let want = cur * 1.7 * 16.0 * (50.0f64 / 3.5 - 14.2).exp();
        assert!((once - want).abs() < 1e-12, "{once} vs {want}");
        assert!(
            once > 0.05,
            "the phase must be visible per frame, got {once}"
        );
    }
}
