// SPDX-License-Identifier: GPL-2.0-or-later
//! Display modules that hang off a microcontroller's I²C bus.
//!
//! CircuitJS1 has no counterpart for any of these — like [`crate::avr`] and
//! [`crate::elm::arduino`] they are original additions, written from the
//! controllers' datasheets rather than ported. They reach the bus through
//! [`crate::i2c`], which carries I²C a transaction at a time; the module
//! comment there explains why the protocol cannot ride on SDA and SCL in this
//! simulator, and what that costs.
//!
//! So far: the 16×2 character LCD behind a PCF8574 backpack, the module sold
//! everywhere as "LCD 1602 I2C" and driven by the `LiquidCrystal_I2C` library.
//! Its HD44780 controller is modelled on its own ([`Hd44780`]) so that a
//! parallel-wired LCD can reuse it later.

use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, Point};
use crate::i2c::I2cEvent;
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::sim::State;

// ---------------------------------------------------------------------------
// HD44780
// ---------------------------------------------------------------------------

/// DDRAM is 80 bytes: two lines of 40, the second starting at 0x40. A 16×2
/// module shows the first 16 of each, which is why a sketch that prints past
/// column 16 seems to lose its text — it is still in there, off-screen.
const DDRAM_SIZE: usize = 80;
/// Where the second line's DDRAM starts. Not 40: the controller splits its
/// address space at 0x40 whatever the panel's width.
const LINE2_BASE: u8 = 0x40;
/// The last address on each line, past which the counter wraps to the other.
const LINE1_END: u8 = 0x27;
const LINE2_END: u8 = 0x67;

/// Eight user-defined characters of eight rows each.
const CGRAM_SIZE: usize = 64;

/// A character cell: five columns, eight rows.
pub const CELL_W: usize = 5;
pub const CELL_H: usize = 8;

/// The HD44780 character LCD controller, as far as a sketch can tell.
///
/// Everything here is driven through [`Hd44780::write_nibble`] or
/// [`Hd44780::write_byte`], the two ways a real one is wired. What is *not*
/// modelled is time: on hardware a clear takes 1.52 ms and every other
/// command 37 µs, during which the busy flag is set. Nothing checks the busy
/// flag here — the Arduino libraries delay instead of polling it, and the
/// commands land in order either way — so a command takes effect the moment
/// it arrives.
#[derive(Clone, Debug)]
pub struct Hd44780 {
    ddram: [u8; DDRAM_SIZE],
    cgram: [u8; CGRAM_SIZE],
    /// The address counter, into DDRAM or CGRAM depending on which "set
    /// address" command last ran.
    ac: u8,
    ac_cgram: bool,
    /// Entry mode: the counter moves up after each access, and the display
    /// follows it.
    increment: bool,
    shift_on_write: bool,
    /// Display on/off control.
    display_on: bool,
    cursor_on: bool,
    blink_on: bool,
    /// Whether a byte arrives as two nibbles, and the high one when it has.
    four_bit: bool,
    pending: Option<(bool, u8)>,
    /// Function set: two-line mode. A 16×2 panel is always in it — one-line
    /// mode makes the counter run 0x00..0x4F without the 0x40 split.
    two_line: bool,
    /// How far the display has been shifted over DDRAM.
    shift: u8,
}

impl Default for Hd44780 {
    fn default() -> Self {
        // Power-on reset, datasheet §"Initializing by Internal Reset
        // Circuit": display cleared, 8-bit interface, one line, display off,
        // increment without shift.
        Hd44780 {
            ddram: [b' '; DDRAM_SIZE],
            cgram: [0; CGRAM_SIZE],
            ac: 0,
            ac_cgram: false,
            increment: true,
            shift_on_write: false,
            display_on: false,
            cursor_on: false,
            blink_on: false,
            four_bit: false,
            pending: None,
            two_line: false,
            shift: 0,
        }
    }
}

impl Hd44780 {
    /// Feed the controller one nibble, which is how it is wired when only
    /// D4..D7 are connected — the PCF8574 backpack, and `LiquidCrystal`'s
    /// usual four-wire mode.
    ///
    /// While the interface is still eight bits wide the nibble *is* the byte's
    /// top half and the unconnected D0..D3 read as zero, which is exactly the
    /// state the initialisation sequence relies on: `0x03` sent three times
    /// as `0x30` is "function set, 8-bit", and the `0x02` that follows is
    /// "function set, 4-bit" and switches the interface under itself.
    pub fn write_nibble(&mut self, rs: bool, nibble: u8) {
        let nibble = nibble & 0x0F;
        if !self.four_bit {
            self.write_byte(rs, nibble << 4);
            return;
        }
        match self.pending.take() {
            None => self.pending = Some((rs, nibble)),
            Some((high_rs, high)) => self.write_byte(high_rs, (high << 4) | nibble),
        }
    }

    /// E's falling edge on a parallel-wired panel: the controller takes the
    /// data lines D7..D0 as a byte in 8-bit mode, and D7..D4 as the next
    /// nibble in 4-bit mode.
    pub fn latch(&mut self, rs: bool, bus: u8) {
        if self.four_bit {
            self.write_nibble(rs, bus >> 4);
        } else {
            self.write_byte(rs, bus);
        }
    }

    /// Feed the controller a whole byte: an instruction when `rs` is clear,
    /// character data when it is set.
    pub fn write_byte(&mut self, rs: bool, value: u8) {
        if rs {
            self.write_data(value);
        } else {
            self.instruction(value);
        }
    }

    fn instruction(&mut self, value: u8) {
        // The instruction set is a priority encoder on the highest bit set —
        // datasheet Table 6. Testing from the top down is the same decode.
        if value & 0x80 != 0 {
            // Set DDRAM address.
            self.ac = value & 0x7F;
            self.ac_cgram = false;
        } else if value & 0x40 != 0 {
            // Set CGRAM address.
            self.ac = value & 0x3F;
            self.ac_cgram = true;
        } else if value & 0x20 != 0 {
            // Function set: DL is the interface width, N the line count.
            self.four_bit = value & 0x10 == 0;
            self.two_line = value & 0x08 != 0;
            // Switching width mid-byte would leave half a byte waiting.
            self.pending = None;
        } else if value & 0x10 != 0 {
            // Cursor or display shift. S/C picks which, R/L the direction.
            let rl_right = value & 0x04 != 0;
            if value & 0x08 != 0 {
                // Display shift. The datasheet names the direction after the
                // display, and R/L clear means *left* — `scrollDisplayLeft()`
                // is 0x18, with the bit clear.
                self.shift = shift_display(self.shift, !rl_right);
            } else {
                // Cursor move: R/L set increments the counter.
                self.ac = self.step_ac(self.ac, rl_right);
            }
        } else if value & 0x08 != 0 {
            // Display on/off control.
            self.display_on = value & 0x04 != 0;
            self.cursor_on = value & 0x02 != 0;
            self.blink_on = value & 0x01 != 0;
        } else if value & 0x04 != 0 {
            // Entry mode set.
            self.increment = value & 0x02 != 0;
            self.shift_on_write = value & 0x01 != 0;
        } else if value & 0x02 != 0 {
            // Return home: the counter and the display go back, the data
            // stays. (0x02 and 0x03 are the same instruction; bit 0 is "don't
            // care".)
            self.ac = 0;
            self.ac_cgram = false;
            self.shift = 0;
        } else if value & 0x01 != 0 {
            // Clear display: spaces everywhere, home, and — the part that is
            // easy to miss — entry mode is forced to increment.
            self.ddram = [b' '; DDRAM_SIZE];
            self.ac = 0;
            self.ac_cgram = false;
            self.shift = 0;
            self.increment = true;
        }
        // value == 0 is not an instruction; the datasheet leaves it undefined
        // and the controller ignores it.
    }

    fn write_data(&mut self, value: u8) {
        if self.ac_cgram {
            self.cgram[(self.ac as usize) & (CGRAM_SIZE - 1)] = value;
            self.ac = (self.ac.wrapping_add(if self.increment { 1 } else { 63 })) & 0x3F;
            return;
        }
        if let Some(i) = ddram_index(self.ac) {
            self.ddram[i] = value;
        }
        self.ac = self.step_ac(self.ac, self.increment);
        if self.shift_on_write {
            // "It will seem as if the cursor does not move but the display
            // does" (datasheet, entry mode set): the display chases the
            // counter, so an incrementing write shifts the display left.
            self.shift = shift_display(self.shift, self.increment);
        }
    }

    /// Move the address counter one place, wrapping at the end of whichever
    /// line it is on. In one-line mode the counter runs 0x00..0x4F straight
    /// through instead.
    fn step_ac(&self, ac: u8, up: bool) -> u8 {
        if !self.two_line {
            let span = 0x50;
            return if up {
                (ac + 1) % span
            } else {
                (ac + span - 1) % span
            };
        }
        match (ac, up) {
            (LINE1_END, true) => LINE2_BASE,
            (LINE2_END, true) => 0,
            (0, false) => LINE2_END,
            (LINE2_BASE, false) => LINE1_END,
            (a, true) => a + 1,
            (a, false) => a - 1,
        }
    }

