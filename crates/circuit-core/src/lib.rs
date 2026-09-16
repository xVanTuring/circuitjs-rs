//! # circuit-core
//!
//! A platform-independent port of the [CircuitJS1] circuit simulator core.
//!
//! The crate contains *only* simulation and document logic — no windowing,
//! no canvas, no DOM, no threading. Everything a GUI needs is exposed as
//! plain data ([`draw::DisplayList`] for rendering, [`elm::EditInfo`] for
//! generated edit dialogs, [`Simulator::get_info`] for the info panel), so
//! the same core drives a wasm/Canvas front-end, a Swift/AppKit front-end,
//! or a headless test harness.
//!
//! [CircuitJS1]: https://github.com/pfalstad/circuitjs1
//!
//! ## Layout
//!
//! | module | contents |
//! |---|---|
//! | [`geom`] | integer `Point`/`Rect` used for both geometry *and* connectivity |
//! | [`draw`] | resolution-independent draw command buffer + text metrics |
//! | [`units`] | CircuitJS1's number formatting (`2.2kΩ`, `5 mV`, ...) |
//! | [`matrix`] | dense MNA matrix with the original Crout LU factorisation |
//! | [`elm`] | the [`elm::Elm`] trait and every element implementation |
//! | [`i2c`] | the transaction-level I²C bus two wired elements talk over |
//! | [`sim`] | node analysis, matrix stamping, the time-stepping loop |
//! | [`parse`] | the CircuitJS1 text format (`.txt` save files, `cct=` URLs) |
//! | [`models`] | named diode/transistor/logic/subcircuit model registries |
//! | [`expr`] | the expression evaluator used by controlled sources |
//! | [`scope`] | oscilloscope plot buffers, FFT, and scope rendering |
//!
//! ## Licensing
//!
//! This is a derivative work of CircuitJS1, which is GPL-2.0-or-later.
//! See `COPYING.txt` in the repository root.

pub mod avr;
pub mod color;
pub mod draw;
pub mod editor;
pub mod elm;
pub mod expr;
pub mod geom;
pub mod i2c;
pub mod matrix;
pub mod models;
pub mod parse;
pub mod pin_device;
pub mod pin_trace;
pub mod rng;
pub mod scope;
pub mod sim;
pub mod units;

pub use color::Color;
pub use elm::{Elm, ElmKind, EditInfo};
pub use geom::{Point, Rect};
pub use rng::Rng;
pub use sim::{Simulator, State, RC_NO_CENTER, RC_RETAIN, RC_SUBCIRCUITS};

/// Version of the simulator core, reported by GUIs and written to dumps of
/// the Java original's `versionString` slot.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
