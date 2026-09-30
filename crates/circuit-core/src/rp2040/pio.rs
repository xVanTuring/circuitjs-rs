// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040's programmable I/O blocks (datasheet §3; pico-sdk
//! `hardware/regs/pio.h`): two blocks of four state machines sharing 32
//! instructions, eight IRQ flags and the pins. arduino-pico's `Servo` and
//! `tone`, and Adafruit NeoPixel on the RP2040, are PIO programs.
//!
//! All nine instructions are implemented with their side-set, delay,
//! wrapping, autopush/autopull, FIFO joining, `STATUS`, `EXEC` forms and
//! stalls. Each state machine counts ticks of its own divided clock: tick k
//! falls on `clk_sys` cycle `base + ⌊k × div / 256⌋` (`div` is `CLKDIV.INT ×
//! 256 + FRAC`), and every pin change is reported with the cycle it happens
//! on, so a servo reading the pin trace sees the exact pulse width.
//!
//! The blocks are brought up to date lazily ([`Pio::run_to`]): whenever the
//! processor touches them, the pins or anything they read, and at the end
//! of every run of the chip. Three shortcuts keep that cheap without
//! changing what happens:
//!
//! * A state machine stalled on something only the processor can change (an
//!   empty TX FIFO, a full RX FIFO), or on pins or IRQ flags while no other
//!   state machine of its block is running, is parked until that changes;
//!   its clock keeps its phase.
//! * Delay cycles are taken in one step.
//! * A counting loop — a backward `JMP X--`/`JMP Y--` taken twice with
//!   nothing between but instructions that only move data between X, Y, ISR
//!   and OSR, and the whole state machine unchanged but the counter one
//!   lower — is jumped ahead by whole iterations, stopping short of where
//!   the counter could meet the other scratch register or reach zero. The
//!   servo and tone programs spend nearly all their time in such loops.
//!
//! Model choices:
//!
//! * State machines of one block run in time order, one tick at a time, so
//!   IRQ flags and pins they share are exchanged at the right tick; the two
//!   blocks do not interact.
//! * Inputs (`IN PINS`, `WAIT`, `JMP PIN`, `MOV x, PINS`) read the pins as
//!   they are when the block is brought up to date; the circuit only changes
//!   them at timestep boundaries, and the board brings the blocks up to date
//!   before it does.
//! * `OUT_STICKY`, `INLINE_OUT_EN` and `OUT_EN_SEL` are stored but not
//!   applied; DMA requests are not modelled (the libraries above feed the
//!   FIFO from the processor).

use std::collections::VecDeque;

pub const PIO0_BASE: u32 = 0x5020_0000;
pub const PIO1_BASE: u32 = 0x5030_0000;
const FIFO_DEPTH: usize = 4;

/// Why an instruction did not complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stall {
    /// Waiting for the processor: an empty TX FIFO or a full RX FIFO.
    Fifo,
    /// Waiting on pins or IRQ flags.
    Signal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Next,
    Jumped,
    Stalled(Stall),
}

/// What one iteration of a counting loop left behind, for comparison with
/// the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Probe {
    pc: u8,
    x: u32,
    y: u32,
    isr: u32,
    osr: u32,
    isr_count: u8,
    osr_count: u8,
    delay: u32,
    tx: usize,
    rx: usize,
    pins: (u32, u32),
    irq: u8,
    tick: u64,
}

#[derive(Clone, Debug)]
struct Sm {
    clkdiv: u32,
    execctrl: u32,
    shiftctrl: u32,
    pinctrl: u32,
    pc: u8,
    x: u32,
    y: u32,
    isr: u32,
    osr: u32,
    isr_count: u8,
    /// Bits shifted out of the OSR since it was filled (32 is empty).
    osr_count: u8,
    tx: VecDeque<u32>,
    rx: VecDeque<u32>,
    /// Delay ticks still to wait before the next instruction.
    delay: u32,
    /// An instruction to run instead of the one at the PC (`SM_INSTR`,
    /// `OUT EXEC`, `MOV EXEC`), and whether it came from outside.
    exec: Option<u16>,
    /// The current instruction stalled; its side-set has been applied.
    stalled: Option<Stall>,
    /// The ISR still has to be pushed (autopush into a full RX FIFO).
    push_pending: bool,
    /// Parked: skip ticks until something the stall waits for changes.
    parked: bool,
    /// Tick grid: tick k is at `base + k × div / 256`; `done` ticks are past.
    base: u64,
    done: u64,
    probe: Option<Probe>,
    /// An instruction that is not a pure data move ran since the probe.
    impure: bool,
}

impl Default for Sm {
    fn default() -> Self {
        Sm {
            clkdiv: 0x0001_0000,
            execctrl: 0x0001_F000,
            shiftctrl: 0x000C_0000,
            pinctrl: 0x1400_0000,
            pc: 0,
            x: 0,
            y: 0,
            isr: 0,
            osr: 0,
            isr_count: 0,
            osr_count: 32,
            tx: VecDeque::new(),
            rx: VecDeque::new(),
            delay: 0,
            exec: None,
            stalled: None,
            push_pending: false,
            parked: false,
            base: 0,
            done: 0,
            probe: None,
            impure: false,
        }
    }
}

impl Sm {
    fn div(&self) -> u64 {
        let int = u64::from(self.clkdiv >> 16);
        let int = if int == 0 { 65_536 } else { int };
        int * 256 + u64::from(self.clkdiv >> 8 & 0xFF)
    }

    fn cycle_of(&self, k: u64) -> u64 {
        self.base + k * self.div() / 256
    }

