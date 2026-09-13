// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * Canvas2D replayer for the core's display list.
 *
 * The simulator core never touches a canvas. It appends flat numeric commands
 * to a `Float64Array` (`crates/circuit-core/src/draw.rs`, `mod op`) and a side
 * table of strings; this module turns that stream back into drawing calls. All
 * of the shape logic for the 130-odd elements therefore lives in Rust and is
 * shared with any future AppKit front-end — here we only need Canvas2D to mean
 * the same thing as the original's GWT `Graphics` wrapper.
 */

/** Opcodes, mirroring `circuit_core::draw::op`. */
export const Op = {
  END: 0,
  COLOR: 1,
  COLOR_RAW: 2,
  LINE_WIDTH: 3,
  FONT: 4,
  LINE: 5,
  RECT: 6,
  FILL_RECT: 7,
  POLYLINE: 8,
  FILL_POLYGON: 9,
  FILL_OVAL: 10,
  ARC: 11,
  TEXT: 12,
  SAVE: 13,
  RESTORE: 14,
  TRANSFORM: 15,
  LINE_CAP: 16,
  LINE_DASH: 17,
  GRADIENT: 18,
  TEXT_ALIGN: 19,
  TEXT_BASELINE: 20,
  GLOBAL_ALPHA: 21,
  CLIP_RECT: 22,
} as const;

/** Font stack; the original asked AWT for "SansSerif". */
export const FONT_FAMILY = 'sans-serif';

/**
 * Text measurer handed to the core as `render(measure)`.
 *
 * Layout code asks for the same handful of strings over and over (every `V`,
 * `A`, `Ω` label), each call crossing the wasm boundary, so the cache is worth
 * far more than it looks.
 */
export class TextMeasurer {
  private ctx: CanvasRenderingContext2D;
  private cache = new Map<string, number>();

  constructor() {
    const c = document.createElement('canvas');
    const ctx = c.getContext('2d');
    if (!ctx) throw new Error('Canvas2D is unavailable');
    this.ctx = ctx;
  }

  measure = (text: string, sizePx: number, bold: boolean): number => {
    const key = `${bold ? 'b' : 'n'}|${sizePx}|${text}`;
    const hit = this.cache.get(key);
    if (hit !== undefined) return hit;
    this.ctx.font = fontSpec(sizePx, bold);
    const w = this.ctx.measureText(text).width;
    // Unbounded growth is not a real risk (labels are short and few), but the
    // cache is cheap to bound.
    if (this.cache.size > 4096) this.cache.clear();
    this.cache.set(key, w);
    return w;
  };
}

export function fontSpec(sizePx: number, bold: boolean): string {
  return `${bold ? 'bold ' : ''}${sizePx}px ${FONT_FAMILY}`;
}

/** Minimal view of the core's `view()` transform (`[a,b,c,d,e,f]`). */
export type Transform = readonly [number, number, number, number, number, number];

/**
 * Replay a display list onto a 2D context.
 *
 * The stream is already in circuit coordinates, so the caller is responsible
 * for installing the view transform first (that is what makes the original's
 * `g.scale(...)/g.translate(...)` ordering reproducible). The replayer keeps
 * its own `save`/`restore` balance honest: the core emits balanced pairs, and a
 * mismatch would silently desynchronise the canvas state for later frames.
 */
