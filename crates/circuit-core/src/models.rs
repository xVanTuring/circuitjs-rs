// SPDX-License-Identifier: GPL-2.0-or-later
//! Named model registries — a port of CircuitJS1's `DiodeModel`,
//! `TransistorModel`, `CustomLogicModel` and `CustomCompositeModel`
//! (Copyright (C) Paul Falstad and Iain Sharp).
//!
//! The Java versions hung their registries off `static HashMap`s and every
//! element reached into them by name. That global state is replaced by
//! [`ModelStore`], an explicit parameter. Elements keep a *copy* of the model
//! they resolved at load time; the Java `updateModels()` second pass existed
//! only because a model could be defined after the element that referenced it,
//! and the parser here resolves definitions before elements instead.

use std::collections::BTreeMap;

/// Raised when a model-definition line runs out of fields.
///
/// The Java `undump` threw whatever `Double.parseDouble` threw and the caller
/// swallowed it; a unit error carries the same information without inventing
/// a taxonomy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UndumpError;

type UndumpResult = Result<(), UndumpError>;

/// Electron thermal voltage at SPICE's default temperature of 27 °C (300.15 K).
pub const VT: f64 = 0.025865;

/// `CustomLogicModel.escape`.
///
/// The mapping replaces the characters that would otherwise break the
/// whitespace-delimited save format.
pub fn escape(s: &str) -> String {
    if s.is_empty() {
        return "\\0".to_string();
    }
    // The order matters: the backslash is escaped first so that the escapes
    // introduced by the later steps are not doubled.
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace(' ', "\\s")
        .replace('+', "\\p")
        .replace('=', "\\q")
        .replace('#', "\\h")
        .replace('&', "\\a")
        .replace('\r', "\\r")
}

/// `CustomLogicModel.unescape`.
///
/// Note the oddity preserved from the original: a backslash followed by any
/// character outside the escape table is simply dropped, and the loop counter
/// is advanced past the character that shifted into its place.
pub fn unescape(s: &str) -> String {
    if s == "\\0" {
        return String::new();
    }
    let mut v: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    while i < v.len() {
        if v[i] == '\\' {
            let c = v.get(i + 1).copied();
            let repl = match c {
                Some('n') => Some('\n'),
                Some('r') => Some('\r'),
                Some('s') => Some(' '),
                Some('p') => Some('+'),
                Some('q') => Some('='),
                Some('h') => Some('#'),
                Some('a') => Some('&'),
                _ => None,
            };
            match repl {
                Some(rc) => {
                    v.splice(i..i + 2, [rc]);
                }
                // Java would throw on a trailing backslash; dropping it is the
                // only sensible reading of the same intent.
                None => {
                    v.remove(i);
                }
            }
        }
        i += 1;
    }
    v.into_iter().collect()
}

/// Port of `DiodeModel`.
#[derive(Clone, Debug, PartialEq)]
pub struct DiodeModel {
    pub flags: i32,
    pub name: String,
    pub description: Option<String>,
    pub saturation_current: f64,
    pub series_resistance: f64,
    pub emission_coefficient: f64,
    pub breakdown_voltage: f64,
    /// Only meaningful for the UI's "simple" editing mode.
    pub forward_voltage: f64,
    pub forward_current: f64,
    pub read_only: bool,
    pub built_in: bool,
    pub old_style: bool,
    pub dumped: bool,
    pub vscale: f64,
    pub vdcoef: f64,
    /// Voltage drop at 1 A.
    pub fwdrop: f64,
}

/// `DiodeModel.FLAGS_SIMPLE`.
pub const DIODE_FLAGS_SIMPLE: i32 = 1;

impl DiodeModel {
    /// `DiodeModel(sc, sr, ec, bv, d)`.
    pub fn new_default(sc: f64, sr: f64, ec: f64, bv: f64, description: Option<&str>) -> Self {
        let mut m = DiodeModel {
            flags: 0,
            name: String::new(),
            description: description.map(|s| s.to_string()),
            saturation_current: sc,
            series_resistance: sr,
            emission_coefficient: ec,
            breakdown_voltage: bv,
            forward_voltage: 0.0,
            forward_current: 0.0,
            read_only: false,
            built_in: false,
            old_style: false,
            dumped: false,
            vscale: 0.0,
            vdcoef: 0.0,
            fwdrop: 0.0,
        };
        m.update_model();
        m
    }

    /// `DiodeModel()` — the fallback used for unknown model names.
    pub fn new_blank() -> Self {
        DiodeModel::new_default(1e-14, 0.0, 1.0, 0.0, None)
    }

