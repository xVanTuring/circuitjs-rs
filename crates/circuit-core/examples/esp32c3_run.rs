// SPDX-License-Identifier: GPL-2.0-or-later
//! Run an ESP32-C3 flash image headless and report what it did: console
//! output, where the program counter ended up, why the core stopped, and
//! which peripheral registers the firmware touched that have no model yet.
//!
//! ```text
//! cargo run --release -p circuit-core --example esp32c3_run -- <merged.bin> [ms] [--calls N]
//! ```
//!
//! `merged.bin` is the whole flash from offset 0, as `arduino-cli compile`
//! writes it next to the sketch (`<sketch>.ino.merged.bin`). `--calls N`
//! steps one instruction at a time and prints the last N function calls
//! (target and return address) when the run ends — feed the addresses to
//! `riscv32-esp-elf-addr2line -f -e <sketch>.ino.elf`. `--volts PAD V` puts
//! `V` volts on GPIO`PAD` (0..5) for the ADC. At the end the run lists how
//! often each pad's drive changed, with the first few changes.

use circuit_core::esp32c3::{Esp32c3, PadChange, TICKS_PER_SECOND};
use std::collections::{BTreeMap, VecDeque};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: esp32c3_run <merged.bin> [ms] [--calls N]");
        std::process::exit(2);
    };
    let ms: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1000);
    let flag = |name: &str, k: usize| -> Option<u64> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1 + k))
            .and_then(|s| s.parse().ok())
    };
    let calls = flag("--calls", 0).unwrap_or(0) as usize;
    // `--window FROM TO`: print every call made between those milliseconds.
    let window = flag("--window", 0).zip(flag("--window", 1));
    let calls = if window.is_some() {
        calls.max(1)
    } else {
        calls
    };
    let image = std::fs::read(path).unwrap_or_else(|e| {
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
    if let Some(i) = args.iter().position(|a| a == "--volts") {
        let pad: Option<usize> = args.get(i + 1).and_then(|s| s.parse().ok());
        let volts: Option<f64> = args.get(i + 2).and_then(|s| s.parse().ok());
        if let (Some(pad @ 0..=5), Some(v)) = (pad, volts) {
            let mut pads = [0.0; 6];
            pads[pad] = v;
            soc.set_pad_voltages(pads);
        }
    }
    let mut pad_changes: BTreeMap<usize, Vec<PadChange>> = BTreeMap::new();
    let tick_ms = TICKS_PER_SECOND / 1000;
    let started = std::time::Instant::now();
    let mut last_pc = 0;
    let mut same = 0;
    let mut recent: VecDeque<(u32, u32)> = VecDeque::new();
    'run: for t in 0..ms {
        if calls > 0 {
            let end = soc.bus.now + tick_ms;
            while soc.bus.now < end {
                let before = soc.hart.pc;
                soc.run(1);
                let pc = soc.hart.pc;
                let ra = soc.hart.x(1);
                // A call lands somewhere new with ra pointing just past the
                // instruction that jumped.
                if pc != before && (ra == before + 4 || ra == before + 2) {
                    if let Some((from, to)) = window {
                        let now_ms = soc.bus.now / tick_ms;
                        if (from..to).contains(&now_ms) {
                            println!("  {:>12} call {pc:#010x} from {before:#010x}", soc.bus.now);
                        }
                    }
                    recent.push_back((pc, ra));
                    if recent.len() > calls {
                        recent.pop_front();
                    }
                }
                if soc.halt().is_some() {
                    break;
                }
            }
        } else {
            soc.run(tick_ms);
        }
        let out = soc.take_console();
        if !out.is_empty() {
            print!("{}", String::from_utf8_lossy(&out));
        }
        for c in soc.take_pad_changes() {
            pad_changes.entry(c.pad).or_default().push(c);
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
            if calls > 0 && window.is_none() {
                break 'run;
            }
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
    if calls > 0 {
        eprintln!("last {} calls (target, return):", recent.len());
        for (to, ra) in &recent {
            eprintln!("  {to:#010x} {ra:#010x}");
        }
    }
    {
        use circuit_core::esp32c3::intc;
        use circuit_core::rv32::{Bus, Width, MSTATUS};
        let mut rd = |off: u32| soc.bus.read(intc::BASE + off, Width::Word).unwrap_or(0);
        let routed: Vec<String> = (0..intc::SOURCES as u32)
            .filter_map(|s| {
                let line = rd(4 * s);
                (line != 0).then(|| format!("{s}->{line}"))
            })
            .collect();
        let enable = rd(intc::CPU_INT_ENABLE);
        let pending = rd(intc::CPU_INT_EIP_STATUS);
        let thresh = rd(intc::CPU_INT_THRESH);
        let prios: Vec<String> = (1..32)
            .filter(|l| enable >> l & 1 != 0)
            .map(|l| format!("{l}:p{}", rd(intc::CPU_INT_PRI_0 + 4 * l)))
            .collect();
        eprintln!(
            "intc: routed [{}] enable {enable:#x} [{}] pending {pending:#x} thresh {thresh} mstatus {:#x}",
            routed.join(" "),
            prios.join(" "),
            soc.hart.csr(MSTATUS)
        );
    }
    for (tick, reason) in soc.resets() {
        eprintln!(
            "reset at {:.3} ms, reason {reason}",
            *tick as f64 / tick_ms as f64
        );
    }
    // `--peek ADDR N`: N registers from ADDR (hex), as the firmware would
    // read them now.
    if let Some(i) = args.iter().position(|a| a == "--peek") {
        use circuit_core::rv32::{Bus, Width};
        let addr = args
            .get(i + 1)
            .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok());
        let n: u32 = args.get(i + 2).and_then(|s| s.parse().ok()).unwrap_or(1);
        if let Some(addr) = addr {
            for k in 0..n {
                let a = addr + 4 * k;
                let v = soc.bus.read(a, Width::Word).unwrap_or(0);
                eprintln!("  [{a:#010x}] = {v:#010x}");
            }
        }
    }
    for (pad, changes) in &pad_changes {
        let first: Vec<String> = changes
            .iter()
            .take(6)
            .map(|c| format!("{}:{:?}", c.tick, c.drive))
            .collect();
        eprintln!("GPIO{pad}: {} changes  {}", changes.len(), first.join(" "));
    }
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
