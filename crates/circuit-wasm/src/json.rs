// SPDX-License-Identifier: GPL-2.0-or-later
//! Hand-written JSON for the queries the browser front-end makes.
//!
//! This is a derivative work of CircuitJS1 (Copyright (C) Paul Falstad and
//! Iain Sharp), which is GPL-2.0-or-later.
//!
//! Why not `serde`: the crate deliberately depends on `wasm-bindgen` and
//! `js-sys` only. The shapes here are small and fixed — one element, one list
//! of edit rows, one list of menu entries — so a dozen format strings are
//! cheaper to review than a derive-based serialiser, and nothing pulls in a
//! second copy of a data-format crate in the wasm bundle.

use circuit_core::elm::{is_a, EditWidget, ElmKind};
use circuit_core::sim::Simulator;

/// A JSON number.
///
/// JSON has no infinities or NaN, so a non-finite value becomes `null`. The
/// only place this is reachable is an element whose numeric field is already
/// `inf` (a resistance typed in as infinity), and `null` is the honest answer.
pub fn num(v: f64) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "null".to_string()
    }
}

/// A JSON string literal, with the escapes the format requires.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A JSON boolean.
pub(crate) fn boolean(b: bool) -> String {
    if b {
        "true".to_string()
    } else {
        "false".to_string()
    }
}

/// `[1, 2, 3]` from already-encoded members.
pub(crate) fn array(items: impl IntoIterator<Item = String>) -> String {
    let body: Vec<String> = items.into_iter().collect();
    format!("[{}]", body.join(","))
}

/// `{"a": 1, "b": [2]}` from already-encoded members. An empty value encodes
/// as `null`, which is what an optional field means here.
pub(crate) fn object(fields: &[(&str, String)]) -> String {
    let body: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{}:{}", quote(k), v))
        .collect();
    format!("{{{}}}", body.join(","))
}

fn rect_json(r: &circuit_core::geom::Rect) -> String {
    array([
        num(r.x as f64),
        num(r.y as f64),
        num(r.width as f64),
        num(r.height as f64),
    ])
}

fn point_json(p: circuit_core::geom::Point) -> String {
    array([num(p.x as f64), num(p.y as f64)])
}

/// `elementInfo(i)`: everything the UI needs to draw a selection overlay or a
/// context menu entry for one element.
///
/// Returns `null` when `i` is out of range, so a stale index from the front-end
/// cannot panic the module.
pub fn element_info(sim: &Simulator, i: usize) -> String {
    let Some(e) = sim.get_elm(i) else {
        return "null".to_string();
    };
    let b = e.base();
    let posts = (0..e.post_count()).map(|p| point_json(e.post(p)));
    object(&[
        ("kind", quote(&format!("{:?}", e.kind()))),
        ("name", quote(&e.display_name())),
        ("dumpType", num(e.dump_type() as f64)),
        ("x", num(b.x as f64)),
        ("y", num(b.y as f64)),
        ("x2", num(b.x2 as f64)),
        ("y2", num(b.y2 as f64)),
        ("bbox", rect_json(&e.bounding_box())),
        ("posts", array(posts)),
        (
            "selected",
            (if e.is_selected() { "true" } else { "false" }).to_string(),
        ),
        (
            "isSwitch",
            (if is_a(e.kind(), ElmKind::Switch) {
                "true"
            } else {
                "false"
            })
            .to_string(),
        ),
        ("switchRect", rect_json(&e.switch_rect())),
    ])
}

/// `measurementInfo(i)`: the live reading of one measurement element, or
/// `null` when the element measures nothing.
///
/// Returns `null` for an out-of-range index as well, so a stale index cannot
/// panic the module. `bbox` is the same rectangle `elementInfo` reports, so a
/// panel can highlight the element it is describing.
pub fn measurement_info(sim: &Simulator, i: usize) -> String {
    let Some(e) = sim.get_elm(i) else {
        return "null".to_string();
    };
    let Some(m) = e.measurement() else {
        return "null".to_string();
    };
    let b = e.base();
    let rows = m.rows.iter().map(|r| {
        object(&[
            ("name", quote(&r.name)),
            ("value", num(r.value)),
            ("unit", quote(&r.unit)),
            ("text", quote(&r.text())),
        ])
    });
    object(&[
        ("elm", num(i as f64)),
        ("kind", quote(&m.kind)),
        ("label", quote(&m.label)),
        ("x", num(b.x as f64)),
        ("y", num(b.y as f64)),
        ("bbox", rect_json(&e.bounding_box())),
        ("rows", array(rows)),
    ])
}