    /// Port of `updateModel()`.
    pub fn update_model(&mut self) {
        self.vscale = self.emission_coefficient * VT;
        self.vdcoef = 1.0 / self.vscale;
        self.fwdrop = (1.0 / self.saturation_current + 1.0).ln() * self.emission_coefficient * VT;
    }

    pub fn is_simple(&self) -> bool {
        self.flags & DIODE_FLAGS_SIMPLE != 0
    }

    pub fn set_simple(&mut self, s: bool) {
        self.flags = if s { DIODE_FLAGS_SIMPLE } else { 0 };
    }

    /// Port of `setEmissionCoefficient`.
    pub fn set_emission_coefficient(&mut self) {
        if self.forward_current > 0.0 && self.forward_voltage > 0.0 {
            self.emission_coefficient = (self.forward_voltage
                / (self.forward_current / self.saturation_current + 1.0).ln())
                / VT;
        }
    }

    /// Port of `setForwardVoltage`.
    pub fn set_forward_voltage(&mut self) {
        if self.forward_current == 0.0 {
            self.forward_current = 1.0;
        }
        self.forward_voltage = self.emission_coefficient
            * VT
            * (self.forward_current / self.saturation_current + 1.0).ln();
    }

    pub fn get_description(&self) -> String {
        match &self.description {
            None => self.name.clone(),
            Some(d) => format!("{} ({d})", self.name),
        }
    }

    /// Port of `DiodeModel.dump()`.
    pub fn dump(&self) -> String {
        format!(
            "34 {} {} {} {} {} {} {}",
            escape(&self.name),
            self.flags,
            self.saturation_current,
            self.series_resistance,
            self.emission_coefficient,
            self.breakdown_voltage,
            self.forward_current
        )
    }

    /// Port of `DiodeModel.undump()`. A missing trailing field is tolerated,
    /// as in the original.
    pub fn undump(&mut self, toks: &mut crate::parse::Tokens) -> UndumpResult {
        self.flags = toks.next_i32().ok_or(UndumpError)?;
        self.saturation_current = toks.next_f64().ok_or(UndumpError)?;
        self.series_resistance = toks.next_f64().ok_or(UndumpError)?;
        self.emission_coefficient = toks.next_f64().ok_or(UndumpError)?;
        self.breakdown_voltage = toks.next_f64().ok_or(UndumpError)?;
        if let Some(fc) = toks.next_f64() {
            self.forward_current = fc;
        }
        self.update_model();
        Ok(())
    }
}

/// Port of `TransistorModel`.
#[derive(Clone, Debug, PartialEq)]
pub struct TransistorModel {
    pub flags: i32,
    pub name: String,
    pub description: Option<String>,
    pub sat_cur: f64,
    pub inv_roll_off_f: f64,
    pub be_leak_cur: f64,
    pub leak_be_emission_coeff: f64,
    pub inv_roll_off_r: f64,
    pub bc_leak_cur: f64,
    pub leak_bc_emission_coeff: f64,
    pub emission_coeff_f: f64,
    pub emission_coeff_r: f64,
    pub inv_early_volt_f: f64,
    pub inv_early_volt_r: f64,
    pub beta_r: f64,
    pub read_only: bool,
    pub built_in: bool,
    pub dumped: bool,
}

impl TransistorModel {
    /// `TransistorModel(String d, double sc)`.
    pub fn new_default(description: &str, sc: f64) -> Self {
        TransistorModel {
            flags: 0,
            name: String::new(),
            description: Some(description.to_string()),
            sat_cur: sc,
            inv_roll_off_f: 0.0,
            be_leak_cur: 0.0,
            leak_be_emission_coeff: 1.5,
            inv_roll_off_r: 0.0,
            bc_leak_cur: 0.0,
            leak_bc_emission_coeff: 2.0,
            emission_coeff_f: 1.0,
            emission_coeff_r: 1.0,
            inv_early_volt_f: 0.0,
            inv_early_volt_r: 0.0,
            beta_r: 1.0,
            read_only: false,
            built_in: false,
            dumped: false,
        }
    }

    /// `TransistorModel()`.
    pub fn new_blank() -> Self {
        let mut m = TransistorModel::new_default("", 0.0);
        m.description = None;
        m
    }

    /// `updateModel()` is empty in the original.
    pub fn update_model(&mut self) {}

