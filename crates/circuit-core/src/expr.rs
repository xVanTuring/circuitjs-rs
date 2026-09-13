// SPDX-License-Identifier: GPL-2.0-or-later
//! The expression evaluator used by controlled sources — a port of CircuitJS1's
//! `Expr`/`ExprParser` (Copyright (C) Paul Falstad and Iain Sharp).
//!
//! The Java original carried the parse tree in the same object that evaluated
//! it and reported syntax errors through a mutable `err` flag. [`Expr::parse`]
//! returns a `Result` instead; the grammar and operator set are unchanged.
//!
//! One quirk is load bearing: the parser lowercases the source before scanning,
//! so variable names are case insensitive and the constants are written `pi`
//! and `e`. `e` is *not* a keyword — it is the fifth element of the variable
//! array, which [`ExprState::new`] pre-loads with Euler's number, exactly as
//! the Java `ExprState` constructor did.

/// Node kinds, numbered as in `Expr.java` so that the `type >= E_A` test for
/// user variables keeps working. `E_R` is kept for numbering fidelity even
/// though no grammar rule produces it.
#[allow(dead_code)]
mod t {
    pub const E_ADD: i32 = 1;
    pub const E_SUB: i32 = 2;
    pub const E_T: i32 = 3;
    pub const E_VAL: i32 = 6;
    pub const E_MUL: i32 = 7;
    pub const E_DIV: i32 = 8;
    pub const E_POW: i32 = 9;
    pub const E_UMINUS: i32 = 10;
    pub const E_SIN: i32 = 11;
    pub const E_COS: i32 = 12;
    pub const E_ABS: i32 = 13;
    pub const E_EXP: i32 = 14;
    pub const E_LOG: i32 = 15;
    pub const E_SQRT: i32 = 16;
    pub const E_TAN: i32 = 17;
    pub const E_R: i32 = 18;
    pub const E_MAX: i32 = 19;
    pub const E_MIN: i32 = 20;
    pub const E_CLAMP: i32 = 21;
    pub const E_PWL: i32 = 22;
    pub const E_TRIANGLE: i32 = 23;
    pub const E_SAWTOOTH: i32 = 24;
    pub const E_MOD: i32 = 25;
    pub const E_STEP: i32 = 26;
    pub const E_SELECT: i32 = 27;
    pub const E_PWR: i32 = 28;
    pub const E_PWRS: i32 = 29;
    pub const E_A: i32 = 30;
}

/// Variables visible to an expression.
///
/// `values[0..9]` are the variables `a` through `i`; `t` is the simulation
/// time. Slot 4 (`e`) starts out as Euler's number.
#[derive(Clone, Debug)]
pub struct ExprState {
    pub values: [f64; 9],
    pub t: f64,
}

impl Default for ExprState {
    fn default() -> Self {
        Self::new()
    }
}

impl ExprState {
    pub fn new() -> Self {
        let mut values = [0.0; 9];
        values[4] = std::f64::consts::E;
        ExprState { values, t: 0.0 }
    }

    pub fn get_var(&self, c: char) -> f64 {
        let i = (c as u32).wrapping_sub('a' as u32) as usize;
        if i < 9 {
            self.values[i]
        } else {
            0.0
        }
    }

    pub fn set_var(&mut self, c: char, v: f64) {
        let i = (c as u32).wrapping_sub('a' as u32) as usize;
        if i < 9 {
            self.values[i] = v;
        }
    }
}

/// One node of the parsed expression tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    children: Vec<Expr>,
    value: f64,
    typ: i32,
}

impl Expr {
    fn node(e1: Expr, e2: Option<Expr>, typ: i32) -> Expr {
        let mut children = vec![e1];
        if let Some(e) = e2 {
            children.push(e);
        }
        Expr {
            children,
            value: 0.0,
            typ,
        }
    }

    fn constant(v: f64) -> Expr {
        Expr {
            children: Vec::new(),
            value: v,
            typ: t::E_VAL,
        }
    }