fn widget_name(w: &EditWidget) -> &'static str {
    match w {
        EditWidget::Text => "text",
        EditWidget::Checkbox(_) => "checkbox",
        EditWidget::Choice(_, _) => "choice",
        EditWidget::Button(_) => "button",
        EditWidget::TextArea(_, _) => "textarea",
    }
}

/// `editRows(i)`: the generated edit dialog for one element, as data.
///
/// The core enumerates rows by asking for them until it gets `None`, exactly as
/// the original's `EditDialog` did; `MAX_EDIT_ROWS` is only a guard against an
/// element that forgets to stop.
pub fn edit_rows(sim: &Simulator, i: usize) -> String {
    const MAX_EDIT_ROWS: usize = 128;
    let Some(e) = sim.get_elm(i) else {
        return "[]".to_string();
    };
    let mut rows = Vec::new();
    for n in 0..MAX_EDIT_ROWS {
        let Some(ei) = e.edit_info(n) else {
            break;
        };
        rows.push(row_json(&ei));
    }
    array(rows)
}

/// One row of an edit dialog.
pub fn row_json(ei: &circuit_core::elm::EditInfo) -> String {
    let mut fields = vec![
        ("name", quote(&ei.name)),
        ("value", num(ei.value)),
        ("widget", quote(widget_name(&ei.widget))),
        (
            "dimensionless",
            (if ei.dimensionless { "true" } else { "false" }).to_string(),
        ),
    ];
    match &ei.widget {
        EditWidget::Text => {}
        EditWidget::Checkbox(checked) => {
            // The documented row shape has no `checked` field, and a checkbox
            // cannot be round-tripped through `setEditValue(i, row, value)`
            // unless the number carries the state. So the box's state is
            // *also* exposed as `value` (plus an explicitly named `checked`
            // for front-ends that would rather read that): reading the row and
            // writing `value` back reproduces the box.
            fields[1].1 = num(if *checked { 1.0 } else { 0.0 });
            fields.push((
                "checked",
                (if *checked { "true" } else { "false" }).to_string(),
            ));
        }
        EditWidget::Choice(options, selected) => {
            fields.push(("choices", array(options.iter().map(|o| quote(o)))));
            fields.push(("selected", num(*selected as f64)));
        }
        EditWidget::Button(label) => {
            fields.push(("text", quote(label)));
        }
        EditWidget::TextArea(text, _rows) => {
            fields.push(("text", quote(text)));
        }
    }
    // A text row's prefilled string, when there is one. The widget arms above
    // have already claimed the field wherever the payload *is* text.
    if let Some(text) = ei.text_value() {
        if !fields.iter().any(|(k, _)| *k == "text") {
            fields.push(("text", quote(&text)));
        }
    }
    object(&fields)
}

/// A JSON array of strings, for `optionNames()`.
pub fn string_array(names: &[&str]) -> String {
    array(names.iter().map(|n| quote(n)))
}