    pub fn get_description(&self) -> String {
        match &self.description {
            None => self.name.clone(),
            Some(d) => format!("{} ({d})", self.name),
        }
    }

    pub fn dump(&self) -> String {
        format!(
            "32 {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
            escape(&self.name),
            self.flags,
            self.sat_cur,
            self.inv_roll_off_f,
            self.be_leak_cur,
            self.leak_be_emission_coeff,
            self.inv_roll_off_r,
            self.bc_leak_cur,
            self.leak_bc_emission_coeff,
            self.emission_coeff_f,
            self.emission_coeff_r,
            self.inv_early_volt_f,
            self.inv_early_volt_r,
            self.beta_r
        )
    }

    pub fn undump(&mut self, toks: &mut crate::parse::Tokens) -> UndumpResult {
        self.flags = toks.next_i32().ok_or(UndumpError)?;
        self.sat_cur = toks.next_f64().ok_or(UndumpError)?;
        self.inv_roll_off_f = toks.next_f64().ok_or(UndumpError)?;
        self.be_leak_cur = toks.next_f64().ok_or(UndumpError)?;
        self.leak_be_emission_coeff = toks.next_f64().ok_or(UndumpError)?;
        self.inv_roll_off_r = toks.next_f64().ok_or(UndumpError)?;
        self.bc_leak_cur = toks.next_f64().ok_or(UndumpError)?;
        self.leak_bc_emission_coeff = toks.next_f64().ok_or(UndumpError)?;
        self.emission_coeff_f = toks.next_f64().ok_or(UndumpError)?;
        self.emission_coeff_r = toks.next_f64().ok_or(UndumpError)?;
        self.inv_early_volt_f = toks.next_f64().ok_or(UndumpError)?;
        self.inv_early_volt_r = toks.next_f64().ok_or(UndumpError)?;
        self.beta_r = toks.next_f64().ok_or(UndumpError)?;
        self.update_model();
        Ok(())
    }
}

/// Port of `CustomLogicModel`.
///
/// The rule text is stored verbatim and compiled by [`CustomLogicModel::parse_rules`]
/// into the two parallel lists the matcher walks, exactly as the original did.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct CustomLogicModel {
    pub name: String,
    pub flags: i32,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub info_text: String,
    pub rules: String,
    /// Left-hand sides, normalised by `parseRules`.
    pub rules_left: Vec<String>,
    /// Right-hand sides, one per entry in `rules_left`.
    pub rules_right: Vec<String>,
    /// Set when any right-hand side contains `_`, which marks a tri-state
    /// output.
    pub tri_state: bool,
    pub dumped: bool,
    pub read_only: bool,
}

/// `CustomLogicModel.FLAG_SCHMITT` — parsed but not implemented in the
/// original's editor either.
pub const CUSTOM_LOGIC_FLAG_SCHMITT: i32 = 1;

/// Joins a list with commas, as `arrayToList` does.
pub fn array_to_list(arr: &[String]) -> String {
    arr.join(",")
}

/// Splits on commas, as `listToArray` does — including Java's behaviour of
/// returning one empty element for an empty string.
pub fn list_to_array(s: &str) -> Vec<String> {
    s.split(',').map(|x| x.to_string()).collect()
}

impl CustomLogicModel {
    pub fn new_blank() -> Self {
        CustomLogicModel {
            name: String::new(),
            flags: 0,
            inputs: list_to_array("A,B"),
            outputs: list_to_array("C,D"),
            info_text: String::new(),
            rules: String::new(),
            rules_left: Vec::new(),
            rules_right: Vec::new(),
            tri_state: false,
            dumped: false,
            read_only: false,
        }
    }