    /// Ticks that have happened by `cycle` (tick 0 is at `base`).
    fn ticks_at(&self, cycle: u64) -> u64 {
        if cycle < self.base {
            return 0;
        }
        ((cycle - self.base + 1) * 256 - 1) / self.div() + 1
    }

    fn tx_depth(&self) -> usize {
        if self.shiftctrl & 1 << 30 != 0 {
            2 * FIFO_DEPTH
        } else if self.shiftctrl & 1 << 31 != 0 {
            0
        } else {
            FIFO_DEPTH
        }
    }

    fn rx_depth(&self) -> usize {
        if self.shiftctrl & 1 << 31 != 0 {
            2 * FIFO_DEPTH
        } else if self.shiftctrl & 1 << 30 != 0 {
            0
        } else {
            FIFO_DEPTH
        }
    }

    fn pull_thresh(&self) -> u8 {
        let t = (self.shiftctrl >> 25 & 31) as u8;
        if t == 0 {
            32
        } else {
            t
        }
    }

    fn push_thresh(&self) -> u8 {
        let t = (self.shiftctrl >> 20 & 31) as u8;
        if t == 0 {
            32
        } else {
            t
        }
    }

    fn autopull(&self) -> bool {
        self.shiftctrl & 1 << 17 != 0
    }

    fn autopush(&self) -> bool {
        self.shiftctrl & 1 << 16 != 0
    }

    fn wrap_top(&self) -> u8 {
        (self.execctrl >> 12 & 31) as u8
    }

    fn wrap_bottom(&self) -> u8 {
        (self.execctrl >> 7 & 31) as u8
    }

    /// SM_RESTART: clear the internal state, keep the PC, X, Y and the
    /// shift registers' contents (datasheet §3.7, `CTRL.SM_RESTART`).
    fn restart(&mut self) {
        self.isr_count = 0;
        self.osr_count = 32;
        self.delay = 0;
        self.exec = None;
        self.stalled = None;
        self.push_pending = false;
        self.probe = None;
    }

    fn probe(&self, pins: (u32, u32), irq: u8) -> Probe {
        Probe {
            pc: self.pc,
            x: self.x,
            y: self.y,
            isr: self.isr,
            osr: self.osr,
            isr_count: self.isr_count,
            osr_count: self.osr_count,
            delay: self.delay,
            tx: self.tx.len(),
            rx: self.rx.len(),
            pins,
            irq,
            tick: self.done,
        }
    }
}

/// One PIO block.
#[derive(Clone, Debug, Default)]
pub struct Pio {
    instr: [u16; 32],
    sm: [Sm; 4],
    enabled: u8,
    irq: u8,
    fdebug: u32,
    input_sync_bypass: u32,
    inte: [u32; 2],
    intf: [u32; 2],
    /// The block's pin outputs and directions (all 32 bits), shared by its
    /// state machines.
    pub pins_out: u32,
    pub pins_dir: u32,
    /// Pin output changes: (cycle, outputs, directions) after each change.
    changes: Vec<(u64, u32, u32)>,
    /// The inputs as the pads present them, bit n for GPIOn.
    inputs: u32,
    /// The cycle the block is up to date to.
    now: u64,
    /// Instructions executed (for measurements).
    pub executed: u64,
}

fn bit_reverse(v: u32) -> u32 {
    v.reverse_bits()
}

fn mask(n: u32) -> u32 {
    if n >= 32 {
        u32::MAX
    } else {
        (1 << n) - 1
    }
}

impl Pio {
    /// Whether any state machine is enabled.
    pub fn active(&self) -> bool {
        self.enabled != 0
    }

    /// Output changes since the last call.
    pub fn take_changes(&mut self) -> Vec<(u64, u32, u32)> {
        std::mem::take(&mut self.changes)
    }

    /// The pads' inputs changed (between runs): wake every state machine
    /// that waits on something outside the processor.
    pub fn set_inputs(&mut self, inputs: u32, now: u64) {
        if inputs != self.inputs {
            self.now = self.now.max(now);
            self.inputs = inputs;
            self.unpark(|s| s == Stall::Signal);
        }
    }

    /// Let parked state machines whose stall `which` matches run again from
    /// their first tick after `self.now` (their clock kept its phase).
    fn unpark(&mut self, which: impl Fn(Stall) -> bool) {
        let now = self.now;
        for sm in &mut self.sm {
            if sm.parked && sm.stalled.map_or(true, &which) {
                sm.parked = false;
                sm.done = sm.done.max(sm.ticks_at(now));
            }
        }
    }

    /// Bring every enabled state machine up to cycle `target`.
    pub fn run_to(&mut self, target: u64) {
        if self.enabled == 0 {
            return;
        }
        loop {
            // The state machine whose next tick comes first.
            let mut best: Option<(u64, usize)> = None;
            for s in 0..4 {
                let sm = &self.sm[s];
                if self.enabled >> s & 1 == 0 || sm.parked {
                    continue;
                }
                let t = sm.cycle_of(sm.done);
                if t <= target && best.map_or(true, |(bt, _)| t < bt) {
                    best = Some((t, s));
                }
            }
            let Some((t, s)) = best else {
                break;
            };
            self.now = t;
            self.tick(s, t, target);
        }
        self.now = self.now.max(target);
    }

    /// The next cycle a state machine could raise an interrupt the
    /// processor has enabled, when any could.
    pub fn next_event(&self) -> Option<u64> {
        if self.inte[0] | self.inte[1] == 0 {
            return None;
        }
        (0..4)
            .filter(|&s| self.enabled >> s & 1 != 0 && !self.sm[s].parked)
            .map(|s| self.sm[s].cycle_of(self.sm[s].done))
            .min()
    }