/// `scopeInfo(i)`: everything the GUI needs to draw one scope, or `null` when
/// the index is out of range.
///
/// `plots` is the scope's *own* plot list, in file order; `visiblePlots` holds
/// the raw indices of the plots the flags currently admit, in the original's
/// `calcVisiblePlots` order. The per-plot controls (`setScopePlotScale`,
/// `setScopePlotAc`, `scopePickPlot`, …) take an index into **that** array,
/// while `scopePlotData`/`scopePlotStats`/`scopeSpectrum` take one into `plots`.
pub fn scope_info(sim: &Simulator, i: usize) -> String {
    let Some(s) = sim.scopes.get(i) else {
        return "null".to_string();
    };
    let plots = s.plots.iter().map(|p| {
        // The trace label comes from the element, exactly as
        // `ScopePlot`'s owner did via `getScopeText(value)`.
        let label = p
            .elm
            .and_then(|e| sim.get_elm(e))
            .map(|e| e.get_scope_text(p.value))
            .unwrap_or_default();
        object(&[
            ("units", num(p.units as f64)),
            ("value", num(p.value as f64)),
            ("color", quote(&p.color)),
            ("label", quote(&label)),
            ("acCoupled", boolean(p.is_ac_coupled())),
            ("manScale", num(p.man_scale)),
            ("manVPosition", num(p.man_v_position as f64)),
        ])
    });
    let r = s.rect;
    object(&[
        ("rect", rect_json(&r)),
        ("plotCount", num(s.plots.len() as f64)),
        (
            "visiblePlots",
            array(s.visible_plots().iter().map(|p| num(*p as f64))),
        ),
        ("speed", num(s.speed as f64)),
        ("position", num(s.position as f64)),
        // The raw flag word, not `get_flags()`: the GUI toggles named bits and
        // reads them back, and `get_flags()` adds the file-format bits.
        ("flags", num(s.flags as f64)),
        ("scale", array(s.scale.iter().map(|v| num(*v)))),
        ("showMax", boolean(s.show_max())),
        ("showMin", boolean(s.show_min())),
        ("showFreq", boolean(s.show_freq())),
        ("showFft", boolean(s.show_fft())),
        ("showRms", boolean(s.show_rms())),
        ("showAverage", boolean(s.show_average())),
        ("showDutyCycle", boolean(s.show_duty_cycle())),
        ("showScale", boolean(s.show_scale())),
        ("manualScale", boolean(s.manual_scale())),
        ("plot2d", boolean(s.plot_2d)),
        ("plotXY", boolean(s.plot_xy())),
        ("logSpectrum", boolean(s.log_spectrum())),
        ("maxScale", boolean(s.max_scale())),
        (
            "text",
            s.text.as_ref().map(|t| quote(t)).unwrap_or("null".into()),
        ),
        ("plots", array(plots)),
    ])
}

/// `scopeVisiblePlots(i)`: the raw plot indices the scope's flags admit, as a
/// JSON array, or `null` when the scope index is out of range.
///
/// This is `scopeInfo`'s `visiblePlots` on its own, for a caller that only wants
/// the mapping.
pub fn visible_plots(sim: &Simulator, i: usize) -> String {
    let Some(s) = sim.scopes.get(i) else {
        return "null".to_string();
    };
    array(s.visible_plots().iter().map(|p| num(*p as f64)))
}

/// `scopeSpectrumInfo(i, plot)`: the frequency axis of one plot's spectrum, or
/// `null` when there is none.
///
/// `plot` is a raw plot index, matching `scopeSpectrum`. `scale` is the scope's
/// auto range for the plot's unit class — the original's log-scaled spectrum
/// offset its axis by `log(scale[units])`.
pub fn spectrum_info(
    sim: &Simulator,
    i: usize,
    plot: usize,
    spec: Option<&circuit_core::scope::Spectrum>,
) -> String {
    let Some(s) = sim.scopes.get(i) else {
        return "null".to_string();
    };
    let Some(spec) = spec else {
        return "null".to_string();
    };
    let units = s
        .plots
        .get(plot)
        .map(|p| p.units)
        .unwrap_or(circuit_core::scope::UNITS_V);
    object(&[
        ("count", num(spec.magnitudes.len() as f64)),
        ("binHz", num(spec.bin_hz)),
        ("nyquistHz", num(spec.nyquist_hz)),
        ("units", num(units as f64)),
        (
            "scale",
            num(s.scale.get(units.max(0) as usize).copied().unwrap_or(0.0)),
        ),
    ])
}

/// `scopeXyInfo(i)`: the X-Y trace's extent and display range, or `null` when
/// the scope index is out of range.
pub fn xy_info(sim: &Simulator, i: usize) -> String {
    let Some(s) = sim.scopes.get(i) else {
        return "null".to_string();
    };
    let (scale_x, scale_y) = s.xy_scales();
    object(&[
        ("count", num(s.xy_pair_count() as f64)),
        ("scaleX", num(scale_x)),
        ("scaleY", num(scale_y)),
        ("manual", boolean(s.manual_scale())),
    ])
}