    /// `CustomLogicModel.parseRules`.
    ///
    /// Normalisation, all of which the matcher depends on:
    ///
    /// * lines are lowercased and stripped of spaces;
    /// * a `#` line is a comment;
    /// * a left side shorter than `inputs`, longer than `inputs + outputs`, or
    ///   with a right side of a different length than `outputs`, is an error —
    ///   the original showed an alert and stopped, keeping the rules accepted
    ///   so far, which is what `break` reproduces;
    /// * a letter appearing twice is capitalised the second time, which is how
    ///   the matcher tells "bind this pin" from "compare with the bound value";
    /// * a `_` anywhere on the right marks the model as having tri-state
    ///   outputs.
    pub fn parse_rules(&mut self) {
        let mut rules_left: Vec<String> = Vec::new();
        let mut rules_right: Vec<String> = Vec::new();
        let mut tri_state = false;
        let inputs_len = self.inputs.len();
        let outputs_len = self.outputs.len();
        'lines: for line in self.rules.split('\n') {
            let s = line.to_lowercase();
            if s.is_empty() || s.starts_with('#') {
                continue;
            }
            let squeezed = s.replace(' ', "");
            let s0: Vec<&str> = squeezed.split('=').collect();
            if s0.len() != 2 {
                break;
            }
            let l = s0[0];
            let r = s0[1];
            if l.chars().count() < inputs_len || l.chars().count() > inputs_len + outputs_len {
                break;
            }
            if r.chars().count() != outputs_len {
                break;
            }
            let mut used = [false; 26];
            let mut new_l = String::new();
            for ch in l.chars() {
                if matches!(ch, '?' | '+' | '-' | '0' | '1') {
                    new_l.push(ch);
                    continue;
                }
                if !ch.is_ascii_lowercase() {
                    break 'lines;
                }
                let idx = ch as usize - 'a' as usize;
                if used[idx] {
                    // Capitalise the repeat so the matcher can compare rather
                    // than rebind.
                    new_l.push((ch as u8 - b'a' + b'A') as char);
                    continue;
                }
                used[idx] = true;
                new_l.push(ch);
            }
            if r.contains('_') {
                tri_state = true;
            }
            rules_left.push(new_l);
            rules_right.push(r.to_string());
        }
        self.rules_left = rules_left;
        self.rules_right = rules_right;
        self.tri_state = tri_state;
    }

    pub fn dump(&self) -> String {
        // `dump()` appends a newline to the rules so the text ends on a line
        // boundary; computing it here rather than mutating keeps `dump` a
        // pure function with the same output.
        let rules = if !self.rules.is_empty() && !self.rules.ends_with('\n') {
            format!("{}\n", self.rules)
        } else {
            self.rules.clone()
        };
        format!(
            "! {} {} {} {} {} {}",
            escape(&self.name),
            self.flags,
            escape(&array_to_list(&self.inputs)),
            escape(&array_to_list(&self.outputs)),
            escape(&self.info_text),
            escape(&rules)
        )
    }

    pub fn undump(&mut self, toks: &mut crate::parse::Tokens) -> UndumpResult {
        self.flags = toks.next_i32().ok_or(UndumpError)?;
        self.inputs = list_to_array(&unescape(&toks.next().ok_or(UndumpError)?));
        self.outputs = list_to_array(&unescape(&toks.next().ok_or(UndumpError)?));
        self.info_text = unescape(&toks.next().ok_or(UndumpError)?);
        self.rules = unescape(&toks.next().ok_or(UndumpError)?);
        self.parse_rules();
        Ok(())
    }
}

/// One external pin of a `CustomCompositeModel`.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtListEntry {
    pub name: String,
    pub node: i32,
    pub pos: i32,
    pub side: i32,
}

/// Port of `CustomCompositeModel`.
///
/// The nested element dump is kept as opaque text; subcircuits are not part of
/// this slice, so nothing expands it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct CustomCompositeModel {
    pub name: String,
    pub flags: i32,
    pub size_x: i32,
    pub size_y: i32,
    pub ext_list: Vec<ExtListEntry>,
    pub node_list: String,
    pub elm_dump: String,
    pub dumped: bool,
}

impl CustomCompositeModel {
    pub fn dump(&self) -> String {
        let mut s = format!(
            ". {} 0 {} {} {} ",
            escape(&self.name),
            self.size_x,
            self.size_y,
            self.ext_list.len()
        );
        for (i, e) in self.ext_list.iter().enumerate() {
            if i > 0 {
                s.push(' ');
            }
            s.push_str(&format!(
                "{} {} {} {}",
                escape(&e.name),
                e.node,
                e.pos,
                e.side
            ));
        }
        s.push_str(&format!(
            " {} {}",
            escape(&self.node_list),
            escape(&self.elm_dump)
        ));
        s
    }

    pub fn undump(&mut self, toks: &mut crate::parse::Tokens) -> UndumpResult {
        self.flags = toks.next_i32().ok_or(UndumpError)?;
        self.size_x = toks.next_i32().ok_or(UndumpError)?;
        self.size_y = toks.next_i32().ok_or(UndumpError)?;
        let ext_count = toks.next_i32().unwrap_or(0).max(0) as usize;
        self.ext_list.clear();
        for _ in 0..ext_count {
            let name = unescape(&toks.next().ok_or(UndumpError)?);
            let node = toks.next_i32().ok_or(UndumpError)?;
            let pos = toks.next_i32().ok_or(UndumpError)?;
            let side = toks.next_i32().ok_or(UndumpError)?;
            self.ext_list.push(ExtListEntry {
                name,
                node,
                pos,
                side,
            });
        }
        self.node_list = unescape(&toks.next().ok_or(UndumpError)?);
        self.elm_dump = unescape(&toks.next().ok_or(UndumpError)?);
        Ok(())
    }
}