    fn set_pins(&mut self, t: u64, out: u32, dir: u32) {
        if out != self.pins_out || dir != self.pins_dir {
            self.pins_out = out;
            self.pins_dir = dir;
            self.changes.push((t, out, dir));
            // Another state machine may wait on these pins.
            self.unpark(|s| s == Stall::Signal);
        }
    }

    /// Write `count` bits of `value` to the pins (or their directions) from
    /// `base` upwards, wrapping at 32.
    fn write_pins(&mut self, t: u64, base: u32, count: u32, value: u32, dirs: bool) {
        let mut out = self.pins_out;
        let mut dir = self.pins_dir;
        for i in 0..count.min(32) {
            let pin = (base + i) % 32;
            let b = value >> i & 1 != 0;
            let reg = if dirs { &mut dir } else { &mut out };
            if b {
                *reg |= 1 << pin;
            } else {
                *reg &= !(1 << pin);
            }
        }
        self.set_pins(t, out, dir);
    }

    /// The pins' levels as the state machines see them: what the pads
    /// presented at the last catch-up, except where this block drives a pin
    /// itself, which reads back at once.
    fn levels(&self) -> u32 {
        (self.inputs & !self.pins_dir) | (self.pins_out & self.pins_dir)
    }

    /// The pins as `IN`, `MOV x, PINS` read them: rotated so `IN_BASE` is bit 0.
    fn in_pins(&self, s: usize) -> u32 {
        let base = self.sm[s].pinctrl >> 15 & 31;
        self.levels().rotate_right(base)
    }

    fn set_irq(&mut self, flag: u8, on: bool) {
        let before = self.irq;
        if on {
            self.irq |= 1 << flag;
        } else {
            self.irq &= !(1 << flag);
        }
        if self.irq != before {
            self.unpark(|s| s == Stall::Signal);
        }
    }

    /// The flag an IRQ or WAIT IRQ index names for state machine `s`.
    fn irq_index(s: usize, idx: u32) -> u8 {
        if idx & 0x10 != 0 {
            ((idx & 4) | ((idx + s as u32) & 3)) as u8
        } else {
            (idx & 7) as u8
        }
    }

    /// One tick of state machine `s`, at cycle `t`.
    fn tick(&mut self, s: usize, t: u64, target: u64) {
        let sm = &mut self.sm[s];
        if sm.delay > 0 {
            // The whole delay at once, within the target.
            let target_tick = sm.ticks_at(target);
            let n = u64::from(sm.delay)
                .min(target_tick.saturating_sub(sm.done))
                .max(1);
            sm.delay -= n as u32;
            sm.done += n;
            return;
        }
        sm.done += 1;
        if sm.push_pending {
            if sm.rx.len() < sm.rx_depth() {
                let v = sm.isr;
                sm.rx.push_back(v);
                sm.isr = 0;
                sm.isr_count = 0;
                sm.push_pending = false;
                sm.stalled = None;
            } else {
                sm.stalled = Some(Stall::Fifo);
                self.park_if_alone(s);
            }
            return;
        }
        let (instr, external) = match sm.exec.take() {
            Some(i) => (i, true),
            None => (self.instr[sm.pc as usize], false),
        };
        let first = sm.stalled.is_none();
        let delay_side = (instr >> 8 & 31) as u32;
        let side_count = sm.pinctrl >> 29;
        let side_en = sm.execctrl & 1 << 30 != 0;
        // Side-set happens when the instruction starts, stalled or not.
        if first && side_count > 0 {
            let side_bits = side_count - side_en as u32;
            let apply = !side_en || delay_side >> 4 & 1 != 0;
            if apply && side_bits > 0 {
                let value = delay_side >> (5 - side_count) & mask(side_bits);
                let base = sm.pinctrl >> 10 & 31;
                let dirs = sm.execctrl & 1 << 29 != 0;
                self.write_pins(t, base, side_bits, value, dirs);
            }
        }
        self.executed += 1;
        let outcome = self.execute(s, instr, t);
        let sm = &mut self.sm[s];
        match outcome {
            Outcome::Stalled(why) => {
                sm.stalled = Some(why);
                // An executed instruction is retried as such; one from the
                // program memory is retried at the unchanged PC.
                if external {
                    sm.exec = Some(instr);
                }
                // Parked when nothing but the processor (or, alone, nothing
                // at all) can release it.
                self.park_if_alone(s);
            }
            Outcome::Next | Outcome::Jumped => {
                let sm = &mut self.sm[s];
                sm.stalled = None;
                let delay_bits = 5 - side_count;
                sm.delay = delay_side & mask(delay_bits);
                if outcome == Outcome::Next && !external {
                    sm.pc = if sm.pc == sm.wrap_top() {
                        sm.wrap_bottom()
                    } else {
                        (sm.pc + 1) & 31
                    };
                }
                if outcome == Outcome::Jumped {
                    self.loop_check(s, instr, target);
                }
            }
        }
    }

    /// Park a stalled state machine when nothing inside the block can
    /// release it before the processor or the pins change.
    fn park_if_alone(&mut self, s: usize) {
        let others_running =
            (0..4).any(|o| o != s && self.enabled >> o & 1 != 0 && !self.sm[o].parked);
        let sm = &mut self.sm[s];
        match sm.stalled {
            Some(Stall::Fifo) => sm.parked = true,
            Some(Stall::Signal) if !others_running => sm.parked = true,
            _ => {}
        }
    }