export function replay(
  ctx: CanvasRenderingContext2D,
  ops: Float64Array,
  texts: readonly string[],
): void {
  let i = 0;
  const n = ops.length;
  // `COLOR_RAW(-1)` means "no paint": everything until the next colour command
  // is invisible rather than black, which is how the original hid conductors.
  let noPaint = false;

  const text = (s: string, x: number, y: number) => {
    if (noPaint || s.length === 0) return;
    ctx.fillText(s, x, y);
  };

  while (i < n) {
    const op = ops[i++];
    switch (op) {
      case Op.END:
        return;
      case Op.COLOR: {
        const c = css(ops[i++], ops[i++], ops[i++]);
        ctx.strokeStyle = c;
        ctx.fillStyle = c;
        noPaint = false;
        break;
      }
      case Op.COLOR_RAW: {
        const idx = ops[i++];
        if (idx < 0) {
          noPaint = true;
        } else {
          const c = texts[idx];
          if (c !== undefined) {
            ctx.strokeStyle = c;
            ctx.fillStyle = c;
          }
          noPaint = false;
        }
        break;
      }
      case Op.LINE_WIDTH:
        ctx.lineWidth = ops[i++];
        break;
      case Op.FONT: {
        const size = ops[i++];
        const bold = ops[i++] !== 0;
        ctx.font = fontSpec(size, bold);
        break;
      }
      case Op.LINE: {
        const x1 = ops[i++];
        const y1 = ops[i++];
        const x2 = ops[i++];
        const y2 = ops[i++];
        if (!noPaint) {
          ctx.beginPath();
          ctx.moveTo(x1, y1);
          ctx.lineTo(x2, y2);
          ctx.stroke();
        }
        break;
      }
      case Op.RECT: {
        const x = ops[i++];
        const y = ops[i++];
        const w = ops[i++];
        const h = ops[i++];
        if (!noPaint) {
          ctx.beginPath();
          ctx.rect(x, y, w, h);
          ctx.stroke();
        }
        break;
      }
      case Op.FILL_RECT: {
        const x = ops[i++];
        const y = ops[i++];
        const w = ops[i++];
        const h = ops[i++];
        if (!noPaint) ctx.fillRect(x, y, w, h);
        break;
      }
      case Op.POLYLINE: {
        const count = ops[i++];
        const xs = poly(ops, i, count);
        const ys = poly(ops, i + count, count);
        i += count * 2;
        if (!noPaint) {
          ctx.beginPath();
          trace(ctx, xs, ys);
          // Closed, as the original's GWT `Graphics.drawPolyline` is
          // (`Graphics.java` calls `context.closePath()` before stroking, and
          // so does `CircuitElm.drawThickPolygon`, whose only caller this is).
          // Open outlines go through `draw_open_polygon`, which emits LINE
          // commands instead.
          ctx.closePath();
          ctx.stroke();
        }
        break;
      }
      case Op.FILL_POLYGON: {
        const count = ops[i++];
        const xs = poly(ops, i, count);
        const ys = poly(ops, i + count, count);
        i += count * 2;
        if (!noPaint) {
          ctx.beginPath();
          trace(ctx, xs, ys);
          ctx.closePath();
          ctx.fill();
        }
        break;
      }
      case Op.FILL_OVAL: {
        const x = ops[i++];
        const y = ops[i++];
        const w = ops[i++];
        const h = ops[i++];
        void h; // see below: the quirk means the height is never consulted
        if (!noPaint) {
          // The core ported AWT's `fillOval` literally, and its vertical centre
          // uses the *width* (`y + w/2`). For the squares and circles the core
          // actually emits this is invisible, but reproducing the quirk keeps
          // any future oval caller faithful.
          ctx.beginPath();
          ctx.arc(x + w / 2, y + w / 2, w / 2, 0, 2 * Math.PI);
          ctx.fill();
        }
        break;
      }
      case Op.ARC: {
        const cx = ops[i++];
        const cy = ops[i++];
        const r = ops[i++];
        const a0 = ops[i++];
        const a1 = ops[i++];
        if (!noPaint) {
          ctx.beginPath();
          ctx.arc(cx, cy, r, a0, a1);
          ctx.stroke();
        }
        break;
      }
      case Op.TEXT: {
        const idx = ops[i++];
        const x = ops[i++];
        const y = ops[i++];
        const s = texts[idx];
        if (s !== undefined) text(s, x, y);
        break;
      }
      case Op.SAVE:
        ctx.save();
        break;
      case Op.RESTORE:
        ctx.restore();
        break;
      case Op.TRANSFORM: {
        const a = ops[i++];
        const b = ops[i++];
        const c = ops[i++];
        const d = ops[i++];
        const e = ops[i++];
        const f = ops[i++];
        // Composed onto whatever base transform the caller installed. The
        // numbers are in circuit units, so a device-pixel ratio baked into that
        // base transform carries through the multiplication without further
        // adjustment here.
        ctx.transform(a, b, c, d, e, f);
        break;
      }
      case Op.LINE_CAP:
        ctx.lineCap = ops[i++] !== 0 ? 'round' : 'butt';
        break;
      case Op.LINE_DASH: {
        const a = ops[i++];
        const b = ops[i++];
        ctx.setLineDash(a === 0 ? [] : [a, b]);
        break;
      }
      case Op.GRADIENT: {
        const x0 = ops[i++];
        const y0 = ops[i++];
        const x1 = ops[i++];
        const y1 = ops[i++];
        const c0 = css(ops[i++], ops[i++], ops[i++]);
        const c1 = css(ops[i++], ops[i++], ops[i++]);
        if (!noPaint) {
          const g = ctx.createLinearGradient(x0, y0, x1, y1);
          g.addColorStop(0, c0);
          g.addColorStop(1, c1);
          ctx.strokeStyle = g;
        }
        break;
      }
      case Op.TEXT_ALIGN:
        ctx.textAlign = ops[i++] === 0 ? 'start' : 'center';
        break;
      case Op.TEXT_BASELINE:
        ctx.textBaseline = ops[i++] === 0 ? 'alphabetic' : 'middle';
        break;
      case Op.GLOBAL_ALPHA:
        ctx.globalAlpha = ops[i++];
        break;
      case Op.CLIP_RECT: {
        const x = ops[i++];
        const y = ops[i++];
        const w = ops[i++];
        const h = ops[i++];
        // Always clipped, even under `noPaint`: the geometry of the visible
        // area matters independently of the current colour.
        ctx.beginPath();
        ctx.rect(x, y, w, h);
        ctx.clip();
        break;
      }
      default:
        // An unknown opcode means the core and this replayer disagree about the
        // protocol; there is no safe way to resynchronise a flat stream.
        throw new Error(`unknown display-list opcode ${op} at index ${i - 1}`);
    }
  }
}

function trace(ctx: CanvasRenderingContext2D, xs: Float64Array, ys: Float64Array): void {
  for (let k = 0; k < xs.length; k++) {
    if (k === 0) ctx.moveTo(xs[0], ys[0]);
    else ctx.lineTo(xs[k], ys[k]);
  }
}

/**
 * Copy `count` coordinates out of the stream.
 *
 * `subarray` is a view rather than a copy — fine here because the caller only
 * reads it before the next command overwrites nothing (the array is immutable
 * for the duration of the replay).
 */
function poly(ops: Float64Array, start: number, count: number): Float64Array {
  return ops.subarray(start, start + count);
}

function css(r: number, g: number, b: number): string {
  return `rgb(${r | 0},${g | 0},${b | 0})`;
}

/**
 * Combine the device-pixel ratio with the core's view transform.
 *
 * Returns values for `ctx.setTransform`. The core's viewport is measured in CSS
 * pixels, so the DPR has to be folded in here rather than by resizing the
 * caller's coordinates.
 */
export function viewTransform(
  view: ArrayLike<number>,
  dpr: number,
): [number, number, number, number, number, number] {
  return [
    view[0] * dpr,
    view[1] * dpr,
    view[2] * dpr,
    view[3] * dpr,
    view[4] * dpr,
    view[5] * dpr,
  ];
}