    /// What the panel shows: `cols` × `lines` characters, taking the display
    /// shift into account.
    ///
    /// The controller has two 40-character lines however many the glass has.
    /// A four-line panel shows each of them twice over: its lines three and
    /// four are the continuation of lines one and two, `cols` characters on.
    pub fn visible(&self, cols: usize, lines: usize) -> Vec<Vec<u8>> {
        (0..lines)
            .map(|row| {
                let base = if row % 2 == 0 { 0u8 } else { LINE2_BASE };
                let start = (row / 2) * cols;
                (0..cols)
                    .map(|col| {
                        let offset = (self.shift as usize + start + col) % 40;
                        let addr = base + offset as u8;
                        ddram_index(addr).map_or(b' ', |i| self.ddram[i])
                    })
                    .collect()
            })
            .collect()
    }

    /// The panel's text, one string per line, for tests and the info panel.
    /// Bytes outside the font's printable range come out as `.` rather than
    /// as invalid UTF-8.
    pub fn text(&self, cols: usize, lines: usize) -> Vec<String> {
        self.visible(cols, lines)
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|c| {
                        if (0x20..0x80).contains(&c) {
                            c as char
                        } else {
                            '.'
                        }
                    })
                    .collect()
            })
            .collect()
    }

    /// The eight rows of one character's glyph, each row five bits wide with
    /// bit 4 leftmost. Codes 0..7 (and their 8..15 aliases) come from CGRAM,
    /// everything else from the character generator ROM.
    pub fn glyph(&self, code: u8) -> [u8; CELL_H] {
        if code < 16 {
            let base = (code as usize & 0x07) * 8;
            let mut rows = [0u8; CELL_H];
            for (r, row) in rows.iter_mut().enumerate() {
                *row = self.cgram[base + r] & 0x1F;
            }
            return rows;
        }
        font_rows(code)
    }

    pub fn display_on(&self) -> bool {
        self.display_on
    }

    pub fn cursor_on(&self) -> bool {
        self.cursor_on
    }

    pub fn blink_on(&self) -> bool {
        self.blink_on
    }

    /// Where the cursor sits on the panel, as (column, row), when it is on
    /// screen at all.
    pub fn cursor_at(&self, cols: usize, lines: usize) -> Option<(usize, usize)> {
        if self.ac_cgram {
            return None;
        }
        let (line, offset) = if self.ac <= LINE1_END {
            (0usize, self.ac as usize)
        } else if (LINE2_BASE..=LINE2_END).contains(&self.ac) {
            (1usize, (self.ac - LINE2_BASE) as usize)
        } else {
            return None;
        };
        // Where on its 40-character line the counter sits, as the window
        // sees it; past `cols` that is the panel's next row but one.
        let along = (offset + 40 - self.shift as usize) % 40;
        let row = line + 2 * (along / cols);
        (row < lines).then_some((along % cols, row))
    }

    /// Power-on reset, for the element's own reset.
    pub fn reset(&mut self) {
        *self = Hd44780::default();
    }
}

/// DDRAM's two lines are 0x00..0x27 and 0x40..0x67; the gap between them is
/// not memory.
fn ddram_index(addr: u8) -> Option<usize> {
    match addr {
        0..=LINE1_END => Some(addr as usize),
        LINE2_BASE..=LINE2_END => Some(40 + (addr - LINE2_BASE) as usize),
        _ => None,
    }
}

/// Move the display one place along its 40-character line, wrapping.
///
/// The direction is the *display's*, as the datasheet states it, and it is
/// the opposite of the window's: shifting the display left slides the window
/// right over DDRAM, which is the direction `shift` actually counts in.
fn shift_display(shift: u8, left: bool) -> u8 {
    if left {
        (shift + 1) % 40
    } else {
        (shift + 39) % 40
    }
}

// ---------------------------------------------------------------------------
// PCF8574 backpack
// ---------------------------------------------------------------------------

/// How the "LCD 1602 I2C" backpack wires its PCF8574 to the HD44780. This is
/// the layout the `LiquidCrystal_I2C` library assumes and the one every
/// common module uses; the handful of boards that wire RS/RW/E to P4..P6
/// instead need their own mapping, which is why this is one place.
const BP_RS: u8 = 1 << 0;
const BP_EN: u8 = 1 << 2;
const BP_BACKLIGHT: u8 = 1 << 3;
// P1 is RW — tied to write by every library here, and never read back.
// P4..P7 carry D4..D7.

/// The two addresses the two versions of the chip strap to: a PCF8574 answers
/// at 0x27 and a PCF8574A at 0x3F, which is the whole reason sketches ship
/// with one of two magic numbers in them.
pub const ADDR_PCF8574: u8 = 0x27;
pub const ADDR_PCF8574A: u8 = 0x3F;

/// A PCF8574 driving an HD44780: an 8-bit output port whose bits are the
/// LCD's control lines. The chip has no registers — every byte written to it
/// *is* the port — so all the sequencing lives in what the library writes.
#[derive(Clone, Debug, Default)]
struct Backpack {
    port: u8,
    lcd: Hd44780,
}

impl Backpack {
    /// One byte written over I²C lands on all eight pins at once. The
    /// controller latches D4..D7 on E's falling edge, so that edge — and not
    /// the byte itself — is what makes something happen: the library's
    /// `pulseEnable` writes the same data three times, with E low, high, then
    /// low again.
    fn write_port(&mut self, value: u8) {
        let falling = self.port & BP_EN != 0 && value & BP_EN == 0;
        self.port = value;
        if falling {
            self.lcd.write_nibble(value & BP_RS != 0, value >> 4);
        }
    }

    fn backlight(&self) -> bool {
        self.port & BP_BACKLIGHT != 0
    }

    fn reset(&mut self) {
        self.port = 0;
        self.lcd.reset();
    }
}

// ---------------------------------------------------------------------------
// The font
// ---------------------------------------------------------------------------

/// The printable half of the HD44780's A00 character ROM, five columns by
/// eight rows per glyph with bit 4 leftmost. The eighth row is blank on most
/// glyphs: it is where the descenders of `g j p q y ,` go, and where the
/// cursor underline sits.
///
/// Codes 0x20..0x7F. Two of them are not ASCII, which is the A00 ROM's
/// long-standing surprise: 0x5C is ¥, not a backslash, and 0x7E/0x7F are
/// right and left arrows rather than tilde and delete. The rest of the ROM —
/// katakana from 0xA1, and the European letters above 0xE0 — is not modelled
/// and renders blank.
///
/// These are the A00 shapes drawn to the 5×8 cell, not a dump of a physical
/// ROM: the datasheet prints the character table as artwork, so the bits had
/// to be read off it. They are checked by eye and by
/// `the_font_is_the_a00_rom_not_ascii`, which pins the two non-ASCII codes
/// and that nothing but the space is blank or wider than five columns. A
/// glyph being a pixel off would be a cosmetic bug, not a behavioural one —
/// what a sketch can observe is the DDRAM behind it.
const FONT_FIRST: u8 = 0x20;
const FONT: [[u8; CELL_H]; 96] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x20 space
    [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04, 0x00], // !
    [0x0A, 0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00], // "
    [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A, 0x00], // #
    [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04, 0x00], // $
    [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03, 0x00], // %
    [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D, 0x00], // &
    [0x0C, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00], // '
    [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02, 0x00], // (
    [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08, 0x00], // )
    [0x00, 0x04, 0x15, 0x0E, 0x15, 0x04, 0x00, 0x00], // *
    [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00, 0x00], // +
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x04, 0x08], // ,
    [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00, 0x00], // -
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C, 0x00], // .
    [0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x00, 0x00], // /
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E, 0x00], // 0
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E, 0x00], // 1
    [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F, 0x00], // 2
    [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E, 0x00], // 3
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02, 0x00], // 4
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E, 0x00], // 5
    [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E, 0x00], // 6
    [0x1F, 0x11, 0x01, 0x02, 0x04, 0x04, 0x04, 0x00], // 7
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E, 0x00], // 8
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C, 0x00], // 9
    [0x00, 0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00], // :
    [0x00, 0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x04, 0x08], // ;
    [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02, 0x00], // <
    [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00, 0x00], // =
    [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08, 0x00], // >
    [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04, 0x00], // ?
    [0x0E, 0x11, 0x01, 0x0D, 0x15, 0x15, 0x0E, 0x00], // @
    [0x0E, 0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x00], // A
    [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E, 0x00], // B
    [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E, 0x00], // C
    [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C, 0x00], // D
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F, 0x00], // E
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10, 0x00], // F
    [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F, 0x00], // G
    [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11, 0x00], // H
    [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E, 0x00], // I
    [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C, 0x00], // J
    [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11, 0x00], // K
    [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F, 0x00], // L
    [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11, 0x00], // M
    [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x00], // N
    [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E, 0x00], // O
    [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10, 0x00], // P
    [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D, 0x00], // Q
    [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11, 0x00], // R
    [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E, 0x00], // S
    [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x00], // T
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E, 0x00], // U
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04, 0x00], // V
    [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A, 0x00], // W
    [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11, 0x00], // X
    [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04, 0x00], // Y
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F, 0x00], // Z
    [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E, 0x00], // [
    [0x11, 0x0A, 0x1F, 0x04, 0x1F, 0x04, 0x04, 0x00], // 0x5C ¥, not a backslash
    [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E, 0x00], // ]
    [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00, 0x00], // ^
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F, 0x00], // _
    [0x08, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00], // `
    [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F, 0x00], // a
    [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x1E, 0x00], // b
    [0x00, 0x00, 0x0E, 0x10, 0x10, 0x11, 0x0E, 0x00], // c
    [0x01, 0x01, 0x0D, 0x13, 0x11, 0x11, 0x0F, 0x00], // d
    [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E, 0x00], // e
    [0x06, 0x09, 0x08, 0x1C, 0x08, 0x08, 0x08, 0x00], // f
    [0x00, 0x00, 0x0F, 0x11, 0x11, 0x0F, 0x01, 0x0E], // g
    [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x11, 0x00], // h
    [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E, 0x00], // i
    [0x00, 0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C], // j
    [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12, 0x00], // k
    [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E, 0x00], // l
    [0x00, 0x00, 0x1A, 0x15, 0x15, 0x15, 0x15, 0x00], // m
    [0x00, 0x00, 0x16, 0x19, 0x11, 0x11, 0x11, 0x00], // n
    [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E, 0x00], // o
    [0x00, 0x00, 0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10], // p
    [0x00, 0x00, 0x0D, 0x13, 0x11, 0x11, 0x0F, 0x01], // q
    [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10, 0x00], // r
    [0x00, 0x00, 0x0E, 0x10, 0x0E, 0x01, 0x1E, 0x00], // s
    [0x08, 0x08, 0x1C, 0x08, 0x08, 0x09, 0x06, 0x00], // t
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D, 0x00], // u
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04, 0x00], // v
    [0x00, 0x00, 0x11, 0x15, 0x15, 0x15, 0x0A, 0x00], // w
    [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x00], // x
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x0F, 0x01, 0x0E], // y
    [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F, 0x00], // z
    [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02, 0x00], // {
    [0x04, 0x04, 0x04, 0x00, 0x04, 0x04, 0x04, 0x00], // |
    [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08, 0x00], // }
    [0x00, 0x04, 0x02, 0x1F, 0x02, 0x04, 0x00, 0x00], // 0x7E →, not a tilde
    [0x00, 0x04, 0x08, 0x1F, 0x08, 0x04, 0x00, 0x00], // 0x7F ←, not a delete
];