    /// After a taken jump: recognise a counting loop and skip whole
    /// iterations of it.
    fn loop_check(&mut self, s: usize, instr: u16, target: u64) {
        let cond = instr >> 5 & 7;
        let pins = (self.pins_out, self.pins_dir);
        let irq = self.irq;
        let sm = &mut self.sm[s];
        if cond != 2 && cond != 4 {
            return;
        }
        let now = sm.probe(pins, irq);
        let prev = sm.probe.replace(now);
        let impure = std::mem::take(&mut sm.impure);
        let Some(prev) = prev else {
            return;
        };
        if impure || prev.pc != now.pc {
            return;
        }
        let (counter, other, prev_counter, same_other) = if cond == 2 {
            (now.x, now.y, prev.x, prev.y == now.y)
        } else {
            (now.y, now.x, prev.y, prev.x == now.x)
        };
        let rest_same = Probe {
            x: 0,
            y: 0,
            tick: 0,
            ..now
        } == Probe {
            x: 0,
            y: 0,
            tick: 0,
            ..prev
        };
        if !rest_same || !same_other || prev_counter.wrapping_sub(1) != counter {
            return;
        }
        let period = now.tick - prev.tick;
        if period == 0 {
            return;
        }
        // The skipped iterations see the counter at `counter`, then one less
        // each time. Stop two short of zero, and two short of meeting the
        // other register from above (the loop's branches may change there);
        // at the meeting point itself, skip nothing.
        let mut n = counter.saturating_sub(2);
        if counter == other {
            return;
        }
        if counter > other {
            n = n.min((counter - other).saturating_sub(2));
        }
        let target_tick = sm.ticks_at(target);
        let by_time = target_tick.saturating_sub(sm.done) / period;
        let n = u64::from(n).min(by_time);
        if n == 0 {
            return;
        }
        let n32 = n as u32;
        if cond == 2 {
            sm.x -= n32;
        } else {
            sm.y -= n32;
        }
        sm.done += n * period;
        sm.probe = None;
    }