/// The four named-model registries.
///
/// `BTreeMap` rather than `HashMap` so that iteration order is deterministic;
/// the original's hash order only ever affected the order of menu entries.
#[derive(Clone, Debug, Default)]
pub struct ModelStore {
    pub diode: BTreeMap<String, DiodeModel>,
    pub transistor: BTreeMap<String, TransistorModel>,
    pub custom_logic: BTreeMap<String, CustomLogicModel>,
    pub custom_composite: BTreeMap<String, CustomCompositeModel>,
}

impl ModelStore {
    /// Seeds the built-in models from `DiodeModel.createModelMap()` and
    /// `TransistorModel.createModelMap()`.
    pub fn new() -> Self {
        let mut s = ModelStore::default();
        add_diode(
            &mut s,
            "spice-default",
            DiodeModel::new_default(1e-14, 0.0, 1.0, 0.0, None),
        );
        add_diode(
            &mut s,
            "default",
            DiodeModel::new_default(1.7143528192808883e-7, 0.0, 2.0, 0.0, None),
        );
        add_diode(
            &mut s,
            "default-zener",
            DiodeModel::new_default(1.7143528192808883e-7, 0.0, 2.0, 5.6, None),
        );
        // old default LED with saturation current that is way too small
        // (causes numerical errors)
        add_diode(
            &mut s,
            "old-default-led",
            DiodeModel::new_default(2.2349907006671927e-18, 0.0, 2.0, 0.0, None),
        );
        add_diode(
            &mut s,
            "default-led",
            DiodeModel::new_default(93.2e-12, 0.042, 3.73, 0.0, None),
        );
        add_diode(
            &mut s,
            "1N5711",
            DiodeModel::new_default(315e-9, 2.8, 2.03, 70.0, Some("Schottky")),
        );
        add_diode(
            &mut s,
            "1N5712",
            DiodeModel::new_default(680e-12, 12.0, 1.003, 20.0, Some("Schottky")),
        );
        add_diode(
            &mut s,
            "1N34",
            DiodeModel::new_default(200e-12, 84e-3, 2.19, 60.0, Some("germanium")),
        );
        add_diode(
            &mut s,
            "1N4004",
            DiodeModel::new_default(18.8e-9, 28.6e-3, 2.0, 400.0, Some("general purpose")),
        );
        add_diode(
            &mut s,
            "1N4148",
            DiodeModel::new_default(4.352e-9, 0.6458, 1.906, 75.0, Some("switching")),
        );

        add_transistor(
            &mut s,
            "default",
            TransistorModel::new_default("default", 1e-13),
        );
        add_transistor(
            &mut s,
            "spice-default",
            TransistorModel::new_default("spice-default", 1e-16),
        );
        s
    }

    /// `DiodeModel.getModelWithName(name)` — creates a blank model on miss.
    pub fn diode_with_name(&mut self, name: &str) -> DiodeModel {
        if let Some(m) = self.diode.get(name) {
            return m.clone();
        }
        let mut m = DiodeModel::new_blank();
        m.name = name.to_string();
        self.diode.insert(name.to_string(), m.clone());
        m
    }

    /// `DiodeModel.getModelWithNameOrCopy(name, oldmodel)`.
    pub fn diode_with_name_or_copy(&mut self, name: &str, old: Option<&DiodeModel>) -> DiodeModel {
        if let Some(m) = self.diode.get(name) {
            return m.clone();
        }
        match old {
            None => {
                // The original logged "model not found" and fell back to the
                // default model.
                self.get_default_diode()
            }
            Some(o) => {
                let mut m = o.clone();
                m.name = name.to_string();
                self.diode.insert(name.to_string(), m.clone());
                m
            }
        }
    }

    /// `DiodeModel.getDefaultModel()`.
    pub fn get_default_diode(&mut self) -> DiodeModel {
        self.diode_with_name("default")
    }