/// One glyph from the character ROM. Codes the A00 ROM leaves to Japanese
/// katakana and European letters (0x80 and up, and 0x10..0x1F) are not
/// modelled and come out blank.
fn font_rows(code: u8) -> [u8; CELL_H] {
    let i = code.wrapping_sub(FONT_FIRST) as usize;
    if code >= FONT_FIRST && i < FONT.len() {
        FONT[i]
    } else {
        [0; CELL_H]
    }
}

// ---------------------------------------------------------------------------
// The element
// ---------------------------------------------------------------------------

/// Free on both sides: Java's dump types stop at 216 in this range, and 217
/// is this port's Arduino Uno. New displays continue from here.
pub const LCD1602_I2C_DUMP_TYPE: i32 = 218;
pub const LCD2004_I2C_DUMP_TYPE: i32 = 219;

/// Posts, in the order the module's header pins run: GND, VCC, SDA, SCL.
const LCD_POSTS: usize = 4;
const POST_GND: usize = 0;
const POST_VCC: usize = 1;
const POST_SDA: usize = 2;
const POST_SCL: usize = 3;
const POST_LABELS: [&str; LCD_POSTS] = ["GND", "VCC", "SDA", "SCL"];

/// Which character LCD module an element is. The two sold on I²C backpacks
/// differ only in their glass: the controller, the backpack, the header and
/// the library are the same, so one element serves both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LcdPanel {
    pub cols: usize,
    pub lines: usize,
    dump_type: i32,
    kind: ElmKind,
    class: &'static str,
    title: &'static str,
    silkscreen: &'static str,
}

pub const LCD1602: LcdPanel = LcdPanel {
    cols: 16,
    lines: 2,
    dump_type: LCD1602_I2C_DUMP_TYPE,
    kind: ElmKind::Lcd1602I2c,
    class: "Lcd1602I2cElm",
    title: "LCD 16x2 (I2C)",
    silkscreen: "LCD1602 I2C",
};

pub const LCD2004: LcdPanel = LcdPanel {
    cols: 20,
    lines: 4,
    dump_type: LCD2004_I2C_DUMP_TYPE,
    kind: ElmKind::Lcd2004I2c,
    class: "Lcd2004I2cElm",
    title: "LCD 20x4 (I2C)",
    silkscreen: "LCD2004 I2C",
};

const PANELS: [LcdPanel; 2] = [LCD1602, LCD2004];

/// Free after the servo (223).
pub const LCD1602_DUMP_TYPE: i32 = 224;
pub const LCD2004_DUMP_TYPE: i32 = 225;

/// The same glass wired straight to the controller's pins.
pub const LCD1602_PARALLEL: LcdPanel = LcdPanel {
    cols: 16,
    lines: 2,
    dump_type: LCD1602_DUMP_TYPE,
    kind: ElmKind::Lcd1602,
    class: "Lcd1602Elm",
    title: "LCD 16x2",
    silkscreen: "LCD1602",
};

pub const LCD2004_PARALLEL: LcdPanel = LcdPanel {
    cols: 20,
    lines: 4,
    dump_type: LCD2004_DUMP_TYPE,
    kind: ElmKind::Lcd2004,
    class: "Lcd2004Elm",
    title: "LCD 20x4",
    silkscreen: "LCD2004",
};

const PARALLEL_PANELS: [LcdPanel; 2] = [LCD1602_PARALLEL, LCD2004_PARALLEL];

impl LcdPanel {
    fn glass_w(&self) -> i32 {
        self.cols as i32 * CELL_PITCH_X + 10
    }
    fn glass_h(&self) -> i32 {
        self.lines as i32 * CELL_PITCH_Y + 10
    }
    fn board_w(&self) -> i32 {
        GLASS_X + self.glass_w() + 16
    }
    fn board_h(&self) -> i32 {
        GLASS_Y + self.glass_h() + 16
    }
}

/// Geometry, in circuit units. One LCD pixel is drawn `DOT` units square with
/// a one-unit gap, which is what makes the character cells read as a dot
/// matrix rather than as blurred text.
const DOT: i32 = 2;
const CELL_PITCH_X: i32 = (CELL_W as i32) * DOT + DOT; // 5 dots + inter-character gap
const CELL_PITCH_Y: i32 = (CELL_H as i32) * DOT + DOT * 2;
/// The glass starts clear of the pin labels, which run inwards from the posts
/// down the left edge; at 44 the longest of them ("GND") ends well short of
/// it, so nothing is drawn over the display itself.
const GLASS_X: i32 = 44;
const GLASS_Y: i32 = 20;
const PITCH: i32 = 16;

/// What the module draws from the supply before it will run. A real one takes
/// about 20 mA with the backlight on, and this is the only load it presents:
/// SDA and SCL are inputs.
const SUPPLY_R: f64 = 250.0;
/// Below this the controller is not powered and the glass stays blank —
/// forgetting the supply is a common enough mistake to be worth showing
/// rather than silently working.
const SUPPLY_MIN_V: f64 = 3.0;
/// SDA and SCL are inputs: they present a large resistance to ground so that
/// an unwired module does not leave its two posts floating.
const INPUT_R: f64 = 1e8;

/// A character LCD on a PCF8574 backpack — the "LCD 1602 I2C" module, or its
/// 20×4 sibling "LCD 2004 I2C".
///
/// Four wires: power, ground, and the two bus lines. Everything the sketch
/// sends arrives as I²C traffic through [`crate::i2c`]; the backpack turns
/// each byte into a port state, and E's falling edge clocks nibbles into the
/// [`Hd44780`] behind it.
pub struct LcdI2cElm {
    panel: LcdPanel,
    base: Base,
    bp: Backpack,
    /// The address the backpack answers to: 0x27 for a PCF8574, 0x3F for a
    /// PCF8574A. Editable, because which one a module has is the single most
    /// common reason a sketch shows a blank screen.
    addr: u8,
    /// Seat on the bus, refreshed every timestep in `start_iteration`.
    slot: Option<crate::i2c::I2cSeat>,
    /// Whether the supply is present, sampled each step for the drawing.
    powered: bool,
    /// Simulation time, kept for the cursor's blink. The draw settings do not
    /// carry a clock, and a blink off the wall clock would run at a different
    /// rate from everything else on the canvas.
    sim_time: f64,
}