    /// Execute `instr` for state machine `s` at cycle `t`.
    fn execute(&mut self, s: usize, instr: u16, t: u64) -> Outcome {
        let op = instr >> 13;
        let arg = u32::from(instr & 0xFF);
        let levels = self.levels();
        match op {
            0 => {
                // JMP
                let cond = arg >> 5 & 7;
                let sm = &mut self.sm[s];
                let go = match cond {
                    0 => true,
                    1 => sm.x == 0,
                    2 => {
                        let go = sm.x != 0;
                        sm.x = sm.x.wrapping_sub(1);
                        go
                    }
                    3 => sm.y == 0,
                    4 => {
                        let go = sm.y != 0;
                        sm.y = sm.y.wrapping_sub(1);
                        go
                    }
                    5 => sm.x != sm.y,
                    6 => {
                        sm.impure = true;
                        let pin = sm.execctrl >> 24 & 31;
                        levels >> pin & 1 != 0
                    }
                    _ => sm.osr_count < sm.pull_thresh(),
                };
                if go {
                    self.sm[s].pc = (arg & 31) as u8;
                    Outcome::Jumped
                } else {
                    Outcome::Next
                }
            }
            1 => {
                // WAIT
                self.sm[s].impure = true;
                let polarity = arg >> 7 & 1 != 0;
                let idx = arg & 31;
                match arg >> 5 & 3 {
                    0 => {
                        if (levels >> idx & 1 != 0) == polarity {
                            Outcome::Next
                        } else {
                            Outcome::Stalled(Stall::Signal)
                        }
                    }
                    1 => {
                        let pin = ((self.sm[s].pinctrl >> 15 & 31) + idx) % 32;
                        if (levels >> pin & 1 != 0) == polarity {
                            Outcome::Next
                        } else {
                            Outcome::Stalled(Stall::Signal)
                        }
                    }
                    2 => {
                        let flag = Self::irq_index(s, idx);
                        let set = self.irq >> flag & 1 != 0;
                        if set == polarity {
                            if polarity {
                                self.set_irq(flag, false);
                            }
                            Outcome::Next
                        } else {
                            Outcome::Stalled(Stall::Signal)
                        }
                    }
                    _ => Outcome::Next,
                }
            }
            2 => {
                // IN
                let n = if arg & 31 == 0 { 32 } else { arg & 31 };
                let data = match arg >> 5 & 7 {
                    0 => {
                        self.sm[s].impure = true;
                        self.in_pins(s)
                    }
                    1 => self.sm[s].x,
                    2 => self.sm[s].y,
                    6 => self.sm[s].isr,
                    7 => self.sm[s].osr,
                    _ => 0,
                } & mask(n);
                let sm = &mut self.sm[s];
                if sm.shiftctrl & 1 << 18 != 0 {
                    sm.isr = if n == 32 {
                        data
                    } else {
                        (sm.isr >> n) | (data << (32 - n))
                    };
                } else {
                    sm.isr = if n == 32 { data } else { (sm.isr << n) | data };
                }
                sm.isr_count = (u32::from(sm.isr_count) + n).min(32) as u8;
                if sm.autopush() && sm.isr_count >= sm.push_thresh() {
                    sm.impure = true;
                    if sm.rx.len() < sm.rx_depth() {
                        let v = sm.isr;
                        sm.rx.push_back(v);
                        sm.isr = 0;
                        sm.isr_count = 0;
                    } else {
                        // The IN completes; the push waits for room.
                        sm.push_pending = true;
                    }
                }
                Outcome::Next
            }
            3 => {
                // OUT
                let n = if arg & 31 == 0 { 32 } else { arg & 31 };
                let sm = &mut self.sm[s];
                if sm.autopull() && sm.osr_count >= sm.pull_thresh() {
                    sm.impure = true;
                    match sm.tx.pop_front() {
                        Some(v) => {
                            sm.osr = v;
                            sm.osr_count = 0;
                        }
                        None => {
                            self.fdebug |= 1 << (24 + s);
                            return Outcome::Stalled(Stall::Fifo);
                        }
                    }
                }
                let data = if sm.shiftctrl & 1 << 19 != 0 {
                    let d = sm.osr & mask(n);
                    sm.osr = if n == 32 { 0 } else { sm.osr >> n };
                    d
                } else {
                    let d = if n == 32 { sm.osr } else { sm.osr >> (32 - n) };
                    sm.osr = if n == 32 { 0 } else { sm.osr << n };
                    d
                };
                sm.osr_count = (u32::from(sm.osr_count) + n).min(32) as u8;
                let result = match arg >> 5 & 7 {
                    0 => {
                        sm.impure = true;
                        let base = sm.pinctrl & 31;
                        let count = sm.pinctrl >> 20 & 63;
                        self.write_pins(t, base, count, data, false);
                        Outcome::Next
                    }
                    1 => {
                        sm.x = data;
                        Outcome::Next
                    }
                    2 => {
                        sm.y = data;
                        Outcome::Next
                    }
                    4 => {
                        sm.impure = true;
                        let base = sm.pinctrl & 31;
                        let count = sm.pinctrl >> 20 & 63;
                        self.write_pins(t, base, count, data, true);
                        Outcome::Next
                    }
                    5 => {
                        sm.impure = true;
                        sm.pc = (data & 31) as u8;
                        Outcome::Jumped
                    }
                    6 => {
                        sm.isr = data;
                        sm.isr_count = n as u8;
                        Outcome::Next
                    }
                    7 => {
                        sm.impure = true;
                        sm.exec = Some(data as u16);
                        Outcome::Next
                    }
                    _ => Outcome::Next,
                };
                // Refill after the shift, when the threshold is reached and
                // there is data (this does not stall).
                let sm = &mut self.sm[s];
                if sm.autopull() && sm.osr_count >= sm.pull_thresh() {
                    if let Some(v) = sm.tx.pop_front() {
                        sm.osr = v;
                        sm.osr_count = 0;
                    }
                }
                result
            }
            4 => {
                self.sm[s].impure = true;
                let if_x = arg >> 6 & 1 != 0;
                let block = arg >> 5 & 1 != 0;
                let sm = &mut self.sm[s];
                if arg >> 7 & 1 == 0 {
                    // PUSH
                    if if_x && sm.isr_count < sm.push_thresh() {
                        return Outcome::Next;
                    }
                    if sm.rx.len() < sm.rx_depth() {
                        let v = sm.isr;
                        sm.rx.push_back(v);
                    } else if block {
                        self.fdebug |= 1 << s;
                        return Outcome::Stalled(Stall::Fifo);
                    }
                    sm.isr = 0;
                    sm.isr_count = 0;
                    Outcome::Next
                } else {
                    // PULL
                    if if_x && sm.osr_count < sm.pull_thresh() {
                        return Outcome::Next;
                    }
                    if sm.autopull() && sm.osr_count == 0 {
                        return Outcome::Next;
                    }
                    match sm.tx.pop_front() {
                        Some(v) => sm.osr = v,
                        None if block => {
                            self.fdebug |= 1 << (24 + s);
                            return Outcome::Stalled(Stall::Fifo);
                        }
                        None => sm.osr = sm.x,
                    }
                    sm.osr_count = 0;
                    Outcome::Next
                }
            }
            5 => {
                // MOV
                let src = match arg & 7 {
                    0 => {
                        self.sm[s].impure = true;
                        self.in_pins(s)
                    }
                    1 => self.sm[s].x,
                    2 => self.sm[s].y,
                    5 => {
                        self.sm[s].impure = true;
                        let sm = &self.sm[s];
                        let n = (sm.execctrl & 15) as usize;
                        let level = if sm.execctrl & 1 << 4 != 0 {
                            sm.rx.len()
                        } else {
                            sm.tx.len()
                        };
                        if level < n {
                            u32::MAX
                        } else {
                            0
                        }
                    }
                    6 => self.sm[s].isr,
                    7 => self.sm[s].osr,
                    _ => 0,
                };
                let v = match arg >> 3 & 3 {
                    1 => !src,
                    2 => bit_reverse(src),
                    _ => src,
                };
                let sm = &mut self.sm[s];
                match arg >> 5 & 7 {
                    0 => {
                        sm.impure = true;
                        let base = sm.pinctrl & 31;
                        let count = sm.pinctrl >> 20 & 63;
                        self.write_pins(t, base, count, v, false);
                        Outcome::Next
                    }
                    1 => {
                        sm.x = v;
                        Outcome::Next
                    }
                    2 => {
                        sm.y = v;
                        Outcome::Next
                    }
                    4 => {
                        sm.impure = true;
                        sm.exec = Some(v as u16);
                        Outcome::Next
                    }
                    5 => {
                        sm.impure = true;
                        sm.pc = (v & 31) as u8;
                        Outcome::Jumped
                    }
                    6 => {
                        sm.isr = v;
                        sm.isr_count = 0;
                        Outcome::Next
                    }
                    7 => {
                        sm.osr = v;
                        sm.osr_count = 0;
                        Outcome::Next
                    }
                    _ => Outcome::Next,
                }
            }
            6 => {
                // IRQ
                self.sm[s].impure = true;
                let clear = arg >> 6 & 1 != 0;
                let wait = arg >> 5 & 1 != 0;
                let flag = Self::irq_index(s, arg & 31);
                if clear {
                    self.set_irq(flag, false);
                    return Outcome::Next;
                }
                if self.sm[s].stalled.is_none() {
                    self.set_irq(flag, true);
                }
                if wait && self.irq >> flag & 1 != 0 {
                    return Outcome::Stalled(Stall::Signal);
                }
                Outcome::Next
            }
            _ => {
                // SET
                let data = arg & 31;
                let sm = &mut self.sm[s];
                match arg >> 5 & 7 {
                    0 => {
                        sm.impure = true;
                        let base = sm.pinctrl >> 5 & 31;
                        let count = sm.pinctrl >> 26 & 7;
                        self.write_pins(t, base, count, data, false);
                    }
                    1 => sm.x = data,
                    2 => sm.y = data,
                    4 => {
                        sm.impure = true;
                        let base = sm.pinctrl >> 5 & 31;
                        let count = sm.pinctrl >> 26 & 7;
                        self.write_pins(t, base, count, data, true);
                    }
                    _ => {}
                }
                Outcome::Next
            }
        }
    }

