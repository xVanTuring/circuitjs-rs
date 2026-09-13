// SPDX-License-Identifier: GPL-2.0-or-later
//! The simulator options a UI may read and write, by name.
//!
//! This is a derivative work of CircuitJS1 (Copyright (C) Paul Falstad and
//! Iain Sharp), which is GPL-2.0-or-later.
//!
//! Every name here is a [`circuit_core::sim::State`] field that a front-end
//! widget binds to: the flags the `$` options line encodes (`dots`,
//! `grid_size`, `volts_check`, `power_check`, `show_values`,
//! `adjust_time_step`, the time steps, the three scrollbar positions and the
//! colour range), plus the four display toggles the original kept as separate
//! menu items rather than in the `$` line (`conventional_current`,
//! `white_background`, `euro_resistors`, `euro_gates`).
//!
//! Accessors are plain function pointers rather than a match arm per field so
//! that the name list, the getter table and the setter table cannot drift apart.

use circuit_core::sim::Simulator;

type Get = fn(&Simulator) -> f64;
/// A setter returns whether it accepted the value, so the caller can tell a
/// refusal from a write.
type Set = fn(&mut Simulator, f64) -> bool;

struct OptionDef {
    name: &'static str,
    get: Get,
    set: Set,
}

/// Boolean options are stored as `bool` but read and written as 0/1, because
/// that is all `option()`/`setOption()` can carry.
fn flag(v: bool) -> f64 {
    if v {
        1.0
    } else {
        0.0
    }
}

fn finite(v: f64) -> bool {
    v.is_finite()
}

/// Setting a boolean field: any non-zero value turns it on, matching how a
/// checkbox's state is flattened into a number at this boundary.
fn truthy(v: f64) -> bool {
    v != 0.0
}

const OPTIONS: &[OptionDef] = &[
    OptionDef {
        name: "dots",
        get: |s| flag(s.st.dots),
        set: |s, v| {
            s.st.dots = truthy(v);
            true
        },
    },
    OptionDef {
        name: "grid_size",
        get: |s| s.st.grid_size as f64,
        // The original only offers 8 and 16; anything else would break the
        // power-of-two masking `snapGrid` relies on.
        set: |s, v| {
            s.st.grid_size = if v == 8.0 { 8 } else { 16 };
            true
        },
    },
    OptionDef {
        name: "volts_check",
        get: |s| flag(s.st.volts_check),
        set: |s, v| {
            s.st.volts_check = truthy(v);
            true
        },
    },
    OptionDef {
        name: "power_check",
        get: |s| flag(s.st.power_check),
        set: |s, v| {
            s.st.power_check = truthy(v);
            true
        },
    },
    OptionDef {
        name: "show_values",
        get: |s| flag(s.st.show_values),
        set: |s, v| {
            s.st.show_values = truthy(v);
            true
        },
    },
    OptionDef {
        name: "conventional_current",
        get: |s| flag(s.st.conventional_current),
        set: |s, v| {
            s.st.conventional_current = truthy(v);
            true
        },
    },
    OptionDef {
        name: "euro_resistors",
        get: |s| flag(s.st.euro_resistors),
        set: |s, v| {
            s.st.euro_resistors = truthy(v);
            true
        },
    },
    OptionDef {
        name: "euro_gates",
        get: |s| flag(s.st.euro_gates),
        set: |s, v| {
            s.st.euro_gates = truthy(v);
            true
        },
    },
    OptionDef {
        name: "white_background",
        get: |s| flag(s.st.white_background),
        set: |s, v| {
            s.st.white_background = truthy(v);
            true
        },
    },
    OptionDef {
        name: "adjust_time_step",
        get: |s| flag(s.st.adjust_time_step),
        set: |s, v| {
            s.st.adjust_time_step = truthy(v);
            true
        },
    },
    OptionDef {
        name: "max_time_step",
        get: |s| s.st.max_time_step,
        set: |s, v| {
            if v <= 0.0 {
                return false;
            }
            s.st.max_time_step = v;
            true
        },
    },
    OptionDef {
        name: "min_time_step",
        get: |s| s.st.min_time_step,
        set: |s, v| {
            if v <= 0.0 {
                return false;
            }
            s.st.min_time_step = v;
            true
        },
    },
    OptionDef {
        name: "voltage_range",
        get: |s| s.st.voltage_range,
        set: |s, v| {
            if v <= 0.0 {
                return false;
            }
            s.st.voltage_range = v;
            true
        },
    },
    OptionDef {
        name: "speed_bar",
        get: |s| s.st.speed_bar,
        // 0 is meaningful: it is the slowest setting, and `iter_count()` then
        // returns 0.
        set: |s, v| {
            if v < 0.0 {
                return false;
            }
            s.st.speed_bar = v;
            true
        },
    },
    OptionDef {
        name: "current_bar",
        get: |s| s.st.current_bar,
        set: |s, v| {
            if v < 0.0 {
                return false;
            }
            s.st.current_bar = v;
            true
        },
    },
    OptionDef {
        name: "power_bar",
        get: |s| s.st.power_bar,
        set: |s, v| {
            if v < 0.0 {
                return false;
            }
            s.st.power_bar = v;
            true
        },
    },
];