impl LcdI2cElm {
    pub fn new(panel: LcdPanel, x: i32, y: i32) -> Self {
        let mut e = LcdI2cElm {
            panel,
            base: Base::at(x, y),
            bp: Backpack::default(),
            addr: ADDR_PCF8574,
            slot: None,
            powered: false,
            sim_time: 0.0,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    #[allow(clippy::too_many_arguments)] // the panel, then the usual undump list
    pub fn undump(
        panel: LcdPanel,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
    ) -> Option<Self> {
        let mut e = LcdI2cElm {
            panel,
            base: Base::at_points(x1, y1, x2, y2, f),
            bp: Backpack::default(),
            addr: ADDR_PCF8574,
            slot: None,
            powered: false,
            sim_time: 0.0,
        };
        e.base.no_diagonal = true;
        // The address is the only state worth saving: DDRAM is rebuilt by the
        // sketch within a few frames of the simulation starting, and a saved
        // panel full of stale text would be a lie about what the firmware did.
        if let Some(a) = toks.next_i32() {
            e.addr = (a as u8) & 0x7F;
        }
        e.set_points();
        Some(e)
    }

    /// The panel's text, for tests and the info panel.
    pub fn text(&self) -> Vec<String> {
        self.bp.lcd.text(self.panel.cols, self.panel.lines)
    }

    pub fn panel(&self) -> LcdPanel {
        self.panel
    }

    /// The controller behind the backpack, for tests.
    pub fn controller(&self) -> &Hd44780 {
        &self.bp.lcd
    }

    pub fn address(&self) -> u8 {
        self.addr
    }

    pub fn backlight(&self) -> bool {
        self.bp.backlight()
    }

    /// Is the module powered and showing anything at all?
    fn lit(&self) -> bool {
        self.powered && self.bp.lcd.display_on()
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + PITCH + (n as i32) * PITCH,
        }
    }
}

/// The glass of a character LCD at `at`, with its text and cursor: the part
/// every module shares, whatever its interface. Lit it is the familiar
/// blue-with-backlight, dimmer without the backlight, and the grey of a panel
/// with no supply when not lit at all.
#[allow(clippy::too_many_arguments)] // one drawing, its inputs spelled out
fn draw_glass(
    d: &mut DisplayList,
    ctx: &DrawCtx,
    lcd: &Hd44780,
    panel: LcdPanel,
    at: Point,
    lit: bool,
    backlight: bool,
    sim_time: f64,
) {
    use crate::color::Color;
    let (glass_w, glass_h) = (panel.glass_w(), panel.glass_h());
    let (glass, ink) = if lit && backlight {
        (Color::rgb(0, 60, 160), Color::rgb(210, 230, 255))
    } else if lit {
        (Color::rgb(30, 50, 70), Color::rgb(150, 180, 210))
    } else {
        (Color::rgb(40, 45, 45), Color::rgb(60, 66, 66))
    };
    d.set_color(&glass);
    d.fill_rect(at.x, at.y, glass_w, glass_h);
    d.set_color(&ctx.s.light_gray_color.clone());
    d.draw_rect(at.x, at.y, glass_w, glass_h);
    if !lit {
        return;
    }

    d.set_color(&ink);
    // Centre the character block in the glass. Its real height is one pitch
    // per line minus the trailing row gap, so splitting the leftover evenly
    // is not the same as the horizontal inset.
    let block_h = panel.lines as i32 * CELL_PITCH_Y - DOT * 2;
    let ox = at.x + 5;
    let oy = at.y + (glass_h - block_h) / 2;
    for (rx, ry, rw, rh) in dot_runs(lcd, panel, ox, oy) {
        d.fill_rect(rx, ry, rw, rh);
    }
    // The cursor, drawn the way the controller shows it: an underline on the
    // eighth row, and the block that alternates with it when blinking. Blink
    // phase follows simulation time, not wall clock.
    if let Some((col, line)) = lcd.cursor_at(panel.cols, panel.lines) {
        let cx = ox + col as i32 * CELL_PITCH_X;
        let cy = oy + line as i32 * CELL_PITCH_Y;
        if lcd.cursor_on() {
            d.fill_rect(cx, cy + (CELL_H as i32 - 1) * DOT, CELL_W as i32 * DOT, DOT);
        }
        if lcd.blink_on() && sim_time.rem_euclid(1.0) < 0.5 {
            d.fill_rect(cx, cy, CELL_W as i32 * DOT, CELL_H as i32 * DOT);
        }
    }
}

/// The panel's lit dots as rectangles, with `(ox, oy)` the top-left dot.
/// Only lit dots are drawn, and a row's adjacent dots are merged into one
/// rectangle: a full panel is 1280 dots, and drawing each separately would
/// cost more than the rest of the circuit put together.
///
/// A run never leaves its character cell. The cells have a gap between them,
/// so a run that carried on into the next character would paint the gap —
/// and the first version, which did, also sized the run by counting dots
/// rather than measuring distance, which shifted every dot after the jump.
fn dot_runs(lcd: &Hd44780, panel: LcdPanel, ox: i32, oy: i32) -> Vec<(i32, i32, i32, i32)> {
    let mut out = Vec::new();
    for (line, row) in lcd.visible(panel.cols, panel.lines).iter().enumerate() {
        let cy = oy + line as i32 * CELL_PITCH_Y;
        for (col, &code) in row.iter().enumerate() {
            let cx = ox + col as i32 * CELL_PITCH_X;
            for (r, bits) in lcd.glyph(code).iter().enumerate() {
                let py = cy + r as i32 * DOT;
                let mut start: Option<usize> = None;
                // One column past the cell reads as unlit, which closes a run
                // that reaches the cell's right edge.
                for c in 0..=CELL_W {
                    let on = c < CELL_W && bits & (1 << (CELL_W - 1 - c)) != 0;
                    match (start, on) {
                        (None, true) => start = Some(c),
                        (Some(s), false) => {
                            out.push((cx + s as i32 * DOT, py, (c - s) as i32 * DOT, DOT));
                            start = None;
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    out
}

impl Elm for LcdI2cElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        self.panel.kind
    }
    fn dump_type(&self) -> i32 {
        self.panel.dump_type
    }
    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.addr)
    }
    fn post_count(&self) -> usize {
        LCD_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(LCD_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }

    fn set_points(&mut self) {
        // Fixed geometry, like the Uno: the module is the size it is, and the
        // drag only places it.
        let x = self.base.x;
        let y = self.base.y;
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(LCD_POSTS - 1);
        let (w, h) = (self.panel.board_w(), self.panel.board_h());
        self.base.x2 = x + w;
        self.base.y2 = y + h;
        self.set_bbox(x, y, x + w, y + h);
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        // The supply is a plain load across VCC and GND; the two bus pins are
        // inputs, so they only need enough of a path to ground that the
        // matrix is not singular when the module is left unwired.
        st.stamp_resistor(
            self.base.nodes[POST_VCC],
            self.base.nodes[POST_GND],
            SUPPLY_R,
        );
        st.stamp_resistor(self.base.nodes[POST_SDA], 0, INPUT_R);
        st.stamp_resistor(self.base.nodes[POST_SCL], 0, INPUT_R);
    }

    fn start_iteration(&mut self, st: &mut State) {
        // Announce the module on whatever nodes its two bus posts sit on. A
        // module the sketch has not wired to A4/A5 lands on a different node
        // pair and is simply not on the master's bus.
        self.slot = st.i2c.attach(
            self.base.nodes[POST_SDA],
            self.base.nodes[POST_SCL],
            self.addr,
        );
    }

    fn step_finished(&mut self, st: &mut State) {
        self.powered = self.base.volts[POST_VCC] - self.base.volts[POST_GND] > SUPPLY_MIN_V;
        self.sim_time = st.t;
        let Some(slot) = self.slot else {
            return;
        };

        // An unpowered controller does not respond to the bus. The traffic is
        // still collected and dropped rather than left to pile up.
        let traffic = st.i2c.take_inbox(slot);
        if self.powered {
            for ev in traffic {
                match ev {
                    // The PCF8574 has no registers: every byte written to it
                    // is the port, so the whole protocol is in the sequence.
                    I2cEvent::Written(b) => self.bp.write_port(b),
                    // Addressing, reads and STOP change nothing on an output
                    // port — there is no command state to reset.
                    I2cEvent::Addressed { .. } | I2cEvent::Read { .. } | I2cEvent::Stopped => {}
                }
            }
        }

        // A read of a PCF8574 returns the port's own pins. The library only
        // does this to poll the busy flag, which it does not use here, but
        // answering correctly costs nothing.
        let port = self.bp.port;
        st.i2c.set_readable(slot, [port]);
    }

    fn reset(&mut self) {
        self.bp.reset();
        self.powered = false;
        let n = self.base.volts.len();
        self.base.volts[..n].fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = self.panel.title.to_string();
        arr[1] = format!("address {:#04x}", self.addr);
        arr[2] = if !self.powered {
            "unpowered".to_string()
        } else if !self.bp.lcd.display_on() {
            "display off".to_string()
        } else {
            format!("backlight {}", if self.backlight() { "on" } else { "off" })
        };
        for (i, line) in self.text().iter().enumerate() {
            if let Some(slot) = arr.get_mut(3 + i) {
                *slot = format!("[{line}]");
            }
        }
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            // Which of the two backpack chips this module has. Sketches carry
            // one of these two numbers and nothing works with the wrong one,
            // so it is worth a named choice rather than a raw address.
            0 => Some(EditInfo::choice(
                "I2C address",
                vec!["0x27 (PCF8574)".into(), "0x3F (PCF8574A)".into()],
                i32::from(self.addr == ADDR_PCF8574A),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 {
            self.addr = if ei.selected() == 1 {
                ADDR_PCF8574A
            } else {
                ADDR_PCF8574
            };
            // The seat is keyed by address, so the old one has to go.
            self.slot = None;
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let x = self.base.x;
        let y = self.base.y;
        let panel = self.panel;
        let (board_w, board_h) = (panel.board_w(), panel.board_h());

        // The module's PCB.
        d.set_color(&crate::color::Color::rgb(20, 60, 30));
        d.fill_rect(x + PITCH / 2, y, board_w - PITCH / 2, board_h);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + PITCH / 2, y, board_w - PITCH / 2, board_h);

        let lit = self.lit();
        draw_glass(
            d,
            ctx,
            &self.bp.lcd,
            panel,
            Point {
                x: x + GLASS_X,
                y: y + GLASS_Y,
            },
            lit,
            lit && self.backlight(),
            self.sim_time,
        );

        // Header stubs and labels.
        d.set_color(&edge);
        for i in 0..LCD_POSTS {
            let p = self.post_point(i);
            d.draw_line(p.x, p.y, p.x + PITCH / 2, p.y);
        }
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(9.0, false);
        for (i, label) in POST_LABELS.iter().enumerate() {
            let p = self.post_point(i);
            d.draw_string(label, p.x + PITCH / 2 + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }

        // The module's name, along the bottom edge where the real one has its
        // silkscreen.
        d.set_font(9.0, false);
        d.draw_string(panel.silkscreen, x + GLASS_X, y + board_h - 4);
    }
}

// ---------------------------------------------------------------------------
// The parallel-wired modules
// ---------------------------------------------------------------------------

/// Header pins along the top edge, in the module's own order.
const PAR_POSTS: usize = 16;
const PAR_VSS: usize = 0;
const PAR_VDD: usize = 1;
const PAR_V0: usize = 2;
const PAR_A: usize = 14;
const PAR_K: usize = 15;
const PAR_LABELS: [&str; PAR_POSTS] = [
    "VSS", "VDD", "V0", "RS", "RW", "E", "D0", "D1", "D2", "D3", "D4", "D5", "D6", "D7", "A", "K",
];

/// The logic inputs in replay order: RS, RW and the data lines before E, so
/// data set on the same cycle as E falls is on the lines when it latches.
const PAR_INPUT_POSTS: [usize; 11] = [3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 5];
const PAR_IN_RS: usize = 0;
const PAR_IN_RW: usize = 1;
const PAR_IN_D0: usize = 2;
const PAR_IN_E: usize = 10;

/// Where the glass sits below the header and its labels.
const PAR_BOARD_TOP: i32 = 8;
const PAR_GLASS_Y: i32 = 28;

/// The controller's logic supply draws a couple of milliamps; the backlight
/// is an LED across A and K, drawn here as the load it presents.
const PAR_SUPPLY_R: f64 = 2500.0;
const PAR_BACKLIGHT_R: f64 = 150.0;
const PAR_BACKLIGHT_MIN_V: f64 = 2.0;

impl LcdPanel {
    fn parallel_board_w(&self) -> i32 {
        (PITCH * PAR_POSTS as i32).max(self.glass_w() + 32)
    }
    fn parallel_board_h(&self) -> i32 {
        PAR_GLASS_Y + self.glass_h() + 16
    }
}

/// A character LCD wired to its HD44780 directly — the "LCD 1602" and
/// "LCD 2004" modules `LiquidCrystal` drives, in 4-bit or 8-bit wiring.
///
/// The enable strobe that latches each nibble lasts about a microsecond, far
/// inside one timestep, so the module replays the pins from a board's pin
/// traces ([`crate::pin_trace`]) and latches on every falling edge of E in
/// cycle order; pins no board drives are read as voltages. Reads (RW high)
/// drive nothing back: the libraries tie RW low and time their commands
/// instead of polling the busy flag. V0, the contrast input, is not modelled.
pub struct LcdParallelElm {
    panel: LcdPanel,
    base: Base,
    lcd: Hd44780,
    inputs: crate::pin_trace::LogicInputs,
    levels: [bool; PAR_INPUT_POSTS.len()],
    powered: bool,
    backlight: bool,
    sim_time: f64,
}

impl LcdParallelElm {
    pub fn new(panel: LcdPanel, x: i32, y: i32) -> Self {
        let mut e = LcdParallelElm {
            panel,
            base: Base::at(x, y),
            lcd: Hd44780::default(),
            inputs: crate::pin_trace::LogicInputs::new(PAR_INPUT_POSTS.len()),
            levels: [false; PAR_INPUT_POSTS.len()],
            powered: false,
            backlight: false,
            sim_time: 0.0,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    #[allow(clippy::too_many_arguments)] // the panel, then the usual undump list
    pub fn undump(
        panel: LcdPanel,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        _toks: &mut Tokens,
    ) -> Option<Self> {
        let mut e = LcdParallelElm::new(panel, x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn text(&self) -> Vec<String> {
        self.lcd.text(self.panel.cols, self.panel.lines)
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x + n as i32 * PITCH,
            y: self.base.y,
        }
    }

    fn lit(&self) -> bool {
        self.powered && self.lcd.display_on()
    }
}

impl Elm for LcdParallelElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        self.panel.kind
    }
    fn dump_type(&self) -> i32 {
        self.panel.dump_type
    }
    fn post_count(&self) -> usize {
        PAR_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(PAR_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        let (w, h) = (self.panel.parallel_board_w(), self.panel.parallel_board_h());
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(PAR_POSTS - 1);
        self.base.x2 = x + w;
        self.base.y2 = y + h;
        self.set_bbox(x - PITCH / 2, y - 4, x + w, y + h);
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        let vss = self.base.nodes[PAR_VSS];
        st.stamp_resistor(self.base.nodes[PAR_VDD], vss, PAR_SUPPLY_R);
        st.stamp_resistor(
            self.base.nodes[PAR_A],
            self.base.nodes[PAR_K],
            PAR_BACKLIGHT_R,
        );
        st.stamp_resistor(self.base.nodes[PAR_V0], vss, INPUT_R);
        for p in PAR_INPUT_POSTS {
            st.stamp_resistor(self.base.nodes[p], vss, INPUT_R);
        }
    }

    fn start_iteration(&mut self, st: &mut State) {
        let nodes = PAR_INPUT_POSTS.map(|p| self.base.nodes[p]);
        crate::pin_trace::LogicInputs::watch(&mut st.pin_traces, &nodes);
    }

    fn step_finished(&mut self, st: &mut State) {
        self.sim_time = st.t;
        let vss = self.base.volts[PAR_VSS];
        let supply = self.base.volts[PAR_VDD] - vss;
        let powered = supply > SUPPLY_MIN_V;
        if powered != self.powered {
            // Power-on reset, datasheet "Initializing by Internal Reset Circuit".
            self.lcd.reset();
            self.powered = powered;
        }
        self.backlight = self.base.volts[PAR_A] - self.base.volts[PAR_K] > PAR_BACKLIGHT_MIN_V;

        let threshold = if powered { supply / 2.0 } else { 2.5 };
        let nodes = PAR_INPUT_POSTS.map(|p| self.base.nodes[p]);
        let volts = PAR_INPUT_POSTS.map(|p| self.base.volts[p] - vss);
        let edges = self
            .inputs
            .step(&mut st.pin_traces, &nodes, &volts, threshold);
        for e in edges {
            let falling_e = e.input == PAR_IN_E && !e.high && self.levels[PAR_IN_E];
            self.levels[e.input] = e.high;
            if falling_e && self.powered && !self.levels[PAR_IN_RW] {
                let bus = (0..8).fold(0u8, |acc, bit| {
                    acc | (u8::from(self.levels[PAR_IN_D0 + bit]) << bit)
                });
                self.lcd.latch(self.levels[PAR_IN_RS], bus);
            }
        }
    }

    fn reset(&mut self) {
        self.lcd.reset();
        self.inputs = crate::pin_trace::LogicInputs::new(PAR_INPUT_POSTS.len());
        self.levels = [false; PAR_INPUT_POSTS.len()];
        self.powered = false;
        self.backlight = false;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = self.panel.title.to_string();
        arr[1] = if self.lcd.four_bit {
            "4-bit interface".to_string()
        } else {
            "8-bit interface".to_string()
        };
        arr[2] = if !self.powered {
            "unpowered".to_string()
        } else if !self.lcd.display_on() {
            "display off".to_string()
        } else {
            format!("backlight {}", if self.backlight { "on" } else { "off" })
        };
        for (i, line) in self.text().iter().enumerate() {
            if let Some(slot) = arr.get_mut(3 + i) {
                *slot = format!("[{line}]");
            }
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let panel = self.panel;
        let (board_w, board_h) = (panel.parallel_board_w(), panel.parallel_board_h());

        d.set_color(&crate::color::Color::rgb(20, 60, 30));
        d.fill_rect(
            x - PITCH / 2,
            y + PAR_BOARD_TOP,
            board_w,
            board_h - PAR_BOARD_TOP,
        );
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(
            x - PITCH / 2,
            y + PAR_BOARD_TOP,
            board_w,
            board_h - PAR_BOARD_TOP,
        );

        let glass_x = x - PITCH / 2 + (board_w - panel.glass_w()) / 2;
        let lit = self.lit();
        draw_glass(
            d,
            ctx,
            &self.lcd,
            panel,
            Point {
                x: glass_x,
                y: y + PAR_GLASS_Y,
            },
            lit,
            lit && self.backlight,
            self.sim_time,
        );

        let white = ctx.s.white_color.clone();
        d.set_font(7.0, false);
        for (n, label) in PAR_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            d.draw_line(p.x, p.y, p.x, y + PAR_BOARD_TOP + 2);
            d.set_color(&white);
            let w = ctx.measure(label, 7.0, false) as i32;
            d.draw_string(label, p.x - w / 2, y + PAR_BOARD_TOP + 11);
            crate::elm::draw_post(d, p, &white);
        }
        d.set_font(9.0, false);
        d.draw_string(panel.silkscreen, glass_x, y + board_h - 4);
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (the display family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[
    LCD1602_I2C_DUMP_TYPE,
    LCD2004_I2C_DUMP_TYPE,
    LCD1602_DUMP_TYPE,
    LCD2004_DUMP_TYPE,
];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["Lcd1602I2cElm", "Lcd2004I2cElm", "Lcd1602Elm", "Lcd2004Elm"];

/// Does this module build `tint`?
pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

/// Kind for a type code this module owns.
pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    PANELS
        .iter()
        .chain(PARALLEL_PANELS.iter())
        .find(|p| p.dump_type == tint)
        .map(|p| p.kind)
}

pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    _models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    if let Some(panel) = PANELS.iter().find(|p| p.class == name) {
        return Some(Box::new(LcdI2cElm::new(*panel, x1, y1)));
    }
    let panel = PARALLEL_PANELS.iter().find(|p| p.class == name)?;
    Some(Box::new(LcdParallelElm::new(*panel, x1, y1)))
}

/// Family entry point for [`crate::elm::registry`].
#[allow(clippy::too_many_arguments)] // mirrors the original's argument list
pub fn create_ce(
    tint: i32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    f: i32,
    toks: &mut Tokens,
    _models: &mut ModelStore,
    _grid_size: i32,
) -> Option<Box<dyn Elm>> {
    if let Some(panel) = PANELS.iter().find(|p| p.dump_type == tint) {
        return Some(Box::new(LcdI2cElm::undump(
            *panel, x1, y1, x2, y2, f, toks,
        )?));
    }
    let panel = PARALLEL_PANELS.iter().find(|p| p.dump_type == tint)?;
    Some(Box::new(LcdParallelElm::undump(
        *panel, x1, y1, x2, y2, f, toks,
    )?))
}

#[cfg(test)]
mod hd44780_tests {
    use super::*;

    const COLS: usize = 16;
    const LINES: usize = 2;

    /// `LiquidCrystal_I2C::pulseEnable`: the library writes the same data
    /// three times — E low, E high, E low — and the controller latches on the
    /// falling edge. Driving the model through the library's own sequence is
    /// the point: a nibble that only appears because of how the test writes
    /// it would prove nothing.
    fn pulse(bp: &mut Backpack, value: u8) {
        bp.write_port(value);
        bp.write_port(value | BP_EN);
        bp.write_port(value & !BP_EN);
    }

    /// `LiquidCrystal_I2C::send`: high nibble then low, with RS carried in
    /// the same byte.
    fn send(bp: &mut Backpack, value: u8, rs: bool) {
        let mode = if rs { BP_RS } else { 0 };
        pulse(bp, (value & 0xF0) | mode);
        pulse(bp, ((value << 4) & 0xF0) | mode);
    }

    /// `LiquidCrystal_I2C::begin(16, 2)`, command for command.
    fn begin(bp: &mut Backpack) {
        // Three times 0x03 in the 8-bit interface, then 0x02 to switch to
        // four — the datasheet's initialisation-by-instruction sequence.
        pulse(bp, 0x30);
        pulse(bp, 0x30);
        pulse(bp, 0x30);
        pulse(bp, 0x20);
        send(bp, 0x28, false); // function set: 4-bit, two lines, 5x8
        send(bp, 0x0C, false); // display on, cursor off, blink off
        send(bp, 0x01, false); // clear
        send(bp, 0x06, false); // entry mode: increment, no display shift
    }

    fn print(bp: &mut Backpack, s: &str) {
        for b in s.bytes() {
            send(bp, b, true);
        }
    }

    #[test]
    fn the_libraries_init_sequence_leaves_a_four_bit_two_line_panel() {
        let mut bp = Backpack::default();
        begin(&mut bp);
        assert!(bp.lcd.four_bit, "0x02 in the 8-bit interface switched it");
        assert!(bp.lcd.two_line);
        assert!(bp.lcd.display_on());
        assert!(!bp.lcd.cursor_on());
        assert_eq!(
            bp.lcd.text(COLS, LINES),
            vec![" ".repeat(16), " ".repeat(16)]
        );
    }

    #[test]
    fn a_nibble_is_latched_on_enables_falling_edge_only() {
        let mut bp = Backpack::default();
        begin(&mut bp);

        // Writing the port without ever letting E fall changes nothing: the
        // data lines are just sitting there.
        bp.write_port(0x40 | BP_RS);
        bp.write_port(0x40 | BP_RS | BP_EN);
        assert_eq!(bp.lcd.text(COLS, LINES)[0], " ".repeat(16));

        // The falling edge takes the high nibble of 'A' (0x41)...
        bp.write_port(0x40 | BP_RS);
        // ...and the second one completes the byte.
        pulse(&mut bp, 0x10 | BP_RS);
        assert_eq!(
            bp.lcd.text(COLS, LINES)[0],
            "A".to_owned() + &" ".repeat(15)
        );
    }

    #[test]
    fn text_lands_where_set_cursor_put_it() {
        let mut bp = Backpack::default();
        begin(&mut bp);
        print(&mut bp, "Hello");

        // `setCursor(3, 1)`: DDRAM address 0x40 + 3, in the second line.
        send(&mut bp, 0x80 | (LINE2_BASE + 3), false);
        print(&mut bp, "World");

        assert_eq!(
            bp.lcd.text(COLS, LINES),
            vec!["Hello           ", "   World        "]
        );
        assert_eq!(bp.lcd.cursor_at(COLS, LINES), Some((8, 1)));
    }

    #[test]
    fn the_parallel_bus_is_a_byte_in_eight_bit_mode_and_a_nibble_in_four() {
        // What E's falling edge hands the controller from D0..D7. Out of
        // reset the interface is eight bits wide; `LiquidCrystal`'s 4-bit
        // wiring leaves D0..D3 low, which is how 0x30/0x20 get through.
        let mut lcd = Hd44780::default();
        lcd.latch(false, 0x38); // function set: 8-bit, two lines
        lcd.latch(false, 0x0C); // display on
        lcd.latch(true, b'A');
        assert_eq!(lcd.text(16, 2)[0], "A               ");

        lcd.latch(false, 0x20); // function set: 4-bit, one line (high nibble only)
        assert!(lcd.four_bit);
        // From here a byte takes two falling edges, high nibble first; the
        // low data lines are ignored.
        lcd.latch(true, 0x4F); // 'B' = 0x42: high nibble 4 (low lines junk)
        lcd.latch(true, 0x2A); // low nibble 2
        assert_eq!(lcd.text(16, 2)[0], "AB              ");
    }

    /// `LiquidCrystal_I2C::setCursor`'s row offsets: a four-line panel has no
    /// memory of its own for lines three and four, which are the far halves
    /// of lines one and two.
    const ROW_OFFSETS: [u8; 4] = [0x00, 0x40, 0x14, 0x54];

    fn pad(s: &str, width: usize) -> String {
        format!("{s:<width$}")
    }

    #[test]
    fn a_four_line_panel_shows_the_far_halves_of_lines_one_and_two() {
        let mut bp = Backpack::default();
        begin(&mut bp);
        for (row, text) in ["one", "two", "three", "four"].iter().enumerate() {
            send(&mut bp, 0x80 | ROW_OFFSETS[row], false);
            print(&mut bp, text);
        }
        assert_eq!(
            bp.lcd.text(20, 4),
            vec![
                pad("one", 20),
                pad("two", 20),
                pad("three", 20),
                pad("four", 20)
            ]
        );
        assert_eq!(bp.lcd.cursor_at(20, 4), Some((4, 3)));

        // The same memory behind a 16×2 panel: lines three and four start at
        // column 20 of lines one and two, beyond its right edge.
        assert_eq!(bp.lcd.text(16, 2), vec![pad("one", 16), pad("two", 16)]);
        assert_eq!(bp.lcd.cursor_at(16, 2), None);
    }

    #[test]
    fn text_that_runs_off_line_one_of_a_four_line_panel_goes_on_in_line_three() {
        // The controller only knows its 40-character line: the address counter
        // walks from 0x13 to 0x14, which a 20×4 panel shows as line three.
        let mut bp = Backpack::default();
        begin(&mut bp);
        print(&mut bp, "ABCDEFGHIJKLMNOPQRSTUVWXY");
        let text = bp.lcd.text(20, 4);
        assert_eq!(text[0], "ABCDEFGHIJKLMNOPQRST");
        assert_eq!(text[1], pad("", 20));
        assert_eq!(text[2], pad("UVWXY", 20));
        assert_eq!(bp.lcd.cursor_at(20, 4), Some((5, 2)));
    }

    #[test]
    fn shifting_a_four_line_panel_moves_each_forty_character_line_as_one() {
        let mut bp = Backpack::default();
        begin(&mut bp);
        print(&mut bp, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcd");
        let text = bp.lcd.text(20, 4);
        assert_eq!(text[0], "0123456789ABCDEFGHIJ");
        assert_eq!(text[2], "KLMNOPQRSTUVWXYZabcd");

        // `scrollDisplayLeft()`: line three takes line one's first character
        // at its right end, because they are one line wrapped around.
        send(&mut bp, 0x18, false);
        let text = bp.lcd.text(20, 4);
        assert_eq!(text[0], "123456789ABCDEFGHIJK");
        assert_eq!(text[2], "LMNOPQRSTUVWXYZabcd0");
    }

    #[test]
    fn clear_blanks_the_panel_and_forces_increment() {
        let mut bp = Backpack::default();
        begin(&mut bp);
        // Entry mode set to decrement, so the clear has something to undo.
        send(&mut bp, 0x04, false);
        assert!(!bp.lcd.increment);
        print(&mut bp, "gone");

        send(&mut bp, 0x01, false);
        assert_eq!(
            bp.lcd.text(COLS, LINES),
            vec![" ".repeat(16), " ".repeat(16)]
        );
        assert_eq!(bp.lcd.cursor_at(COLS, LINES), Some((0, 0)));
        assert!(
            bp.lcd.increment,
            "clear sets I/D, datasheet Table 6 — a detail that decides which \
             way the next print runs"
        );
    }

    #[test]
    fn the_address_counter_wraps_from_one_line_to_the_other() {
        // DDRAM is 40 characters per line even on a 16-column panel, so text
        // that runs off the right does not appear on the next line — it goes
        // into the 24 characters nobody can see. Firmware authors trip over
        // this constantly, so the model has to reproduce it.
        let mut bp = Backpack::default();
        begin(&mut bp);

        send(&mut bp, 0x80 | LINE1_END, false); // last address of line 1
        print(&mut bp, "X");
        assert_eq!(bp.lcd.ac, LINE2_BASE, "0x27 steps to 0x40, not 0x28");

        send(&mut bp, 0x80 | LINE2_END, false); // last address of line 2
        print(&mut bp, "Y");
        assert_eq!(bp.lcd.ac, 0, "and 0x67 wraps to the top");

        // Neither character is on screen: both sat past column 16.
        assert_eq!(
            bp.lcd.text(COLS, LINES),
            vec![" ".repeat(16), " ".repeat(16)]
        );
    }

    #[test]
    fn a_decrementing_entry_mode_walks_backwards() {
        let mut bp = Backpack::default();
        begin(&mut bp);
        send(&mut bp, 0x04, false); // entry mode: decrement
        send(&mut bp, 0x80 | 4, false);
        print(&mut bp, "ABC");
        // Written at 4, 3, 2 — so the text reads backwards on the panel.
        assert_eq!(bp.lcd.text(COLS, LINES)[0], "  CBA           ");
    }

    #[test]
    fn scrolling_the_display_moves_the_window_over_ddram() {
        let mut bp = Backpack::default();
        begin(&mut bp);
        print(&mut bp, "0123456789ABCDEFGH");

        // `scrollDisplayLeft()` is 0x18: shift the display, not the cursor.
        send(&mut bp, 0x18, false);
        assert_eq!(bp.lcd.text(COLS, LINES)[0], "123456789ABCDEFG");
        send(&mut bp, 0x18, false);
        assert_eq!(bp.lcd.text(COLS, LINES)[0], "23456789ABCDEFGH");
        // `scrollDisplayRight()` is 0x1C.
        send(&mut bp, 0x1C, false);
        assert_eq!(bp.lcd.text(COLS, LINES)[0], "123456789ABCDEFG");
        // `home()` puts the window back without touching the data.
        send(&mut bp, 0x02, false);
        assert_eq!(bp.lcd.text(COLS, LINES)[0], "0123456789ABCDEF");
    }

    #[test]
    fn a_custom_character_comes_back_out_of_cgram() {
        // `lcd.createChar(0, heart)` then `lcd.write(byte(0))`.
        let heart: [u8; 8] = [0x00, 0x0A, 0x1F, 0x1F, 0x0E, 0x04, 0x00, 0x00];
        let mut bp = Backpack::default();
        begin(&mut bp);

        send(&mut bp, 0x40, false); // set CGRAM address 0
        for row in heart {
            send(&mut bp, row, true);
        }
        // createChar leaves the counter in CGRAM; the library sets the DDRAM
        // address again before printing, and so must this test.
        send(&mut bp, 0x80, false);
        send(&mut bp, 0, true);

        assert_eq!(bp.lcd.glyph(0), heart);
        // Code 8 is the same glyph: CGRAM decodes only the low three bits.
        assert_eq!(bp.lcd.glyph(8), heart);
        assert_eq!(bp.lcd.visible(COLS, LINES)[0][0], 0);
    }

    #[test]
    fn the_backlight_bit_is_the_one_the_library_ors_in() {
        let mut bp = Backpack::default();
        begin(&mut bp);
        assert!(
            !bp.backlight(),
            "the init sequence above carries no backlight bit"
        );
        // `lcd.backlight()` ors 0x08 into every byte from then on.
        bp.write_port(BP_BACKLIGHT);
        assert!(bp.backlight());
    }

    #[test]
    fn the_font_is_the_a00_rom_not_ascii() {
        let lcd = Hd44780::default();
        // 'A' — the letter, five columns wide with bit 4 leftmost.
        assert_eq!(
            lcd.glyph(b'A'),
            [0x0E, 0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x00]
        );
        // The A00 ROM's two famous substitutions.
        assert_eq!(
            lcd.glyph(0x5C),
            [0x11, 0x0A, 0x1F, 0x04, 0x1F, 0x04, 0x04, 0x00],
            "0x5C is ¥, not a backslash"
        );
        assert_eq!(
            lcd.glyph(0x7E),
            [0x00, 0x04, 0x02, 0x1F, 0x02, 0x04, 0x00, 0x00],
            "0x7E is a right arrow, not a tilde"
        );
        // Every printable code has a glyph, and only space is blank.
        for c in 0x20u8..0x80 {
            let blank = lcd.glyph(c) == [0; CELL_H];
            assert_eq!(blank, c == b' ', "glyph for {c:#04x}");
        }
        // Nothing sticks out of the five-column cell.
        for c in 0x20u8..0x80 {
            for row in lcd.glyph(c) {
                assert_eq!(row & !0x1F, 0, "glyph for {c:#04x} is wider than 5");
            }
        }
    }
}

#[cfg(test)]
mod element_tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    #[test]
    fn it_is_its_own_kind_and_not_a_java_chip() {
        let e = LcdI2cElm::new(LCD1602, 0, 0);
        assert_eq!(e.kind(), ElmKind::Lcd1602I2c);
        // Four header pins are not a chip's pin array, and claiming to be a
        // ChipElm would pull the module into every instanceof-driven special
        // case in the port.
        assert!(!is_a(ElmKind::Lcd1602I2c, ElmKind::ChipElm));
        assert!(is_a(ElmKind::Lcd1602I2c, ElmKind::CircuitElm));
        assert!(ALL_KINDS.contains(&ElmKind::Lcd1602I2c));
    }

    #[test]
    fn the_menu_and_the_file_format_both_reach_it() {
        // The class name is what an element menu asks for...
        let e = registry::construct_element("Lcd1602I2cElm", 32, 48)
            .expect("the menu entry builds a module");
        assert_eq!(e.kind(), ElmKind::Lcd1602I2c);
        assert_eq!(
            OWNED_CLASSES,
            ["Lcd1602I2cElm", "Lcd2004I2cElm", "Lcd1602Elm", "Lcd2004Elm"]
        );
        // ...and the dump type is what a saved circuit carries.
        assert!(registry::is_ported(LCD1602_I2C_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(LCD1602_I2C_DUMP_TYPE),
            Some(ElmKind::Lcd1602I2c)
        );
    }

    #[test]
    fn the_parallel_modules_are_their_own_kinds_with_the_header_along_the_top() {
        for (class, tint, kind, dump) in [
            (
                "Lcd1602Elm",
                LCD1602_DUMP_TYPE,
                ElmKind::Lcd1602,
                "224 0 0 256 94 0",
            ),
            (
                "Lcd2004Elm",
                LCD2004_DUMP_TYPE,
                ElmKind::Lcd2004,
                "225 0 0 282 134 0",
            ),
        ] {
            let e = registry::construct_element(class, 0, 0).expect("constructible");
            assert_eq!(e.kind(), kind);
            assert!(registry::is_ported(tint));
            assert_eq!(registry::kind_for_type(tint), Some(kind));
            assert!(ALL_KINDS.contains(&kind));
            assert!(!is_a(kind, ElmKind::ChipElm));
            assert_eq!(e.post_count(), 16);
            assert_eq!((e.post(5).x, e.post(5).y), (80, 0), "E");
            assert_eq!((e.post(15).x, e.post(15).y), (240, 0), "K");
            assert_eq!(e.dump(), dump);
        }
    }

    #[test]
    fn the_20x4_module_is_its_own_kind_on_the_same_backpack() {
        let e = registry::construct_element("Lcd2004I2cElm", 32, 48)
            .expect("the menu entry builds a module");
        assert_eq!(e.kind(), ElmKind::Lcd2004I2c);
        assert!(!is_a(ElmKind::Lcd2004I2c, ElmKind::ChipElm));
        assert!(is_a(ElmKind::Lcd2004I2c, ElmKind::CircuitElm));
        assert!(ALL_KINDS.contains(&ElmKind::Lcd2004I2c));
        assert!(registry::is_ported(LCD2004_I2C_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(LCD2004_I2C_DUMP_TYPE),
            Some(ElmKind::Lcd2004I2c)
        );

        // The same four header pins; the board grows with the glass, which
        // holds twenty characters on four lines.
        assert_eq!(e.post_count(), 4);
        assert_eq!((e.post(0).x, e.post(0).y), (32, 64));
        assert_eq!((e.post(3).x, e.post(3).y), (32, 112));
        let line = e.dump();
        assert_eq!(line, "219 32 48 342 174 0 39", "{line}");
        let mut toks = crate::parse::Tokens::new("63");
        let back = LcdI2cElm::undump(LCD2004, 32, 48, 342, 174, 0, &mut toks).expect("it reloads");
        assert_eq!(back.dump(), "219 32 48 342 174 0 63");
        assert_eq!(back.address(), ADDR_PCF8574A);
    }

    #[test]
    fn the_20x4_info_panel_lists_all_four_lines() {
        let mut e = LcdI2cElm::new(LCD2004, 0, 0);
        e.powered = true;
        let lcd = &mut e.bp.lcd;
        lcd.write_byte(false, 0x38); // function set: 8-bit, two lines
        lcd.write_byte(false, 0x0C); // display on
        for (row, text) in ["one", "two", "three", "four"].iter().enumerate() {
            lcd.write_byte(false, 0x80 | [0x00, 0x40, 0x14, 0x54][row]);
            for &b in text.as_bytes() {
                lcd.write_byte(true, b);
            }
        }
        let mut info = vec![String::new(); crate::elm::INFO_LEN];
        e.get_info(&mut info);
        assert_eq!(info[0], "LCD 20x4 (I2C)");
        assert_eq!(
            info[3..7],
            [
                "[one                 ]",
                "[two                 ]",
                "[three               ]",
                "[four                ]"
            ]
        );
        assert_eq!(e.text().len(), 4);
    }

    #[test]
    fn geometry_is_four_posts_down_the_left_edge() {
        let e = LcdI2cElm::new(LCD1602, 100, 64);
        assert_eq!(e.post_count(), 4);
        assert_eq!(e.internal_node_count(), 0);
        assert_eq!(e.voltage_source_count(), 0);
        // GND, VCC, SDA, SCL on a 16-unit pitch, as the module's header runs.
        assert_eq!((e.post(0).x, e.post(0).y), (100, 80));
        assert_eq!((e.post(1).x, e.post(1).y), (100, 96));
        assert_eq!((e.post(2).x, e.post(2).y), (100, 112));
        assert_eq!((e.post(3).x, e.post(3).y), (100, 128));
    }

    #[test]
    fn a_new_module_dumps_and_reloads_as_a_fixed_point() {
        let e = LcdI2cElm::new(LCD1602, 32, 48);
        let line = e.dump();
        assert_eq!(line, "218 32 48 294 134 0 39", "{line}");

        let mut toks = crate::parse::Tokens::new("39");
        let back = LcdI2cElm::undump(LCD1602, 32, 48, 294, 134, 0, &mut toks).expect("it reloads");
        assert_eq!(back.dump(), line);
        assert_eq!(back.address(), ADDR_PCF8574);
    }

    #[test]
    fn the_address_choice_is_the_two_chips_that_exist() {
        let mut e = LcdI2cElm::new(LCD1602, 0, 0);
        let ei = e.edit_info(0).expect("there is an address row");
        assert_eq!(ei.selected(), 0, "a new module is the plain PCF8574");
        assert!(e.edit_info(1).is_none(), "and that is the only row");

        e.set_edit_value(
            0,
            &EditInfo::choice("I2C address", vec![], 1),
            &mut State::default(),
        );
        assert_eq!(e.address(), ADDR_PCF8574A);
        e.set_edit_value(
            0,
            &EditInfo::choice("I2C address", vec![], 0),
            &mut State::default(),
        );
        assert_eq!(e.address(), ADDR_PCF8574);
    }

    #[test]
    fn every_dot_is_drawn_where_its_glyph_puts_it() {
        // The rectangles `draw` emits, read back into dots, must be exactly the
        // glyphs' dots. The first version let a run carry on from one
        // character into the next and grew its width by one dot per lit dot —
        // ignoring the gap between the cells — so wherever a character's last
        // column and the next one's first were both lit, every dot after the
        // jump landed two units to the left. "Hi" happened to have no such
        // pair; "Hello, Arduino!" is full of them.
        let mut lcd = Hd44780::default();
        lcd.write_byte(false, 0x38); // function set: 8-bit, two lines
        lcd.write_byte(false, 0x0C); // display on
        for &b in b"Hello, Arduino!" {
            lcd.write_byte(true, b);
        }
        lcd.write_byte(false, 0x80 | LINE2_BASE);
        for &b in b"uptime 16 s" {
            lcd.write_byte(true, b);
        }

        let (ox, oy) = (7, 11);
        let runs = dot_runs(&lcd, LCD1602, ox, oy);

        let mut drawn = Vec::new();
        for &(x, y, w, h) in &runs {
            assert_eq!(h, DOT, "a run is one dot tall");
            assert_eq!(w % DOT, 0, "a run is a whole number of dots wide");
            // Nothing spills out of its character cell into the gap.
            let cell = (x - ox) / CELL_PITCH_X;
            let cell_end = ox + cell * CELL_PITCH_X + CELL_W as i32 * DOT;
            assert!(
                x + w <= cell_end,
                "run at ({x}, {y}) width {w} leaves its cell"
            );
            for k in 0..w / DOT {
                drawn.push((x + k * DOT, y));
            }
        }

        let mut expected = Vec::new();
        for (line, row) in lcd.visible(LCD1602.cols, LCD1602.lines).iter().enumerate() {
            for (col, &code) in row.iter().enumerate() {
                for (r, bits) in lcd.glyph(code).iter().enumerate() {
                    for c in 0..CELL_W {
                        if bits & (1 << (CELL_W - 1 - c)) != 0 {
                            expected.push((
                                ox + col as i32 * CELL_PITCH_X + c as i32 * DOT,
                                oy + line as i32 * CELL_PITCH_Y + r as i32 * DOT,
                            ));
                        }
                    }
                }
            }
        }

        drawn.sort_unstable();
        expected.sort_unstable();
        assert_eq!(drawn, expected);
        // And the merging still earns its keep. Strokes are thin, so a row is
        // often a single dot: here it is 187 rectangles for 273 dots.
        assert!(
            runs.len() < expected.len(),
            "{} runs for {} dots",
            runs.len(),
            expected.len()
        );
    }

    #[test]
    fn an_older_line_without_an_address_still_loads() {
        // Tail fields are optional everywhere else in this format; a
        // hand-trimmed line falls back to the common module rather than
        // failing to parse and dropping the element.
        let mut toks = crate::parse::Tokens::new("");
        let e = LcdI2cElm::undump(LCD1602, 0, 0, 250, 86, 0, &mut toks).expect("it loads");
        assert_eq!(e.address(), ADDR_PCF8574);
    }
}
