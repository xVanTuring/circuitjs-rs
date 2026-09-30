// SPDX-License-Identifier: GPL-2.0-or-later
//! Run a Raspberry Pi Pico (RP2040) firmware headless and report what it
//! did: console output, where the program counter ended up, why the core
//! stopped, how the pins changed, and which peripheral registers the
//! firmware touched that have no model yet.
//!
//! ```text
//! cargo run --release -p circuit-core --example pico_run -- <sketch.uf2|.bin> [ms] [--calls N] [--trace N]
//! ```
//!
//! `ms` is firmware time. `--calls N` steps one instruction at a time and
//! prints the last N function calls (`BL`/`BLX` targets with their return
//! addresses) when the run ends — feed them to
//! `arm-none-eabi-addr2line -f -e <sketch>.ino.elf`. `--trace N` prints the
//! last N program counters instead. `--level PIN 0|1` presents a level on
//! a pin from the start.

use circuit_core::rp2040::{uf2, PadChange, Rp2040};
use std::collections::{BTreeMap, VecDeque};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: pico_run <sketch.uf2|.bin> [ms] [--calls N] [--trace N]");
        std::process::exit(2);
    };
    let ms: u64 = args
        .get(1)
        .filter(|s| !s.starts_with("--"))
        .and_then(|s| s.parse().ok())
        .unwrap_or(1000);
    let flag = |name: &str, k: usize| -> Option<u64> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1 + k))
            .and_then(|s| s.parse().ok())
    };
    let calls = flag("--calls", 0).unwrap_or(0) as usize;
    let trace = flag("--trace", 0).unwrap_or(0) as usize;
    let bytes = std::fs::read(path).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        std::process::exit(2);
    });
    let flash = uf2::flash_from_upload(&bytes).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        std::process::exit(2);
    });
    let mut chip = Rp2040::new();
    if let Err(e) = chip.load_flash(&flash) {
        eprintln!("boot: {e}");
        std::process::exit(1);
    }
    if let (Some(pin), Some(level)) = (flag("--level", 0), flag("--level", 1)) {
        chip.set_pad_levels((level as u32 & 1) << pin);
    }
    // `--volts N V`: V volts on ADC input N (GP26 + N).
    let volts_at = |k: usize| -> Option<f64> {
        args.iter()
            .position(|a| a == "--volts")
            .and_then(|i| args.get(i + 1 + k))
            .and_then(|s| s.parse().ok())
    };
    if let (Some(n), Some(v)) = (volts_at(0), volts_at(1)) {
        let mut volts = [0.0; 4];
        volts[(n as usize).min(3)] = v;
        chip.set_adc_volts(volts);
    }
    // `--input TEXT`: typed into the console after 100 ms.
    let input = args
        .iter()
        .position(|a| a == "--input")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let mut pad_changes: BTreeMap<usize, Vec<PadChange>> = BTreeMap::new();
    let started = std::time::Instant::now();
    let mut recent_calls: VecDeque<(u32, u32)> = VecDeque::new();
    let mut recent_pcs: VecDeque<u32> = VecDeque::new();
    let mut last_pc = 0;
    let mut same = 0;
    for t in 0..ms {
        let target_us = (t + 1) * 1000;
        while chip.bus.micros() < target_us {
            if calls > 0 || trace > 0 {
                let before = chip.core.pc();
                chip.run(1);
                let pc = chip.core.pc();
                let lr = chip.core.r[14];
                if trace > 0 && pc != before {
                    recent_pcs.push_back(pc);
                    if recent_pcs.len() > trace {
                        recent_pcs.pop_front();
                    }
                }
                if calls > 0 && pc != before && (lr == before + 5 || lr == before + 3) {
                    recent_calls.push_back((pc, lr));
                    if recent_calls.len() > calls {
                        recent_calls.pop_front();
                    }
                }
            } else {
                // A millisecond at the current clock, or what is left of it.
                let hz = chip.clk_sys_hz();
                let left = target_us - chip.bus.micros();
                chip.run((left * hz / 1_000_000).max(1));
            }
            if chip.halt().is_some() {
                break;
            }
        }
        for c in chip.take_pad_changes() {
            pad_changes.entry(c.pad).or_default().push(c);
        }
        let out = chip.take_console();
        if !out.is_empty() {
            print!("{}", String::from_utf8_lossy(&out));
        }
        if t == 100 {
            if let Some(text) = &input {
                chip.console_input(text.as_bytes());
            }
        }
        if let Some(h) = chip.halt() {
            eprintln!("\n[{t} ms] halted: {h}");
            break;
        }
        let pc = chip.core.pc();
        same = if pc == last_pc { same + 1 } else { 0 };
        last_pc = pc;
        if same == 50 {
            eprintln!("\n[{t} ms] pc stuck at {pc:#010x}");
        }
    }
    let wall = started.elapsed().as_secs_f64();
    let retired = chip.core.retired;
    eprintln!(
        "\nran {:.3} s of firmware time in {wall:.3} s: {retired} instructions ({:.1} M/s), clk_sys {} Hz",
        chip.bus.micros() as f64 / 1e6,
        retired as f64 / wall / 1e6,
        chip.clk_sys_hz()
    );
    eprintln!(
        "pc {:#010x} lr {:#010x} sp {:#010x} ipsr {} wait {:?}",
        chip.core.pc(),
        chip.core.r[14],
        chip.core.r[13],
        chip.core.ipsr(),
        chip.core.wait
    );
    for (pin, list) in &pad_changes {
        let first: Vec<String> = list
            .iter()
            .take(4)
            .map(|c| format!("{:?}@{:.3}ms", c.drive, c.tick as f64 * 1e-6))
            .collect();
        eprintln!("GP{pin}: {} changes, first {}", list.len(), first.join(" "));
    }
    if !recent_calls.is_empty() {
        eprintln!("last calls (target, return):");
        for (pc, lr) in &recent_calls {
            eprintln!("  {pc:#010x} from {lr:#010x}");
        }
    }
    if !recent_pcs.is_empty() {
        let list: Vec<String> = recent_pcs.iter().map(|p| format!("{p:08x}")).collect();
        eprintln!("last pcs: {}", list.join(" "));
    }
    let unmodelled = chip.bus.unmodelled();
    if !unmodelled.is_empty() {
        eprintln!("unmodelled registers:");
        for (reg, u) in unmodelled {
            eprintln!(
                "  {reg:#010x}: {} reads, {} writes (last {:#x})",
                u.reads, u.writes, u.last_write
            );
        }
    }
}