    fn intr(&self) -> u32 {
        let mut v = u32::from(self.irq & 0xF) << 8;
        for s in 0..4 {
            let sm = &self.sm[s];
            if !sm.rx.is_empty() {
                v |= 1 << s;
            }
            if sm.tx.len() < sm.tx_depth() {
                v |= 1 << (4 + s);
            }
        }
        v
    }

    /// PIOn_IRQ_0 and PIOn_IRQ_1.
    pub fn irq_lines(&self) -> [bool; 2] {
        let intr = self.intr();
        [
            (intr & self.inte[0]) | self.intf[0] != 0,
            (intr & self.inte[1]) | self.intf[1] != 0,
        ]
    }

    /// Let state machine `s` run again from its first tick after now.
    fn wake(&mut self, s: usize) {
        let now = self.now;
        let sm = &mut self.sm[s];
        if sm.parked {
            sm.parked = false;
            sm.done = sm.done.max(sm.ticks_at(now));
        }
    }

    /// A register read at cycle `now` (the block is up to date).
    pub fn read(&mut self, off: u32, now: u64) -> Option<u32> {
        self.now = self.now.max(now);
        let o = off as usize;
        Some(match off {
            0x000 => u32::from(self.enabled),
            0x004 => {
                let mut v = 0;
                for (s, sm) in self.sm.iter().enumerate() {
                    v |= ((sm.rx.len() >= sm.rx_depth()) as u32) << s;
                    v |= (sm.rx.is_empty() as u32) << (8 + s);
                    v |= ((sm.tx.len() >= sm.tx_depth()) as u32) << (16 + s);
                    v |= (sm.tx.is_empty() as u32) << (24 + s);
                }
                v
            }
            0x008 => self.fdebug,
            0x00C => (0..4).fold(0, |v, s| {
                let sm = &self.sm[s];
                v | (sm.tx.len() as u32) << (8 * s) | (sm.rx.len() as u32) << (8 * s + 4)
            }),
            0x010..=0x01C => 0,
            0x020..=0x02C => {
                let s = (o - 0x20) / 4;
                match self.sm[s].rx.pop_front() {
                    Some(v) => {
                        // Room for a stalled push.
                        self.wake(s);
                        v
                    }
                    None => {
                        self.fdebug |= 1 << (8 + s);
                        0
                    }
                }
            }
            0x030 => u32::from(self.irq),
            0x034 => 0,
            0x038 => self.input_sync_bypass,
            0x03C => self.pins_out,
            0x040 => self.pins_dir,
            // DBG_CFGINFO: 32 instructions, 4 state machines, FIFO depth 4.
            0x044 => 0x0020_0404,
            0x048..=0x0C4 => 0,
            0x0C8..=0x127 => {
                let s = (o - 0xC8) / 0x18;
                let sm = &self.sm[s];
                match (o - 0xC8) % 0x18 {
                    0x00 => sm.clkdiv,
                    0x04 => sm.execctrl & !(1 << 31) | (sm.stalled.is_some() as u32) << 31,
                    0x08 => sm.shiftctrl,
                    0x0C => u32::from(sm.pc),
                    0x10 => u32::from(self.instr[sm.pc as usize]),
                    _ => sm.pinctrl,
                }
            }
            0x128 => self.intr(),
            0x12C => self.inte[0],
            0x130 => self.intf[0],
            0x134 => (self.intr() & self.inte[0]) | self.intf[0],
            0x138 => self.inte[1],
            0x13C => self.intf[1],
            0x140 => (self.intr() & self.inte[1]) | self.intf[1],
            _ => return None,
        })
    }