    /// `DiodeModel.getModelWithParameters(fwdrop, zvoltage)`.
    ///
    /// Kept because it is what the pre-model-name file format encodes; the
    /// original warns that the resulting leakage currents can be far off.
    pub fn diode_with_parameters(&mut self, fwdrop: f64, zvoltage: f64) -> DiodeModel {
        const EMCOEF: f64 = 2.0;
        for m in self.diode.values() {
            if (m.fwdrop - fwdrop).abs() < 1e-8
                && m.series_resistance == 0.0
                && (m.breakdown_voltage - zvoltage).abs() < 1e-8
                && m.emission_coefficient == EMCOEF
            {
                return m.clone();
            }
        }
        let vscale = EMCOEF * VT;
        let vdcoef = 1.0 / vscale;
        let leakage = 1.0 / ((fwdrop * vdcoef).exp() - 1.0);
        let mut name = format!("fwdrop={fwdrop}");
        if zvoltage != 0.0 {
            name = format!("{name} zvoltage={zvoltage}");
        }
        let mut m = self.diode_with_name(&name);
        m.saturation_current = leakage;
        m.emission_coefficient = EMCOEF;
        m.breakdown_voltage = zvoltage;
        m.read_only = true;
        m.old_style = true;
        m.update_model();
        self.diode.insert(name, m.clone());
        m
    }

    /// `TransistorModel.getModelWithName(name)`.
    pub fn transistor_with_name(&mut self, name: &str) -> TransistorModel {
        if let Some(m) = self.transistor.get(name) {
            return m.clone();
        }
        let mut m = TransistorModel::new_blank();
        m.name = name.to_string();
        self.transistor.insert(name.to_string(), m.clone());
        m
    }

    /// `TransistorModel.getModelWithNameOrCopy(name, oldmodel)`.
    pub fn transistor_with_name_or_copy(
        &mut self,
        name: &str,
        old: Option<&TransistorModel>,
    ) -> TransistorModel {
        if let Some(m) = self.transistor.get(name) {
            return m.clone();
        }
        match old {
            None => self.get_default_transistor(),
            Some(o) => {
                let mut m = o.clone();
                m.name = name.to_string();
                self.transistor.insert(name.to_string(), m.clone());
                m
            }
        }
    }

    pub fn get_default_transistor(&mut self) -> TransistorModel {
        self.transistor_with_name("default")
    }

    /// `CustomLogicModel.getModelWithName(name)`.
    ///
    /// A miss creates the model with the default A/B inputs and C/D outputs,
    /// as the original did, and labels it after the requested name.
    pub fn custom_logic_with_name(&mut self, name: &str) -> CustomLogicModel {
        if let Some(m) = self.custom_logic.get(name) {
            return m.clone();
        }
        let mut m = CustomLogicModel::new_blank();
        m.name = name.to_string();
        m.info_text = if name == "default" {
            "custom logic".to_string()
        } else {
            name.to_string()
        };
        self.custom_logic.insert(name.to_string(), m.clone());
        m
    }

    /// `CustomLogicModel.getModelWithNameOrCopy(name, oldmodel)`.
    pub fn custom_logic_with_name_or_copy(
        &mut self,
        name: &str,
        old: Option<&CustomLogicModel>,
    ) -> CustomLogicModel {
        if let Some(m) = self.custom_logic.get(name) {
            return m.clone();
        }
        match old {
            None => self.custom_logic_with_name(name),
            Some(o) => {
                let mut m = o.clone();
                m.name = name.to_string();
                m.info_text = name.to_string();
                self.custom_logic.insert(name.to_string(), m.clone());
                m
            }
        }
    }

    /// `CustomCompositeModel.getModelWithName(name)`.
    pub fn custom_composite_with_name(&mut self, name: &str) -> CustomCompositeModel {
        if let Some(m) = self.custom_composite.get(name) {
            return m.clone();
        }
        let m = CustomCompositeModel {
            name: name.to_string(),
            ..Default::default()
        };
        self.custom_composite.insert(name.to_string(), m.clone());
        m
    }

    /// `DiodeModel.getModelList(zener)` — sorted by name, since `BTreeMap`
    /// iterates in order and the Java sorted the result.
    pub fn diode_list(&self, zener: bool) -> Vec<DiodeModel> {
        self.diode
            .values()
            .filter(|m| !zener || m.breakdown_voltage != 0.0)
            .cloned()
            .collect()
    }

    pub fn transistor_list(&self) -> Vec<TransistorModel> {
        self.transistor.values().cloned().collect()
    }