/// Every supported option name, in table order.
pub fn names() -> Vec<&'static str> {
    OPTIONS.iter().map(|o| o.name).collect()
}

/// The value of `name`, or `None` when the name is not one of [`names`].
pub fn get(sim: &Simulator, name: &str) -> Option<f64> {
    OPTIONS
        .iter()
        .find(|o| o.name == name)
        .map(|o| (o.get)(sim))
}

/// Set `name`. Returns false for an unknown name and for a value the option
/// cannot hold (NaN, infinity, a non-positive time step, …), so a slider
/// dragged past its end cannot put the solver into a state it cannot leave.
pub fn set(sim: &mut Simulator, name: &str, v: f64) -> bool {
    let Some(def) = OPTIONS.iter().find(|o| o.name == name) else {
        return false;
    };
    if !finite(v) {
        return false;
    }
    (def.set)(sim, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_round_trips() {
        let mut sim = Simulator::new();
        for name in names() {
            let before = get(&sim, name).unwrap();
            assert!(set(&mut sim, name, before), "{name}");
            assert_eq!(get(&sim, name).unwrap(), before, "{name} is not stable");
        }
    }

    #[test]
    fn booleans_read_and_write_as_zero_or_one() {
        let mut sim = Simulator::new();
        assert!(set(&mut sim, "dots", 0.0));
        assert_eq!(get(&sim, "dots"), Some(0.0));
        assert!(set(&mut sim, "dots", 7.0));
        assert_eq!(get(&sim, "dots"), Some(1.0));
        assert!(sim.st.dots);
    }

    #[test]
    fn unknown_names_are_rejected() {
        let mut sim = Simulator::new();
        assert_eq!(get(&sim, "nope"), None);
        assert!(!set(&mut sim, "nope", 1.0));
    }

    #[test]
    fn nonsense_values_are_refused() {
        let mut sim = Simulator::new();
        let before = sim.st.max_time_step;
        assert!(!set(&mut sim, "max_time_step", f64::NAN));
        assert!(!set(&mut sim, "max_time_step", 0.0));
        assert!(!set(&mut sim, "max_time_step", -1.0));
        assert_eq!(sim.st.max_time_step, before);
        assert!(!set(&mut sim, "speed_bar", -1.0));
    }

    #[test]
    fn grid_size_only_takes_the_two_supported_pitches() {
        let mut sim = Simulator::new();
        assert!(set(&mut sim, "grid_size", 8.0));
        assert_eq!(sim.st.grid_size, 8);
        assert!(set(&mut sim, "grid_size", 16.0));
        assert_eq!(sim.st.grid_size, 16);
        // A value in between is not representation-preserving, so it lands on
        // 16 and `set` reports success (the table's own normalisation).
        assert!(set(&mut sim, "grid_size", 12.0));
        assert_eq!(sim.st.grid_size, 16);
    }
}
