// SPDX-License-Identifier: GPL-2.0-or-later
//! A Raspberry Pi RP2040: two Cortex-M0+ cores ([`crate::armv6m`]), the
//! bootrom's functions, SRAM, flash behind XIP, and the peripherals.
//!
//! This is **not** a port of CircuitJS1, which has no microcontroller. The
//! normative sources are the RP2040 datasheet and the pico-sdk 2.x register
//! headers (`src/rp2040/hardware_regs/include/hardware/regs/*.h`) shipped
//! with arduino-pico 6.1.0.

pub mod uf2;