    /// `clearDumpedFlags()`.
    pub fn clear_dumped_flags(&mut self) {
        for m in self.diode.values_mut() {
            m.dumped = false;
        }
        for m in self.transistor.values_mut() {
            m.dumped = false;
        }
        for m in self.custom_logic.values_mut() {
            m.dumped = false;
        }
        for m in self.custom_composite.values_mut() {
            m.dumped = false;
        }
    }
}

fn add_diode(s: &mut ModelStore, name: &str, mut m: DiodeModel) {
    m.read_only = true;
    m.built_in = true;
    m.name = name.to_string();
    s.diode.insert(name.to_string(), m);
}

fn add_transistor(s: &mut ModelStore, name: &str, mut m: TransistorModel) {
    m.read_only = true;
    m.built_in = true;
    m.name = name.to_string();
    s.transistor.insert(name.to_string(), m);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_unescape_round_trips() {
        let cases = [
            "",
            "hello world",
            "a+b=c",
            "x#y&z",
            "back\\slash",
            "line\nbreak",
            "carriage\rreturn",
            "mixed \\ + = # & \n all",
            "\\\\",
            "\\n",
        ];
        for c in cases {
            let e = escape(c);
            assert_eq!(
                unescape(&e),
                c,
                "round trip failed for {c:?} (escaped {e:?})"
            );
        }
    }

    #[test]
    fn escape_is_the_documented_mapping() {
        assert_eq!(escape(""), "\\0");
        assert_eq!(escape("a b"), "a\\sb");
        assert_eq!(escape("a+b=c#d&e"), "a\\pb\\qc\\hd\\ae");
        assert_eq!(escape("\n"), "\\n");
        assert_eq!(escape("\r"), "\\r");
        // the backslash is escaped first
        assert_eq!(escape("\\"), "\\\\");
    }

    #[test]
    fn built_in_diode_models_match_the_java_table() {
        let s = ModelStore::new();
        assert_eq!(s.diode.len(), 10);
        let d = &s.diode["default"];
        assert_eq!(d.saturation_current, 1.7143528192808883e-7);
        assert!(d.built_in && d.read_only);
        assert_eq!(d.vscale, 2.0 * VT);
        assert_eq!(d.vdcoef, 1.0 / (2.0 * VT));
        let led = &s.diode["default-led"];
        assert_eq!(led.series_resistance, 0.042);
        assert_eq!(led.emission_coefficient, 3.73);
        assert_eq!(s.diode["1N4148"].breakdown_voltage, 75.0);
        assert_eq!(s.diode["1N5711"].description.as_deref(), Some("Schottky"));
    }

    #[test]
    fn diode_dump_round_trips() {
        let mut s = ModelStore::new();
        let mut m = s.diode_with_parameters(0.7, 0.0);
        m.name = "custom one".to_string();
        let line = m.dump();
        let mut toks = crate::parse::Tokens::new(&line);
        assert_eq!(toks.next_i32(), Some(34));
        let name = unescape(&toks.next().unwrap());
        assert_eq!(name, "custom one");
        let mut m2 = DiodeModel::new_blank();
        m2.undump(&mut toks).unwrap();
        m2.name = name;
        assert_eq!(m2.dump(), line);
        assert!((m2.fwdrop - m.fwdrop).abs() < 1e-12);
    }

    #[test]
    fn transistor_dump_round_trips() {
        let mut m = TransistorModel::new_default("default", 1e-13);
        m.name = "t one".to_string();
        let line = m.dump();
        let mut toks = crate::parse::Tokens::new(&line);
        assert_eq!(toks.next_i32(), Some(32));
        let name = unescape(&toks.next().unwrap());
        let mut m2 = TransistorModel::new_blank();
        m2.undump(&mut toks).unwrap();
        m2.name = name;
        assert_eq!(m2.dump(), line);
    }

    #[test]
    fn custom_logic_and_composite_round_trip() {
        let m = CustomLogicModel {
            name: "my logic".to_string(),
            rules: "A+B = C\nD = Q".to_string(),
            info_text: "some info".to_string(),
            ..CustomLogicModel::new_blank()
        };
        let line = m.dump();
        let mut toks = crate::parse::Tokens::new(&line);
        assert_eq!(toks.next().as_deref(), Some("!"));
        let mut m2 = CustomLogicModel::new_blank();
        m2.name = unescape(&toks.next().unwrap());
        m2.undump(&mut toks).unwrap();
        assert_eq!(m2.dump(), line);

        let c = CustomCompositeModel {
            name: "sub one".to_string(),
            size_x: 3,
            size_y: 2,
            ext_list: vec![ExtListEntry {
                name: "gnd".into(),
                node: 1,
                pos: 0,
                side: 0,
            }],
            node_list: "0 0".into(),
            elm_dump: "GroundElm 1".into(),
            ..Default::default()
        };
        let line = c.dump();
        let mut toks = crate::parse::Tokens::new(&line);
        assert_eq!(toks.next().as_deref(), Some("."));
        let mut c2 = CustomCompositeModel {
            name: unescape(&toks.next().unwrap()),
            ..Default::default()
        };
        c2.undump(&mut toks).unwrap();
        assert_eq!(c2.dump(), line);
    }

    /// A model with the given rule text, ready to parse.
    fn logic_model(inputs: &str, outputs: &str, rules: &str) -> CustomLogicModel {
        let mut m = CustomLogicModel::new_blank();
        m.inputs = list_to_array(inputs);
        m.outputs = list_to_array(outputs);
        m.rules = rules.to_string();
        m.parse_rules();
        m
    }

    #[test]
    fn parse_rules_normalises_like_the_original() {
        // Spaces are stripped, the text is lowercased, a repeated letter is
        // capitalised so the matcher compares instead of rebinding, `#` starts
        // a comment and `_` marks a tri-state output.
        let m = logic_model("A,B", "C,D", " 0 0 = 0 1 \nAB = Ba\n1? = _0\n#ignored\n");
        assert_eq!(m.rules_left, vec!["00", "ab", "1?"]);
        assert_eq!(m.rules_right, vec!["01", "ba", "_0"]);
        assert!(m.tri_state);
    }

    #[test]
    fn parse_rules_requires_the_right_shape() {
        // A left side shorter than the input count stops the parse, keeping the
        // lines accepted before it.
        let m = logic_model("A,B", "C,D", "00=00\n0=00\n11=11\n");
        assert_eq!(m.rules_left, vec!["00"]);
        // So does a right side of the wrong length.
        let m = logic_model("A,B", "C,D", "00=001\n");
        assert!(m.rules_left.is_empty());
        // A left side longer than inputs + outputs.
        let m = logic_model("A,B", "C,D", "00000=00\n");
        assert!(m.rules_left.is_empty());
        // Anything that is not a digit, `?`, `+`, `-` or a letter is an error.
        let m = logic_model("A,B", "C,D", "0*=00\n");
        assert!(m.rules_left.is_empty());
        // A line without exactly one `=` is an error too.
        let m = logic_model("A,B", "C,D", "0000\n");
        assert!(m.rules_left.is_empty());
    }

    #[test]
    fn parse_rules_accepts_a_left_side_covering_the_outputs() {
        // The original allowed the left side to be as long as inputs+outputs,
        // which is how feedback rules read their own outputs.
        let m = logic_model("A,B", "C,D", "00=00\n1001=10\n");
        assert_eq!(m.rules_left, vec!["00", "1001"]);
        assert!(!m.tri_state);
    }

    #[test]
    fn custom_logic_undump_parses_the_rules() {
        let mut m = CustomLogicModel::new_blank();
        m.name = "adder".to_string();
        m.rules = "00=00\n11=10\n".to_string();
        let line = m.dump();
        let mut toks = crate::parse::Tokens::new(&line);
        assert_eq!(toks.next().as_deref(), Some("!"));
        let mut m2 = CustomLogicModel::new_blank();
        m2.name = unescape(&toks.next().unwrap());
        m2.undump(&mut toks).unwrap();
        assert_eq!(m2.rules_left, vec!["00", "11"]);
        assert_eq!(m2.rules_right, vec!["00", "10"]);
        assert_eq!(m2.dump(), line);
    }

    #[test]
    fn custom_logic_lookup_creates_a_default_model() {
        // `getModelWithName` invented a model with A,B inputs and C,D outputs
        // for an unknown name rather than failing.
        let mut s = ModelStore::new();
        let m = s.custom_logic_with_name("nope");
        assert_eq!(m.inputs, vec!["A", "B"]);
        assert_eq!(m.outputs, vec!["C", "D"]);
        assert_eq!(m.info_text, "nope");
        assert!(s.custom_logic.contains_key("nope"));
        // The second lookup returns the same model, not a fresh one.
        let m2 = s.custom_logic_with_name("nope");
        assert_eq!(m2.name, "nope");
        // "default" is labelled differently, as in the original.
        assert_eq!(
            s.custom_logic_with_name("default").info_text,
            "custom logic"
        );
    }
}