    fn leaf(typ: i32) -> Expr {
        Expr {
            children: Vec::new(),
            value: 0.0,
            typ,
        }
    }

    fn arg(&mut self, i: usize, es: &mut ExprState) -> f64 {
        match self.children.get_mut(i) {
            Some(e) => e.eval(es),
            None => 0.0,
        }
    }

    /// Port of `Expr.eval`.
    pub fn eval(&mut self, es: &mut ExprState) -> f64 {
        match self.typ {
            t::E_ADD => self.arg(0, es) + self.arg(1, es),
            t::E_SUB => self.arg(0, es) - self.arg(1, es),
            t::E_MUL => self.arg(0, es) * self.arg(1, es),
            t::E_DIV => self.arg(0, es) / self.arg(1, es),
            t::E_POW => self.arg(0, es).powf(self.arg(1, es)),
            t::E_UMINUS => -self.arg(0, es),
            t::E_VAL => self.value,
            t::E_T => es.t,
            t::E_SIN => self.arg(0, es).sin(),
            t::E_COS => self.arg(0, es).cos(),
            t::E_ABS => self.arg(0, es).abs(),
            t::E_EXP => self.arg(0, es).exp(),
            t::E_LOG => self.arg(0, es).ln(),
            t::E_SQRT => self.arg(0, es).sqrt(),
            t::E_TAN => self.arg(0, es).tan(),
            t::E_MIN => {
                let mut x = self.arg(0, es);
                for i in 1..self.children.len() {
                    x = x.min(self.arg(i, es));
                }
                x
            }
            t::E_MAX => {
                let mut x = self.arg(0, es);
                for i in 1..self.children.len() {
                    x = x.max(self.arg(i, es));
                }
                x
            }
            t::E_CLAMP => {
                let x = self.arg(0, es);
                x.max(self.arg(1, es)).min(self.arg(2, es))
            }
            t::E_STEP => {
                let x = self.arg(0, es);
                if self.children.len() < 2 {
                    return if x < 0.0 { 0.0 } else { 1.0 };
                }
                let r = self.arg(1, es);
                if x > r || x < 0.0 {
                    0.0
                } else {
                    1.0
                }
            }
            t::E_SELECT => {
                let x = self.arg(0, es);
                self.arg(if x > 0.0 { 2 } else { 1 }, es)
            }
            t::E_TRIANGLE => {
                let x = posmod(self.arg(0, es), std::f64::consts::PI * 2.0) / std::f64::consts::PI;
                if x < 1.0 {
                    -1.0 + x * 2.0
                } else {
                    3.0 - x * 2.0
                }
            }
            t::E_SAWTOOTH => {
                posmod(self.arg(0, es), std::f64::consts::PI * 2.0) / std::f64::consts::PI - 1.0
            }
            t::E_MOD => self.arg(0, es) % self.arg(1, es),
            t::E_PWL => self.pwl(es),
            t::E_PWR => self.arg(0, es).abs().powf(self.arg(1, es)),
            t::E_PWRS => {
                let x = self.arg(0, es);
                if x < 0.0 {
                    -(-x).powf(self.arg(1, es))
                } else {
                    x.powf(self.arg(1, es))
                }
            }
            _ => {
                if self.typ >= t::E_A {
                    let i = (self.typ - t::E_A) as usize;
                    if i < 9 {
                        return es.values[i];
                    }
                }
                // The original printed "unknown" and returned 0.
                0.0
            }
        }
    }

