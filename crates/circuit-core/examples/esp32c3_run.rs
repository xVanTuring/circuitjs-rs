// SPDX-License-Identifier: GPL-2.0-or-later
//! Run an ESP32-C3 flash image headless and report what it did: console
//! output, where the program counter ended up, why the core stopped, and
//! which peripheral registers the firmware touched that have no model yet.
//!
//! ```text
//! cargo run --release -p circuit-core --example esp32c3_run -- <merged.bin> [ms]
//! ```
//!
//! `merged.bin` is the whole flash from offset 0, as `arduino-cli compile`
//! writes it next to the sketch (`<sketch>.ino.merged.bin`).

use circuit_core::esp32c3::{Esp32c3, TICKS_PER_SECOND};

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: esp32c3_run <merged.bin> [ms]");
        std::process::exit(2);
    };
    let ms: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(1000);
    let image = std::fs::read(&path).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        std::process::exit(2);
    });
    let mut soc = Esp32c3::new();
    match soc.load_flash(&image) {
        Ok(app) => eprintln!("entry {:#010x}, {} segments", app.entry, app.segments.len()),
        Err(e) => {
            eprintln!("boot: {e}");
            std::process::exit(1);
        }
    }
    let tick_ms = TICKS_PER_SECOND / 1000;
    let started = std::time::Instant::now();
    let mut last_pc = 0;
    let mut same = 0;
    for t in 0..ms {
        soc.run(tick_ms);
        let out = soc.take_console();
        if !out.is_empty() {
            print!("{}", String::from_utf8_lossy(&out));
        }
        if let Some(h) = soc.halt() {
            eprintln!("\n[{t} ms] halted: {h}");
            break;
        }
        let pc = soc.hart.pc;
        same = if pc == last_pc { same + 1 } else { 0 };
        last_pc = pc;
        if same == 50 {
            eprintln!("\n[{t} ms] pc stuck at {pc:#010x}");
        }
    }
    let wall = started.elapsed().as_secs_f64();
    eprintln!(
        "\npc {:#010x} ra {:#010x} sp {:#010x}  ({:.1} simulated s in {wall:.2} s)",
        soc.hart.pc,
        soc.hart.x(1),
        soc.hart.x(2),
        soc.bus.now as f64 / TICKS_PER_SECOND as f64,
    );
    let mut regs: Vec<_> = soc.bus.unmodelled().iter().collect();
    regs.sort_by_key(|(addr, _)| **addr);
    eprintln!("unmodelled registers ({}):", regs.len());
    for (addr, u) in regs {
        eprintln!(
            "  {addr:#010x}  reads {:>8}  writes {:>6}  last {:#010x}",
            u.reads, u.writes, u.last_write
        );
    }
}