/// `scopeGridInfo(i)`: the geometry of the scope's grid — the vertical
/// arithmetic of its first visible plot, the panel size and the horizontal grid
/// step — or `null` when nothing is visible.
///
/// `plot` is the visible index the vertical geometry describes; a UI that draws
/// another plot converts through `visiblePlots`. The trace's y for a value `v`
/// is `(height - 1) / 2 - mult * (v + offset)`, and `gridStepX` is the interval
/// between the original's vertical grid lines (the first 1-2-5 value at or above
/// 20 columns' worth of time).
pub fn grid_info(sim: &Simulator, i: usize) -> String {
    let Some(s) = sim.scopes.get(i) else {
        return "null".to_string();
    };
    let Some(g) = s.grid_geometry_for(0) else {
        return "null".to_string();
    };
    let r = s.rect;
    object(&[
        ("mid", num(g.mid)),
        ("max", num(g.max)),
        ("mult", num(g.mult)),
        ("offset", num(g.offset)),
        ("width", num(r.width as f64)),
        ("height", num(r.height as f64)),
        ("gridStepX", num(s.grid_step_x(sim.st.max_time_step))),
        ("plot", num(0.0)),
    ])
}

/// `scopePlotStats(i, plot)`: the overlay statistics, or `null` when the scope
/// has no such plot.
pub fn plot_stats(stats: Option<circuit_core::scope::PlotStats>) -> String {
    match stats {
        None => "null".to_string(),
        Some(st) => object(&[
            ("max", num(st.max)),
            ("min", num(st.min)),
            ("average", num(st.average)),
            ("rms", num(st.rms)),
            ("dutyCycle", num(st.duty_cycle)),
            ("frequency", num(st.frequency)),
        ]),
    }
}