    fn pwl(&mut self, es: &mut ExprState) -> f64 {
        let x = self.arg(0, es);
        let x0 = self.arg(1, es);
        let y0 = self.arg(2, es);
        if x < x0 {
            return y0;
        }
        let x1 = self.arg(3, es);
        let y1 = self.arg(4, es);
        let mut i = 5usize;
        if self.children.len() < 5 {
            return y1;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (x0, y0, x1, y1);
        loop {
            if x < x1 {
                return y0 + (x - x0) * (y1 - y0) / (x1 - x0);
            }
            if i + 1 >= self.children.len() {
                break;
            }
            x0 = x1;
            y0 = y1;
            x1 = self.arg(i, es);
            y1 = self.arg(i + 1, es);
            i += 2;
        }
        y1
    }

    /// Parse `s` with the original grammar. Errors are reported the first time
    /// the parser sees something it cannot consume.
    pub fn parse(s: &str) -> Result<Expr, String> {
        let mut p = ExprParser::new(s);
        let e = p.parse_expression();
        if p.err {
            Err(p.errmsg)
        } else {
            Ok(e)
        }
    }
}

/// Java's `%` for doubles, which floors towards negative infinity.
fn posmod(x: f64, y: f64) -> f64 {
    let r = x % y;
    if r >= 0.0 {
        r
    } else {
        r + y
    }
}

struct ExprParser {
    text: Vec<char>,
    token: String,
    pos: usize,
    err: bool,
    errmsg: String,
}

impl ExprParser {
    fn new(s: &str) -> Self {
        let mut p = ExprParser {
            text: s.to_lowercase().chars().collect(),
            token: String::new(),
            pos: 0,
            err: false,
            errmsg: String::new(),
        };
        p.get_token();
        p
    }

    /// Port of `getToken`. Note that it only ever advances on failure, so a
    /// malformed character becomes a one-character token and the parse then
    /// fails cleanly rather than looping.
    fn get_token(&mut self) {
        let tlen = self.text.len();
        while self.pos < tlen && self.text[self.pos] == ' ' {
            self.pos += 1;
        }
        if self.pos == tlen {
            self.token.clear();
            return;
        }
        let start = self.pos;
        let c = self.text[start];
        let mut i = start;
        if c.is_ascii_digit() || c == '.' {
            while i != tlen {
                if self.text[i] == 'e' || self.text[i] == 'E' {
                    i += 1;
                    if i < tlen && (self.text[i] == '+' || self.text[i] == '-') {
                        i += 1;
                    }
                }
                if i >= tlen {
                    break;
                }
                let d = self.text[i];
                if !(d.is_ascii_digit() || d == '.') {
                    break;
                }
                i += 1;
            }
        } else if c.is_ascii_lowercase() {
            while i != tlen && self.text[i].is_ascii_lowercase() {
                i += 1;
            }
        } else {
            i += 1;
        }
        self.token = self.text[start..i].iter().collect();
        self.pos = i;
    }

    fn skip(&mut self, s: &str) -> bool {
        if self.token != s {
            return false;
        }
        self.get_token();
        true
    }

    fn skip_or_error(&mut self, s: &str) {
        if !self.skip(s) {
            self.err = true;
            if self.errmsg.is_empty() {
                self.errmsg = format!("expected '{s}', found '{}'", self.token);
            }
        }
    }

    fn parse_expression(&mut self) -> Expr {
        if self.token.is_empty() {
            return Expr::constant(0.0);
        }
        let e = self.parse();
        if !self.token.is_empty() {
            self.err = true;
            if self.errmsg.is_empty() {
                self.errmsg = format!("trailing token '{}'", self.token);
            }
        }
        e
    }

    fn parse(&mut self) -> Expr {
        let mut e = self.parse_mult();
        loop {
            if self.skip("+") {
                let r = self.parse_mult();
                e = Expr::node(e, Some(r), t::E_ADD);
            } else if self.skip("-") {
                let r = self.parse_mult();
                e = Expr::node(e, Some(r), t::E_SUB);
            } else {
                break;
            }
        }
        e
    }

    fn parse_mult(&mut self) -> Expr {
        let mut e = self.parse_uminus();
        loop {
            if self.skip("*") {
                let r = self.parse_uminus();
                e = Expr::node(e, Some(r), t::E_MUL);
            } else if self.skip("/") {
                let r = self.parse_uminus();
                e = Expr::node(e, Some(r), t::E_DIV);
            } else {
                break;
            }
        }
        e
    }