    /// A register write at cycle `now` (the block is up to date).
    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        self.now = self.now.max(now);
        let o = off as usize;
        match off {
            0x000 => {
                let newly = (v as u8 & 0xF) & !self.enabled;
                for s in 0..4 {
                    let sm = &mut self.sm[s];
                    if v >> (4 + s) & 1 != 0 {
                        sm.restart();
                    }
                    if newly >> s & 1 != 0 || v >> (8 + s) & 1 != 0 {
                        // Enabling (or restarting the divider) starts the
                        // clock grid now.
                        sm.base = now;
                        sm.done = 0;
                        sm.parked = false;
                        sm.probe = None;
                    }
                }
                self.enabled = v as u8 & 0xF;
            }
            0x008 => self.fdebug &= !v,
            0x010..=0x01C => {
                let s = (o - 0x10) / 4;
                let sm = &mut self.sm[s];
                if sm.tx.len() < sm.tx_depth() {
                    sm.tx.push_back(v);
                    self.wake(s);
                } else {
                    self.fdebug |= 1 << (16 + s);
                }
            }
            0x030 => {
                self.irq &= !(v as u8);
                self.unpark(|s| s == Stall::Signal);
            }
            0x034 => {
                self.irq |= v as u8;
                self.unpark(|s| s == Stall::Signal);
            }
            0x038 => self.input_sync_bypass = v,
            0x048..=0x0C4 => self.instr[(o - 0x48) / 4] = v as u16,
            0x0C8..=0x127 => {
                let s = (o - 0xC8) / 0x18;
                match (o - 0xC8) % 0x18 {
                    0x00 => {
                        // A new divider starts a new grid from now.
                        let sm = &mut self.sm[s];
                        sm.clkdiv = v & 0xFFFF_FF00;
                        sm.base = now;
                        sm.done = 0;
                    }
                    0x04 => self.sm[s].execctrl = v & 0x7FFF_FFFF,
                    0x08 => {
                        let sm = &mut self.sm[s];
                        // Changing a join flushes both FIFOs.
                        if (sm.shiftctrl ^ v) & 0xC000_0000 != 0 {
                            sm.tx.clear();
                            sm.rx.clear();
                        }
                        sm.shiftctrl = v & 0xFFFF_0000;
                    }
                    0x0C => {}
                    0x10 => {
                        // Execute at once, then (if it stalls) on the SM's
                        // ticks until it completes.
                        let instr = v as u16;
                        self.sm[s].stalled = None;
                        self.wake(s);
                        let side_count = self.sm[s].pinctrl >> 29;
                        let outcome = self.execute(s, instr, now);
                        let sm = &mut self.sm[s];
                        match outcome {
                            Outcome::Stalled(why) => {
                                sm.stalled = Some(why);
                                sm.exec = Some(instr);
                            }
                            _ => {
                                let delay = u32::from(instr >> 8 & 31);
                                sm.delay = delay & mask(5 - side_count);
                            }
                        }
                        sm.probe = None;
                    }
                    _ => self.sm[s].pinctrl = v,
                }
            }
            0x12C => self.inte[0] = v & 0xFFF,
            0x130 => self.intf[0] = v & 0xFFF,
            0x138 => self.inte[1] = v & 0xFFF,
            0x13C => self.intf[1] = v & 0xFFF,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Registers of state machine `s`.
    fn sm_reg(s: u32, r: u32) -> u32 {
        0xC8 + 0x18 * s + r
    }

    fn load(p: &mut Pio, program: &[u16]) {
        for (i, &w) in program.iter().enumerate() {
            p.write(0x48 + 4 * i as u32, w.into(), 0);
        }
    }

    /// Pin 0's levels over time, from the change log.
    fn pin0(p: &mut Pio) -> Vec<(u64, bool)> {
        let mut out: Vec<(u64, bool)> = Vec::new();
        for (t, o, _) in p.take_changes() {
            let lv = o & 1 != 0;
            if out.last().map_or(true, |e| e.1 != lv) {
                out.push((t, lv));
            }
        }
        out
    }

    #[test]
    fn set_pins_with_delays_makes_a_square_wave() {
        // pioasm: set pins, 1 [3]; set pins, 0 [3] — encodings 0xE301,
        // 0xE300: SET (111), delay 3 (bits 12:8 = 00011), PINS, data.
        let mut p = Pio::default();
        load(&mut p, &[0xE301, 0xE300]);
        // SET_BASE 0, SET_COUNT 1; wrap 1 -> 0.
        p.write(sm_reg(0, 0x14), 1 << 26, 0);
        p.write(sm_reg(0, 0x04), 1 << 12, 0);
        p.write(0x000, 1, 100);
        p.run_to(100 + 17);
        // Four cycles an instruction: high at 100, low at 104, high at 108…
        assert_eq!(
            pin0(&mut p),
            [
                (100, true),
                (104, false),
                (108, true),
                (112, false),
                (116, true)
            ]
        );
    }

    #[test]
    fn a_fractional_divider_spaces_the_ticks() {
        let mut p = Pio::default();
        load(&mut p, &[0xE001, 0xE000]);
        p.write(sm_reg(0, 0x14), 1 << 26, 0);
        p.write(sm_reg(0, 0x04), 1 << 12, 0);
        // Divide by 2.5: ticks at 0, 2, 5, 7, 10.
        p.write(sm_reg(0, 0x00), 2 << 16 | 128 << 8, 0);
        p.write(0x000, 1, 0);
        p.run_to(10);
        assert_eq!(
            pin0(&mut p),
            [(0, true), (2, false), (5, true), (7, false), (10, true)]
        );
    }

    #[test]
    fn pull_blocks_on_an_empty_fifo_and_out_shifts_bits_out() {
        // pull block (0x80A0); out pins, 1 (0x6001) ×2; jmp 0 (0x0000).
        let mut p = Pio::default();
        load(&mut p, &[0x80A0, 0x6001, 0x6001, 0x0000]);
        // OUT_BASE 0, OUT_COUNT 1; shift right (reset value).
        p.write(sm_reg(0, 0x14), 1 << 20, 0);
        p.write(0x000, 1, 0);
        p.run_to(50);
        assert!(p.sm[0].parked, "stalled on the empty FIFO");
        assert_eq!(
            p.read(sm_reg(0, 0x04), 50).unwrap() >> 31,
            1,
            "EXEC_STALLED"
        );
        assert_eq!(p.read(0x008, 50).unwrap() >> 24 & 1, 1, "TXSTALL");
        // A word written at 60: the pull completes on the next tick (61),
        // and 0b01 goes out LSB first, 1 (at 62) then 0 (at 63).
        p.write(0x010, 0b01, 60);
        p.run_to(70);
        assert_eq!(pin0(&mut p), [(62, true), (63, false)]);
    }

    #[test]
    fn a_countdown_loop_is_skipped_but_keeps_its_timing() {
        // The tone2 shape: set x, 31; mov y, x side…; here without side-set:
        // set pins 1; set y, 31 (0xE05F); loop: jmp y-- loop (0x0082);
        // set pins 0; set y, 31; loop2: jmp y-- loop2 (0x0085).
        let mut p = Pio::default();
        load(&mut p, &[0xE001, 0xE05F, 0x0082, 0xE000, 0xE05F, 0x0085]);
        p.write(sm_reg(0, 0x14), 1 << 26, 0);
        p.write(sm_reg(0, 0x04), 5 << 12, 0);
        p.write(0x000, 1, 0);
        p.run_to(200);
        // High at 0; set y at 1; `jmp y--` jumps while Y is not zero before
        // its decrement: 31 times, then falls through once (ticks 2..=33);
        // low at 34; the second half is as long, and the wrap to the start
        // makes it high again at 68.
        assert_eq!(
            pin0(&mut p),
            [
                (0, true),
                (34, false),
                (68, true),
                (102, false),
                (136, true),
                (170, false)
            ]
        );
        assert!(p.executed < 60, "{} instructions", p.executed);
    }

    #[test]
    fn autopull_feeds_out_and_stalls_between_words() {
        // out pins, 8 (0x6008) forever, autopull at 8 bits.
        let mut p = Pio::default();
        load(&mut p, &[0x6008]);
        p.write(sm_reg(0, 0x14), 8 << 20, 0);
        p.write(sm_reg(0, 0x08), 1 << 17 | 8 << 25 | 1 << 19, 0);
        p.write(sm_reg(0, 0x04), 0, 0);
        p.write(0x000, 1, 0);
        p.write(0x010, 0xA5, 0);
        p.write(0x010, 0x5A, 0);
        p.run_to(20);
        assert_eq!(p.pins_out & 0xFF, 0x5A);
        assert!(p.sm[0].parked, "waiting for more");
        let outs: Vec<u32> = p.take_changes().iter().map(|c| c.1 & 0xFF).collect();
        assert_eq!(outs, [0xA5, 0x5A]);
    }

    #[test]
    fn irq_flags_raise_the_block_interrupt() {
        // irq 0 (0xC000); irq wait 1 (0xC021).
        let mut p = Pio::default();
        load(&mut p, &[0xC000, 0xC021]);
        p.write(0x12C, 1 << 8, 0);
        p.write(0x000, 1, 0);
        p.run_to(5);
        assert!(p.irq_lines()[0]);
        assert_eq!(p.read(0x030, 5), Some(0b11));
        assert!(p.sm[0].stalled.is_some(), "waits for flag 1 to clear");
        // Cleared at 6: the IRQ completes on the next tick, 7.
        p.write(0x030, 0b10, 6);
        p.run_to(7);
        assert!(p.sm[0].stalled.is_none());
        assert_eq!(p.read(sm_reg(0, 0x0C), 7), Some(2));
    }

    /// arduino-pico's `servo.pio`, as `servo.pio.h` carries it assembled.
    const SERVO: [u16; 8] = [
        0x9080, 0xA027, 0x0022, 0xA046, 0x00A6, 0x1807, 0xA042, 0x0084,
    ];

    #[test]
    fn the_servo_program_makes_one_pulse_a_period() {
        let mut p = Pio::default();
        load(&mut p, &SERVO);
        // `.side_set 1 opt`: SIDESET_COUNT 2, SIDE_EN; side-set on pin 0;
        // wrap 7 -> 0.
        p.write(sm_reg(0, 0x14), 2 << 29, 0);
        p.write(sm_reg(0, 0x04), 1 << 30 | 7 << 12, 0);
        p.write(sm_reg(0, 0x10), 0xE081, 0); // set pindirs, 1
                                             // As Servo::attach does it: the period (in thirds of a cycle count)
                                             // into ISR, the pulse width into X, then run.
        p.write(0x010, 1000, 0);
        p.write(sm_reg(0, 0x10), 0x8080, 0); // pull noblock
        p.write(sm_reg(0, 0x10), 0x60C0, 0); // out isr, 32
        p.write(0x010, 100, 0);
        p.write(sm_reg(0, 0x10), 0x8080, 0);
        p.write(sm_reg(0, 0x10), 0xA027, 0); // mov x, osr
        p.write(0x000, 1, 0);
        p.run_to(10_000);
        // Each count is three cycles; Y counts down from 1000 and the pin
        // rises when Y reaches X (100), falls at the next period's `pull
        // side 0`. So high for about 100 counts (300 cycles) of each
        // 1001-count period.
        let e = pin0(&mut p);
        let highs: Vec<u64> = e
            .windows(2)
            .filter(|w| w[0].1)
            .map(|w| w[1].0 - w[0].0)
            .collect();
        assert!(
            !highs.is_empty(),
            "{e:?} pc {} x {} y {} executed {} done {} parked {} stalled {:?} dirs {:#x}",
            p.sm[0].pc,
            p.sm[0].x,
            p.sm[0].y,
            p.executed,
            p.sm[0].done,
            p.sm[0].parked,
            p.sm[0].stalled,
            p.pins_dir
        );
        for h in &highs {
            assert!((300..=310).contains(h), "high for {h} cycles: {e:?}");
        }
        assert!(p.executed < 400, "{} instructions", p.executed);
    }

    #[test]
    fn sm_instr_executes_at_once() {
        let mut p = Pio::default();
        // set x, 7 (0xE027), then jmp 5 (0x0005).
        p.write(sm_reg(0, 0x10), 0xE027, 0);
        assert_eq!(p.sm[0].x, 7);
        p.write(sm_reg(0, 0x10), 0x0005, 0);
        assert_eq!(p.read(sm_reg(0, 0x0C), 0), Some(5));
        // A blocking pull with an empty FIFO stays pending.
        p.write(sm_reg(0, 0x10), 0x80A0, 0);
        assert_eq!(p.read(sm_reg(0, 0x04), 0).unwrap() >> 31, 1);
    }
}