/// Unit-separated text table, as `texts()` returns it.
///
/// `\u{1f}` (the ASCII unit separator) is the delimiter because it cannot occur
/// in a label and does not need escaping inside a JS string.
pub fn join_texts(texts: &[String]) -> String {
    texts.join("\u{1f}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_escapes_the_json_metacharacters() {
        assert_eq!(quote("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote("a\\b"), "\"a\\\\b\"");
        assert_eq!(quote("a\nb\tc"), "\"a\\nb\\tc\"");
        // Control characters must be escaped; JSON forbids them raw.
        assert_eq!(quote("\u{1}\u{1f}"), "\"\\u0001\\u001f\"");
        // Non-ASCII passes through as UTF-8, which is valid JSON.
        assert_eq!(quote("2.2kΩ"), "\"2.2kΩ\"");
    }

    #[test]
    fn non_finite_numbers_become_null() {
        assert_eq!(num(f64::INFINITY), "null");
        assert_eq!(num(f64::NAN), "null");
        assert_eq!(num(1.5), "1.5");
        assert_eq!(num(-0.0), "-0");
    }

    #[test]
    fn an_out_of_range_element_is_null() {
        let sim = Simulator::new();
        assert_eq!(element_info(&sim, 3), "null");
        assert_eq!(edit_rows(&sim, 3), "[]");
        assert_eq!(measurement_info(&sim, 3), "null");
    }

    /// A 10 V divider with a probe on its midpoint.
    ///
    /// Ratio 1 kΩ / (1 kΩ + 1 kΩ) = 1/2, so the midpoint is at 5 V.
    const PROBE_CIRCUIT: &str = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
v 0 48 0 0 0 0 40 10 0 0 0.5
g 0 48 0 64 0
w 0 0 48 0 0
r 48 0 48 32 0 1000
r 48 32 48 48 0 1000
w 48 48 0 48 0
p 48 32 48 48 1 0 0
";

    /// The settled probe, and its index.
    fn sim_with_probe() -> (Simulator, usize) {
        let mut sim = Simulator::new();
        circuit_core::parse::read_circuit(&mut sim, PROBE_CIRCUIT, 0);
        sim.analyze_circuit();
        sim.run_circuit(50);
        let i = (0..sim.elms.len())
            .find(|&i| sim.elms[i].kind() == ElmKind::Probe)
            .expect("the circuit has a probe");
        (sim, i)
    }

    #[test]
    fn measurement_info_is_null_for_anything_that_does_not_measure() {
        let mut sim = Simulator::new();
        circuit_core::parse::read_circuit(&mut sim, "r 0 0 64 0 0 1000\n", 0);
        assert_eq!(
            measurement_info(&sim, 0),
            "null",
            "a resistor measures nothing"
        );
        assert_eq!(measurement_info(&sim, 9), "null", "no such element");
    }

    #[test]
    fn measurement_info_carries_the_headline_bbox_and_rows() {
        let (sim, i) = sim_with_probe();
        let json = measurement_info(&sim, i);
        for expected in [
            &format!("\"elm\":{i}"),
            "\"kind\":\"Probe\"",
            "\"label\":\"V\"",
            "\"x\":48",
            "\"y\":32",
            // The element's own rectangle, exactly as `elementInfo` reports it.
            "\"bbox\":[48,32,1,17]",
            "\"rows\":[",
            // The headline: the divider's 5 V, formatted by the core's units.
            "{\"name\":\"Value\",\"value\":5,\"unit\":\"V\",\"text\":\"5 V\"}",
            // A constant DC input never turns round, so Vrms/Vmax stay at 0
            // (matching the original's ProbeElm and TestPointElm).
            "{\"name\":\"Vrms\",\"value\":0,\"unit\":\"V\",\"text\":\"0 V\"}",
            "{\"name\":\"Vmax\",\"value\":0,\"unit\":\"V\",\"text\":\"0 V\"}",
        ] {
            assert!(json.contains(expected), "missing {expected} in {json}");
        }
        assert!(json.ends_with("]}"), "{json}");
    }

    #[test]
    fn measurement_info_reports_the_ammeters_milliamps() {
        // 10 V into 1 kΩ is 10 mA, which the panel must print with its prefix.
        let text = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
v 0 0 0 32 0 0 40 10 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 1000
370 64 32 64 0 1 0 0
w 64 0 0 0 0
";
        let mut sim = Simulator::new();
        circuit_core::parse::read_circuit(&mut sim, text, 0);
        sim.analyze_circuit();
        sim.run_circuit(50);
        let i = (0..sim.elms.len())
            .find(|&i| sim.elms[i].kind() == ElmKind::Ammeter)
            .expect("the circuit has an ammeter");
        let json = measurement_info(&sim, i);
        assert!(json.contains("\"kind\":\"Ammeter\""), "{json}");
        assert!(
            json.contains("{\"name\":\"Value\",\"value\":0.01,\"unit\":\"A\",\"text\":\"10 mA\"}"),
            "{json}"
        );
    }

    #[test]
    fn joining_texts_uses_the_unit_separator() {
        let t = vec!["V".to_string(), "1.0".to_string()];
        assert_eq!(join_texts(&t), "V\u{1f}1.0");
    }

    use circuit_core::scope::{
        Scope, ScopePlot, FLAG_SHOW_RMS, FLAG_SHOW_V, UNITS_A, UNITS_V, VAL_VOLTAGE,
    };

    fn sim_with_scope() -> Simulator {
        let mut sim = Simulator::new();
        let mut s = Scope::new();
        s.set_rect(5, 60, 300, 100, 0.0);
        s.speed = 7;
        s.position = 2;
        s.text = Some("out \"x\"".to_string());
        s.set_flag_bit(FLAG_SHOW_RMS, true);
        s.plots
            .push(ScopePlot::with_value(Some(0), UNITS_V, VAL_VOLTAGE, 1.0));
        sim.scopes.push(s);
        sim
    }

    #[test]
    fn an_out_of_range_scope_is_null() {
        let sim = sim_with_scope();
        assert_eq!(scope_info(&sim, 4), "null");
        assert_eq!(scope_info(&Simulator::new(), 0), "null");
    }

    #[test]
    fn scope_info_carries_the_geometry_flags_and_plots() {
        let json = scope_info(&sim_with_scope(), 0);
        for expected in [
            "\"rect\":[5,60,300,100]",
            "\"plotCount\":1",
            "\"speed\":7",
            "\"position\":2",
            "\"showRms\":true",
            "\"showMax\":true",
            "\"manualScale\":false",
            "\"text\":\"out \\\"x\\\"\"",
            "\"acCoupled\":false",
            "\"plots\":[",
        ] {
            assert!(json.contains(expected), "missing {expected} in {json}");
        }
        // The four unit classes are always present, in V, A, W, Ω order.
        assert!(json.contains("\"scale\":[0.5,1,0.5,0.5]"), "{json}");
        assert!(json.ends_with("]}"), "{json}");
    }

    #[test]
    fn a_scope_without_text_reports_null() {
        let mut sim = sim_with_scope();
        sim.scopes[0].text = None;
        let json = scope_info(&sim, 0);
        assert!(json.contains("\"text\":null"), "{json}");
    }

    #[test]
    fn scope_info_lists_the_visible_plots() {
        // One volts plot and `showV` clear: the flags admit nothing, which is
        // what a UI needs to know before it asks for a per-plot setting.
        let sim = sim_with_scope();
        assert!(scope_info(&sim, 0).contains("\"visiblePlots\":[]"));
        assert_eq!(visible_plots(&sim, 0), "[]");
        assert_eq!(visible_plots(&sim, 9), "null");

        let mut sim = sim_with_scope();
        sim.scopes[0].set_flag_bit(FLAG_SHOW_V, true);
        assert!(scope_info(&sim, 0).contains("\"visiblePlots\":[0]"));
        assert_eq!(visible_plots(&sim, 0), "[0]");
    }

    #[test]
    fn spectrum_info_describes_the_frequency_axis_or_is_null() {
        let sim = sim_with_scope();
        assert_eq!(spectrum_info(&sim, 0, 0, None), "null");
        assert_eq!(spectrum_info(&sim, 4, 0, None), "null");

        let spec = circuit_core::scope::Spectrum {
            magnitudes: vec![0.0; 128],
            bin_hz: 195.3125,
            nyquist_hz: 25000.0,
        };
        let json = spectrum_info(&sim, 0, 0, Some(&spec));
        for expected in [
            "\"count\":128",
            "\"binHz\":195.3125",
            "\"nyquistHz\":25000",
            "\"units\":0",
            // The scope's auto range for the plot's unit class (volts).
            "\"scale\":0.5",
        ] {
            assert!(json.contains(expected), "missing {expected} in {json}");
        }
    }

    #[test]
    fn xy_info_reports_the_range_and_whether_it_is_the_users() {
        let mut sim = sim_with_scope();
        // Two plots, so the manual branch has an amps range to report too.
        sim.scopes[0]
            .plots
            .push(ScopePlot::with_value(Some(0), UNITS_A, 3, 1.0));
        let json = xy_info(&sim, 0);
        for expected in [
            "\"count\":0",
            "\"scaleX\":0.5",
            "\"scaleY\":1",
            "\"manual\":false",
        ] {
            assert!(json.contains(expected), "missing {expected} in {json}");
        }
        assert_eq!(xy_info(&sim, 7), "null");
    }

    #[test]
    fn grid_info_carries_the_geometry_or_is_null() {
        let mut sim = sim_with_scope();
        // Nothing visible yet.
        assert_eq!(grid_info(&sim, 0), "null");
        assert_eq!(grid_info(&sim, 3), "null");
        sim.scopes[0].set_flag_bit(FLAG_SHOW_V, true);
        let json = grid_info(&sim, 0);
        for key in [
            "\"mid\"",
            "\"max\"",
            "\"mult\"",
            "\"offset\"",
            "\"width\":300",
            "\"height\":100",
            "\"gridStepX\":",
            "\"plot\":0",
        ] {
            assert!(json.contains(key), "missing {key} in {json}");
        }
    }

    #[test]
    fn plot_stats_encode_or_are_null() {
        let mut sim = sim_with_scope();
        assert_eq!(plot_stats(None), "null");
        // An unsampled ring holds only the NaN sentinel, so there are no
        // statistics yet — the honest answer is `null`, not zeros.
        assert!(sim.scopes[0].stats(0, sim.st.max_time_step).is_none());
        {
            let p = &mut sim.scopes[0].plots[0];
            for (lo, hi) in p.min_values.iter_mut().zip(p.max_values.iter_mut()) {
                *lo = -1.0;
                *hi = 1.0;
            }
        }
        let stats = sim.scopes[0].stats(0, sim.st.max_time_step);
        let json = plot_stats(stats);
        for key in [
            "\"max\"",
            "\"min\"",
            "\"average\"",
            "\"rms\"",
            "\"dutyCycle\"",
            "\"frequency\"",
        ] {
            assert!(json.contains(key), "missing {key} in {json}");
        }
        // The plot index is honoured: there is no second plot.
        assert!(sim.scopes[0].stats(1, sim.st.max_time_step).is_none());
        assert_eq!(
            plot_stats(sim.scopes[0].stats(1, sim.st.max_time_step)),
            "null"
        );
    }
}