    fn parse_uminus(&mut self) -> Expr {
        self.skip("+");
        if self.skip("-") {
            let e = self.parse_pow();
            return Expr::node(e, None, t::E_UMINUS);
        }
        self.parse_pow()
    }

    fn parse_pow(&mut self) -> Expr {
        let mut e = self.parse_term();
        while self.skip("^") {
            let r = self.parse_term();
            e = Expr::node(e, Some(r), t::E_POW);
        }
        e
    }

    fn parse_func(&mut self, typ: i32) -> Expr {
        self.skip_or_error("(");
        let e = self.parse();
        self.skip_or_error(")");
        Expr::node(e, None, typ)
    }

    fn parse_func_multi(&mut self, typ: i32, min_args: usize, max_args: usize) -> Expr {
        let mut args = 1usize;
        self.skip_or_error("(");
        let e1 = self.parse();
        let mut e = Expr::node(e1, None, typ);
        while self.skip(",") {
            let enext = self.parse();
            e.children.push(enext);
            args += 1;
        }
        self.skip_or_error(")");
        if args < min_args || args > max_args {
            self.err = true;
            if self.errmsg.is_empty() {
                self.errmsg = format!("{args} arguments is out of range");
            }
        }
        e
    }

    fn parse_term(&mut self) -> Expr {
        if self.skip("(") {
            let e = self.parse();
            self.skip_or_error(")");
            return e;
        }
        if self.skip("t") {
            return Expr::leaf(t::E_T);
        }
        if self.token.len() == 1 {
            let c = self.token.chars().next().unwrap();
            if ('a'..='i').contains(&c) {
                self.get_token();
                return Expr::leaf(t::E_A + (c as i32 - 'a' as i32));
            }
        }
        if self.skip("pi") {
            return Expr::constant(std::f64::consts::PI);
        }
        if self.skip("sin") {
            return self.parse_func(t::E_SIN);
        }
        if self.skip("cos") {
            return self.parse_func(t::E_COS);
        }
        if self.skip("abs") {
            return self.parse_func(t::E_ABS);
        }
        if self.skip("exp") {
            return self.parse_func(t::E_EXP);
        }
        if self.skip("log") {
            return self.parse_func(t::E_LOG);
        }
        if self.skip("sqrt") {
            return self.parse_func(t::E_SQRT);
        }
        if self.skip("tan") {
            return self.parse_func(t::E_TAN);
        }
        if self.skip("tri") {
            return self.parse_func(t::E_TRIANGLE);
        }
        if self.skip("saw") {
            return self.parse_func(t::E_SAWTOOTH);
        }
        if self.skip("min") {
            return self.parse_func_multi(t::E_MIN, 2, 1000);
        }
        if self.skip("max") {
            return self.parse_func_multi(t::E_MAX, 2, 1000);
        }
        if self.skip("pwl") {
            return self.parse_func_multi(t::E_PWL, 2, 1000);
        }
        if self.skip("mod") {
            return self.parse_func_multi(t::E_MOD, 2, 2);
        }
        if self.skip("step") {
            return self.parse_func_multi(t::E_STEP, 1, 2);
        }
        if self.skip("select") {
            return self.parse_func_multi(t::E_SELECT, 3, 3);
        }
        if self.skip("clamp") {
            return self.parse_func_multi(t::E_CLAMP, 3, 3);
        }
        if self.skip("pwr") {
            return self.parse_func_multi(t::E_PWR, 2, 2);
        }
        if self.skip("pwrs") {
            return self.parse_func_multi(t::E_PWRS, 2, 2);
        }
        match self.token.parse::<f64>() {
            Ok(v) => {
                self.get_token();
                Expr::constant(v)
            }
            Err(_) => {
                self.err = true;
                if self.errmsg.is_empty() {
                    self.errmsg = format!("unrecognized token: '{}'", self.token);
                }
                self.get_token();
                Expr::constant(0.0)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(s: &str) -> f64 {
        let mut e = Expr::parse(s).unwrap_or_else(|err| panic!("parse {s}: {err}"));
        e.eval(&mut ExprState::new())
    }

    #[test]
    fn arithmetic_precedence() {
        assert_eq!(ev("1+2*3"), 7.0);
        assert_eq!(ev("(1+2)*3"), 9.0);
        assert_eq!(ev("2+3-4"), 1.0);
        assert_eq!(ev("8/2/2"), 2.0);
        assert_eq!(ev("2^3^2"), 64.0); // left associative, as in the original
        assert_eq!(ev("-2^2"), -4.0); // uminus binds looser than ^
        assert_eq!(ev("-3+1"), -2.0);
        assert_eq!(ev("+5"), 5.0);
    }

    #[test]
    fn functions() {
        assert!((ev("sin(0)")).abs() < 1e-12);
        assert!((ev("cos(0)") - 1.0).abs() < 1e-12);
        assert!((ev("sqrt(16)") - 4.0).abs() < 1e-12);
        assert!((ev("abs(-3)") - 3.0).abs() < 1e-12);
        assert!((ev("exp(0)") - 1.0).abs() < 1e-12);
        assert!((ev("log(e)") - 1.0).abs() < 1e-12);
        assert_eq!(ev("min(3,1,2)"), 1.0);
        assert_eq!(ev("max(3,1,2)"), 3.0);
        assert_eq!(ev("clamp(5,0,3)"), 3.0);
        assert_eq!(ev("mod(7,3)"), 1.0);
        assert_eq!(ev("step(-1)"), 0.0);
        assert_eq!(ev("step(1)"), 1.0);
        assert_eq!(ev("step(5,3)"), 0.0);
        assert_eq!(ev("select(1,10,20)"), 20.0);
        assert_eq!(ev("select(-1,10,20)"), 10.0);
        assert_eq!(ev("pwr(-2,2)"), 4.0);
        assert_eq!(ev("pwrs(-2,3)"), -8.0);
    }

    #[test]
    fn constants_and_variables() {
        assert!((ev("pi") - std::f64::consts::PI).abs() < 1e-12);
        assert!((ev("e") - std::f64::consts::E).abs() < 1e-12);
        let mut e = Expr::parse("a*2+b").unwrap();
        let mut st = ExprState::new();
        st.set_var('a', 3.0);
        st.set_var('b', 4.0);
        assert_eq!(e.eval(&mut st), 10.0);
        // 't' is the simulation time
        let mut e = Expr::parse("t*2").unwrap();
        st.t = 1.5;
        assert_eq!(e.eval(&mut st), 3.0);
    }

    #[test]
    fn time_varying_functions() {
        // triangle and sawtooth sweep over one period
        let mut e = Expr::parse("tri(t)").unwrap();
        let mut st = ExprState::new();
        st.t = 0.0;
        assert!((e.eval(&mut st) + 1.0).abs() < 1e-12);
        st.t = std::f64::consts::PI / 2.0;
        assert!(e.eval(&mut st).abs() < 1e-12);
        st.t = std::f64::consts::PI;
        assert!((e.eval(&mut st) - 1.0).abs() < 1e-12);

        let mut e = Expr::parse("saw(t)").unwrap();
        st.t = 0.0;
        assert!((e.eval(&mut st) + 1.0).abs() < 1e-12);
        st.t = std::f64::consts::PI;
        assert!(e.eval(&mut st).abs() < 1e-12);
    }

    #[test]
    fn syntax_errors_are_reported() {
        assert!(Expr::parse("1+").is_err());
        assert!(Expr::parse("1+2)").is_err());
        assert!(Expr::parse("@").is_err());
        assert!(Expr::parse("sin(1").is_err());
        assert!(Expr::parse("clamp(1,2)").is_err());
        assert!(Expr::parse("").is_ok());
    }

    #[test]
    fn case_is_ignored() {
        assert_eq!(ev("SIN(0)+ABS(1)"), 1.0);
    }
}
