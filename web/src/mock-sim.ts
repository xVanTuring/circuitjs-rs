// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * A stand-in for the wasm `Sim`.
 *
 * `crates/circuit-wasm` is a thin `wasm-bindgen` wrapper around
 * `circuit-core`, and the two are built independently of this front-end. Until
 * `web/pkg/circuit_wasm.js` exists — and whenever it fails to load — the app
 * falls back to this class so the UI, the menus, the dialogs and the smoke test
 * all stay exercisable (`?mock=1` forces it).
 *
 * It is *not* a simulator: it solves DC circuits made of wires, resistors,
 * ideal voltage sources, current sources and grounds by nodal analysis, which
 * is enough to draw something sensible and to make the smoke test's node
 * voltage meaningful. Everything else is drawn from its bounding box. It
 * implements exactly the frozen `Sim` surface so swapping it out changes
 * nothing above this file.
 */

import { Op } from './renderer';
import { OHM, fmt, unitText } from './units';

const num = (s: string | undefined, dflt = 0): number => {
  const v = Number(s);
  return s !== undefined && Number.isFinite(v) ? v : dflt;
};

// ---------------------------------------------------------------------------
// element catalogue: what the mock can name and roughly draw
// ---------------------------------------------------------------------------

const CHAR_CLASS: Record<string, string> = {
  w: 'WireElm',
  r: 'ResistorElm',
  g: 'GroundElm',
  R: 'RailElm',
  v: 'DCVoltageElm',
  c: 'CapacitorElm',
  l: 'InductorElm',
  i: 'CurrentElm',
  s: 'SwitchElm',
  S: 'Switch2Elm',
  L: 'LogicInputElm',
  M: 'LogicOutputElm',
  x: 'TextElm',
  b: 'BoxElm',
  d: 'DiodeElm',
  z: 'ZenerElm',
  t: 'NTransistorElm',
  f: 'NMosfetElm',
  I: 'InverterElm',
  p: 'ProbeElm',
  O: 'OutputElm',
};

const CODE_CLASS: Record<number, string> = {
  150: 'AndGateElm',
  151: 'NandGateElm',
  152: 'OrGateElm',
  153: 'NorGateElm',
  154: 'XorGateElm',
  162: 'LEDElm',
  172: 'VarRailElm',
  207: 'LabeledNodeElm',
  209: 'PolarCapacitorElm',
};

const CLASS_CODE = new Map<string, string>();
for (const [ch, cls] of Object.entries(CHAR_CLASS)) CLASS_CODE.set(cls, ch);
for (const [code, cls] of Object.entries(CODE_CLASS)) CLASS_CODE.set(cls, code);
CLASS_CODE.set('ACVoltageElm', 'v');
CLASS_CODE.set('ACRailElm', 'R');
CLASS_CODE.set('SquareRailElm', 'R');
CLASS_CODE.set('NoiseElm', 'R');
CLASS_CODE.set('VoltageElm', 'v');
CLASS_CODE.set('TransistorElm', 't');
CLASS_CODE.set('PTransistorElm', 't');
CLASS_CODE.set('MosfetElm', 'f');
CLASS_CODE.set('PMosfetElm', 'f');
CLASS_CODE.set('PolarCapacitorElm', '209');
CLASS_CODE.set('LabeledNodeElm', '207');
CLASS_CODE.set('LEDElm', '162');
CLASS_CODE.set('VarRailElm', '172');

interface MockElm {
  tint: string;
  cls: string;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  flags: number;
  toks: string[];
  selected: boolean;
  /** Solver-visible value: resistance for a resistor, volts for a source, ... */
  value: number;
  closed: boolean;
  nodeA: number;
  nodeB: number;
  volts: number[];
  bbox: [number, number, number, number];
}

function postCount(cls: string): number {
  return cls === 'GroundElm' || cls === 'RailElm' || cls === 'VarRailElm' || cls === 'OutputElm'
    ? 1
    : 2;
}

/** Classes the mock models as an ideal voltage source between their two posts. */
function isVoltageSource(cls: string): boolean {
  return cls === 'DCVoltageElm' || cls === 'ACVoltageElm' || cls === 'VoltageElm';
}

/** Classes the mock models as an ideal source from ground to their single post. */
function isOneTerminalSource(cls: string): boolean {
  return (
    cls === 'RailElm' || cls === 'ACRailElm' || cls === 'SquareRailElm' || cls === 'VarRailElm'
  );
}

function textOf(toks: string[], i: number): string {
  // Text elements store their label as a trailing quoted string.
  const rest = toks.slice(i).join(' ');
  return rest.replace(/^"|"$/g, '');
}

// ---------------------------------------------------------------------------
// The simulator stand-in
// ---------------------------------------------------------------------------

const OPTION_NAMES = [
  'speed',
  'currentSpeed',
  'powerBrightness',
  'showCurrent',
  'showVoltage',
  'showPower',
  'showValues',
  'smallGrid',
  'whiteBackground',
  'conventionalCurrent',
  'euroResistors',
  'running',
];

export class MockSim {
  static version(): string {
    return 'mock-0.1';
  }

  private elms: MockElm[] = [];
  private textList: string[] = [];
  private header = {
    flags: 1,
    maxTimeStep: 5e-6,
    iterCount: 10,
    currentSpeed: 50,
    voltageRange: 5,
    powerBrightness: 50,
    minTimeStep: 50e-12,
  };
  private opts: Record<string, number> = {
    speed: 117,
    currentSpeed: 50,
    powerBrightness: 50,
    showCurrent: 1,
    showVoltage: 1,
    showPower: 0,
    showValues: 1,
    smallGrid: 0,
    whiteBackground: 0,
    conventionalCurrent: 1,
    euroResistors: 0,
    running: 1,
  };
  private t = 0;
  private stepCount = 0;
  private runningFlag = true;
  private viewport = { w: 800, h: 600 };
  private camera = [1, 0, 0, 1, 0, 0];
  private _title = '';
  private mouseIdx = -1;
  private mode = 'Select';
  private adding: string | null = null;
  private dragFrom: { x: number; y: number; elm: number } | null = null;
  private undoStack: string[] = [];
  private redoStack: string[] = [];
  private clipboard = '';
  private selectionRect: [number, number, number, number] | null = null;

  constructor() {}

  // ---- document ----------------------------------------------------------

  load(text: string): number {
    this.elms = [];
    this.textList = [];
    this.t = 0;
    this.stepCount = 0;
    let skipped = 0;
    for (const raw of text.split(/\r?\n/)) {
      const line = raw.trim();
      if (!line) continue;
      const toks = line.split(/\s+/);
      const head = toks[0];
      if (head === '$') {
        this.header = {
          flags: num(toks[1], 1),
          maxTimeStep: num(toks[2], 5e-6),
          iterCount: num(toks[3], 10),
          currentSpeed: num(toks[4], 50),
          voltageRange: num(toks[5], 5),
          powerBrightness: num(toks[6], 50),
          minTimeStep: num(toks[7], 50e-12),
        };
        this.opts.currentSpeed = this.header.currentSpeed;
        this.opts.powerBrightness = this.header.powerBrightness;
        this.opts.speed =
          this.header.iterCount <= 0 ? 0 : Math.log(10 * this.header.iterCount) * 24 + 61.5;
        this.opts.showVoltage = this.header.flags & 4 ? 0 : 1;
        this.opts.showPower = this.header.flags & 8 ? 1 : 0;
        this.opts.showValues = this.header.flags & 16 ? 0 : 1;
        this.opts.smallGrid = this.header.flags & 2 ? 1 : 0;
        continue;
      }
      if (head.startsWith('#')) continue;
      const cls = this.classFor(head);
      if (!cls) {
        skipped++;
        continue;
      }
      this.elms.push(this.makeElm(head, cls, toks));
    }
    this.solve();
    return skipped;
  }

  private classFor(head: string): string | null {
    if (/^\d+$/.test(head)) return CODE_CLASS[Number(head)] ?? null;
    return CHAR_CLASS[head] ?? null;
  }

  private makeElm(head: string, cls: string, toks: string[]): MockElm {
    const e: MockElm = {
      tint: head,
      cls,
      x1: num(toks[1]),
      y1: num(toks[2]),
      x2: num(toks[3]),
      y2: num(toks[4]),
      flags: num(toks[5]),
      toks,
      selected: false,
      value: 0,
      closed: false,
      nodeA: -1,
      nodeB: -1,
      volts: [0, 0],
      bbox: [0, 0, 0, 0],
    };
    switch (cls) {
      case 'ResistorElm':
        e.value = num(toks[6], 1000);
        break;
      case 'CapacitorElm':
      case 'PolarCapacitorElm':
        e.value = num(toks[6], 1e-5);
        break;
      case 'InductorElm':
        e.value = num(toks[6], 1e-3);
        break;
      case 'DCVoltageElm':
      case 'ACVoltageElm':
      case 'VoltageElm':
        e.value = num(toks[8], 5) + num(toks[9], 0);
        break;
      case 'RailElm':
      case 'ACRailElm':
      case 'SquareRailElm':
      case 'VarRailElm':
        e.value = num(toks[6], 5);
        break;
      case 'CurrentElm':
        e.value = num(toks[6], 0.01);
        break;
      case 'SwitchElm':
        e.closed = num(toks[6], 1) === 0 || toks[7] === 'true';
        break;
      case 'Switch2Elm':
        e.closed = num(toks[6], 0) === 0;
        break;
      default:
        e.value = 0;
        break;
    }
    return e;
  }

  dump(): string {
    const h = this.header;
    const lines = [
      `$ ${h.flags} ${h.maxTimeStep} ${h.iterCount} ${h.currentSpeed} ${h.voltageRange} ${h.powerBrightness} ${h.minTimeStep}`,
    ];
    for (const e of this.elms) lines.push(e.toks.join(' '));
    return lines.join('\n') + '\n';
  }

  title(): string {
    return this._title;
  }

  setTitle(t: string): void {
    this._title = t;
  }

  circuitId(): string {
    return this.dump();
  }

  /** Parses the `setuplist.txt` form; `-` pops the current menu. */
  setSetupList(text: string): string {
    const out: { kind: string; label: string; file: string }[] = [];
    for (const raw of text.split(/\r?\n/)) {
      const line = raw.trim();
      if (!line || line.startsWith('#')) continue;
      if (line.startsWith('+')) {
        out.push({ kind: 'menu', label: line.slice(1).trim(), file: '' });
      } else if (line.startsWith('-')) {
        out.push({ kind: 'menu', label: '', file: '' });
      } else {
        const isDefault = line.startsWith('>');
        const body = isDefault ? line.slice(1) : line;
        const sp = body.indexOf(' ');
        if (sp < 0) continue;
        out.push({
          kind: isDefault ? 'default' : 'item',
          file: body.slice(0, sp),
          label: body.slice(sp + 1).trim(),
        });
      }
    }
    return JSON.stringify(out);
  }

  // ---- options ----------------------------------------------------------

  optionNames(): string {
    return OPTION_NAMES.join(' ');
  }

  option(name: string): number {
    return this.opts[name] ?? 0;
  }

  setOption(name: string, v: number): boolean {
    if (!(name in this.opts)) return false;
    this.opts[name] = v;
    if (name === 'speed') {
      this.header.iterCount = v === 0 ? 0 : Math.exp((v - 61) / 24) / 10;
    }
    if (name === 'showVoltage' && v) this.opts.showPower = 0;
    if (name === 'showPower' && v) this.opts.showVoltage = 0;
    return true;
  }

  // ---- clock ------------------------------------------------------------

  runFrame(elapsedMs: number): void {
    this.run(elapsedMs);
  }

  run(elapsedMs: number): void {
    if (!this.runningFlag) return;
    // The mock has no reactive elements, so "time stepping" only advances the
    // clock; the DC solution is unchanged.
    const steps = Math.max(1, Math.min(200, Math.round(elapsedMs)));
    this.stepCount += steps;
    this.t += steps * this.timeStep() * Math.max(1, this.header.iterCount);
  }

  setRunning(r: boolean): void {
    this.runningFlag = r;
  }

  running(): boolean {
    return this.runningFlag;
  }

  reset(): void {
    this.t = 0;
    this.stepCount = 0;
    this.solve();
  }

  time(): number {
    return this.t;
  }

  timeStep(): number {
    return this.header.maxTimeStep;
  }

  stopMessage(): string {
    return '';
  }

  steps(): number {
    return this.stepCount;
  }

  // ---- view -------------------------------------------------------------

  setViewport(w: number, h: number): void {
    this.viewport = { w, h };
  }

  view(): Float64Array {
    return Float64Array.from(this.camera);
  }

  pan(dx: number, dy: number): void {
    this.camera[4] += dx;
    this.camera[5] += dy;
  }

  zoom(factor: number, sx: number, sy: number): void {
    const old = this.camera[0];
    const next = Math.min(2.5, Math.max(0.2, old * factor));
    if (next === old) return;
    const [cx, cy] = this.toCircuit(sx, sy);
    this.camera[0] = next;
    this.camera[3] = next;
    this.camera[4] = sx - cx * next;
    this.camera[5] = sy - cy * next;
  }

  zoomToFit(): void {
    if (this.elms.length === 0) return;
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const e of this.elms) {
      minX = Math.min(minX, e.x1, e.x2);
      minY = Math.min(minY, e.y1, e.y2);
      maxX = Math.max(maxX, e.x1, e.x2);
      maxY = Math.max(maxY, e.y1, e.y2);
    }
    const w = maxX - minX + 140;
    const h = maxY - minY + 100;
    const scale = Math.min(1.5, Math.max(0.2, Math.min(this.viewport.w / w, this.viewport.h / h)));
    this.camera[0] = scale;
    this.camera[3] = scale;
    this.camera[4] = this.viewport.w / 2 - ((minX + maxX) / 2) * scale;
    this.camera[5] = this.viewport.h / 2 - ((minY + maxY) / 2) * scale;
  }

  toCircuit(sx: number, sy: number): Float64Array {
    return Float64Array.from([
      Math.trunc((sx - this.camera[4]) / this.camera[0]),
      Math.trunc((sy - this.camera[5]) / this.camera[3]),
    ]);
  }

  posts(): Float64Array {
    const out: number[] = [];
    for (const e of this.elms) {
      out.push(e.x1, e.y1);
      if (postCount(e.cls) > 1) out.push(e.x2, e.y2);
    }
    return Float64Array.from(out);
  }

  badPosts(): Float64Array {
    return Float64Array.from([]);
  }

  // ---- input ------------------------------------------------------------

  private circuitPoint(x: number, y: number): [number, number] {
    return [Math.trunc((x - this.camera[4]) / this.camera[0]), Math.trunc((y - this.camera[5]) / this.camera[3])];
  }

  private snap(v: number): number {
    const size = this.opts.smallGrid ? 8 : 16;
    return (v + size / 2 - 1) & ~(size - 1);
  }

  private hitTest(gx: number, gy: number): number {
    for (let i = this.elms.length - 1; i >= 0; i--) {
      const e = this.elms[i];
      const x1 = Math.min(e.x1, e.x2) - 8;
      const y1 = Math.min(e.y1, e.y2) - 8;
      const x2 = Math.max(e.x1, e.x2) + 8;
      const y2 = Math.max(e.y1, e.y2) + 8;
      if (gx >= x1 && gx <= x2 && gy >= y1 && gy <= y2) return i;
    }
    return -1;
  }

  mouseMove(x: number, y: number): void {
    const [gx, gy] = this.circuitPoint(x, y);
    this.mouseIdx = this.hitTest(gx, gy);
  }

  mouseDown(x: number, y: number, mods: number): void {
    const [gx, gy] = this.circuitPoint(x, y);
    this.pushUndo();
    if (this.mode === 'AddElm' && this.adding) {
      const sx = this.snap(gx);
      const sy = this.snap(gy);
      const tint = CLASS_CODE.get(this.adding) ?? 'r';
      const toks =
        this.adding === 'ResistorElm'
          ? [tint, `${sx}`, `${sy}`, `${sx}`, `${sy}`, '0', '1000']
          : [tint, `${sx}`, `${sy}`, `${sx}`, `${sy}`, '0'];
      const elm = this.makeElm(tint, this.adding, toks);
      this.elms.push(elm);
      this.dragFrom = { x: sx, y: sy, elm: this.elms.length - 1 };
      return;
    }
    const hit = this.hitTest(gx, gy);
    this.mouseIdx = hit;
    if (mods & 2) {
      // Ctrl/Cmd-click clears the selection instead of dragging.
      this.elms.forEach((e) => (e.selected = false));
      return;
    }
    if (hit >= 0) {
      const e = this.elms[hit];
      if (e.cls === 'SwitchElm' || e.cls === 'Switch2Elm') {
        e.closed = !e.closed;
        this.solve();
        return;
      }
      if (e.selected) {
        this.dragFrom = { x: gx, y: gy, elm: hit };
        return;
      }
      if (mods & 1) {
        e.selected = true;
      } else {
        this.elms.forEach((x2, i) => (x2.selected = i === hit));
      }
      this.dragFrom = { x: gx, y: gy, elm: hit };
    } else {
      this.elms.forEach((e) => (e.selected = false));
      this.dragFrom = { x: gx, y: gy, elm: -1 };
      this.selectionRect = [gx, gy, gx, gy];
    }
  }

  mouseDrag(x: number, y: number): void {
    const [gx, gy] = this.circuitPoint(x, y);
    if (!this.dragFrom) return;
    if (this.mode === 'AddElm') {
      const e = this.elms[this.dragFrom.elm];
      e.x2 = this.snap(gx);
      e.y2 = this.snap(gy);
      e.bbox = [e.x1, e.y1, e.x2, e.y2];
      return;
    }
    if (this.dragFrom.elm < 0) {
      this.selectionRect = [this.dragFrom.x, this.dragFrom.y, gx, gy];
      const [x0, x1] = [Math.min(this.dragFrom.x, gx), Math.max(this.dragFrom.x, gx)];
      const [y0, y1] = [Math.min(this.dragFrom.y, gy), Math.max(this.dragFrom.y, gy)];
      this.elms.forEach((e) => {
        if (e.x1 >= x0 && e.x1 <= x1 && e.y1 >= y0 && e.y1 <= y1) e.selected = true;
      });
      return;
    }
    const dx = this.snap(gx - this.dragFrom.x);
    const dy = this.snap(gy - this.dragFrom.y);
    if (dx === 0 && dy === 0) return;
    for (const e of this.elms) {
      if (!e.selected) continue;
      e.x1 += dx;
      e.y1 += dy;
      e.x2 += dx;
      e.y2 += dy;
      e.toks[1] = `${e.x1}`;
      e.toks[2] = `${e.y1}`;
      e.toks[3] = `${e.x2}`;
      e.toks[4] = `${e.y2}`;
    }
    this.dragFrom = { x: gx, y: gy, elm: this.dragFrom.elm };
    this.solve();
  }

  mouseUp(_x: number, _y: number): void {
    if (this.mode === 'AddElm' && this.dragFrom) {
      const e = this.elms[this.dragFrom.elm];
      if (e.x1 === e.x2 && e.y1 === e.y2) this.elms.splice(this.dragFrom.elm, 1);
      else {
        e.toks[3] = `${e.x2}`;
        e.toks[4] = `${e.y2}`;
      }
      this.mode = 'Select';
      this.adding = null;
    }
    this.dragFrom = null;
    this.selectionRect = null;
    this.solve();
  }

  wheel(delta: number, x: number, y: number): void {
    this.zoom(delta < 0 ? 1.1 : 1 / 1.1, x, y);
  }

  key(k: string, _mods: number): boolean {
    switch (k) {
      case 'Delete':
      case 'Backspace':
        this.deleteSelection();
        return true;
      case 'Escape':
        this.clearSelection();
        return true;
      case 'a':
        this.selectAll();
        return true;
      default:
        return false;
    }
  }

  mouseElm(): number {
    return this.mouseIdx;
  }

  mouseMode(): string {
    return this.mode;
  }

  setMouseMode(mode: string): boolean {
    this.mode = mode;
    this.adding = null;
    return true;
  }

  startAdd(className: string): boolean {
    if (!CLASS_CODE.has(className)) return false;
    this.mode = 'AddElm';
    this.adding = className;
    return true;
  }

  // ---- editing ----------------------------------------------------------

  selectAll(): void {
    this.elms.forEach((e) => (e.selected = true));
  }

  clearSelection(): void {
    this.elms.forEach((e) => (e.selected = false));
  }

  deleteSelection(): void {
    this.pushUndo();
    this.elms = this.elms.filter((e) => !e.selected);
    this.solve();
  }

  private selectionDump(): string {
    return this.elms
      .filter((e) => e.selected)
      .map((e) => e.toks.join(' '))
      .join('\n');
  }

  copy(): void {
    this.clipboard = this.selectionDump();
  }

  cut(): void {
    this.copy();
    this.deleteSelection();
  }

  paste(): void {
    if (!this.clipboard.trim()) return;
    this.pushUndo();
    for (const line of this.clipboard.split('\n')) {
      const toks = line.split(/\s+/);
      const cls = this.classFor(toks[0]);
      if (!cls) continue;
      const e = this.makeElm(toks[0], cls, [...toks]);
      e.x1 += 16;
      e.y1 += 16;
      e.x2 += 16;
      e.y2 += 16;
      e.toks[1] = `${e.x1}`;
      e.toks[2] = `${e.y1}`;
      e.toks[3] = `${e.x2}`;
      e.toks[4] = `${e.y2}`;
      e.selected = true;
      this.elms.push(e);
    }
    this.solve();
  }

  duplicate(): void {
    this.copy();
    this.paste();
  }

  pushUndo(): void {
    this.undoStack.push(this.dump());
    if (this.undoStack.length > 100) this.undoStack.shift();
    this.redoStack.length = 0;
  }

  undo(): boolean {
    const prev = this.undoStack.pop();
    if (prev === undefined) return false;
    this.redoStack.push(this.dump());
    this.load(prev);
    return true;
  }

  redo(): boolean {
    const next = this.redoStack.pop();
    if (next === undefined) return false;
    this.undoStack.push(this.dump());
    this.load(next);
    return true;
  }

  canUndo(): boolean {
    return this.undoStack.length > 0;
  }

  canRedo(): boolean {
    return this.redoStack.length > 0;
  }

  elementCount(): number {
    return this.elms.length;
  }

  elementInfo(i: number): string {
    const e = this.elms[i];
    if (!e) return '{}';
    const posts: [number, number][] = [[e.x1, e.y1]];
    if (postCount(e.cls) > 1) posts.push([e.x2, e.y2]);
    const bbox = this.bboxOf(e);
    return JSON.stringify({
      kind: e.tint,
      name: e.cls,
      dumpType: /^\d+$/.test(e.tint) ? Number(e.tint) : e.tint.charCodeAt(0),
      x: e.x1,
      y: e.y1,
      x2: e.x2,
      y2: e.y2,
      bbox,
      posts,
      selected: e.selected,
      isSwitch: e.cls === 'SwitchElm' || e.cls === 'Switch2Elm',
      switchRect: [Math.min(e.x1, e.x2) - 4, Math.min(e.y1, e.y2) - 4, Math.abs(e.x2 - e.x1) + 8, Math.abs(e.y2 - e.y1) + 8],
    });
  }

  private bboxOf(e: MockElm): [number, number, number, number] {
    const x = Math.min(e.x1, e.x2) - 8;
    const y = Math.min(e.y1, e.y2) - 8;
    return [x, y, Math.abs(e.x2 - e.x1) + 16, Math.abs(e.y2 - e.y1) + 16];
  }

  editRows(i: number): string {
    const e = this.elms[i];
    if (!e) return '[]';
    switch (e.cls) {
      case 'ResistorElm':
        return JSON.stringify([{ name: 'Resistance', value: e.value, widget: 'text', dimensionless: false }]);
      case 'CapacitorElm':
      case 'PolarCapacitorElm':
        return JSON.stringify([{ name: 'Capacitance', value: e.value, widget: 'text', dimensionless: false }]);
      case 'InductorElm':
        return JSON.stringify([{ name: 'Inductance', value: e.value, widget: 'text', dimensionless: false }]);
      case 'DCVoltageElm':
      case 'VoltageElm':
      case 'RailElm':
        return JSON.stringify([{ name: 'Voltage', value: e.value, widget: 'text', dimensionless: false }]);
      case 'CurrentElm':
        return JSON.stringify([{ name: 'Current', value: e.value, widget: 'text', dimensionless: false }]);
      case 'SwitchElm':
      case 'Switch2Elm':
        return JSON.stringify([
          { name: 'Closed', value: e.closed ? 1 : 0, widget: 'checkbox', dimensionless: true },
        ]);
      case 'TextElm':
        return JSON.stringify([
          {
            name: 'Text',
            value: 0,
            widget: 'textarea',
            text: textOf(e.toks, 5),
            dimensionless: true,
          },
        ]);
      default:
        return JSON.stringify([
          {
            name: 'Model',
            value: 0,
            widget: 'choice',
            choices: ['default'],
            selected: 0,
            dimensionless: true,
          },
        ]);
    }
  }

  setEditValue(i: number, row: number, value: number): boolean {
    const e = this.elms[i];
    if (!e) return false;
    this.pushUndo();
    switch (e.cls) {
      case 'ResistorElm':
        e.value = value;
        e.toks[6] = `${value}`;
        break;
      case 'CapacitorElm':
      case 'PolarCapacitorElm':
      case 'InductorElm':
      case 'CurrentElm':
        e.value = value;
        e.toks[6] = `${value}`;
        break;
      case 'DCVoltageElm':
      case 'VoltageElm':
        e.value = value;
        e.toks[8] = `${value}`;
        break;
      case 'RailElm':
        e.value = value;
        e.toks[6] = `${value}`;
        break;
      case 'SwitchElm':
        e.closed = value !== 0;
        e.toks[6] = e.closed ? '0' : '1';
        break;
      default:
        if (row !== 0) return false;
    }
    this.solve();
    return true;
  }

  infoLines(): string {
    const e = this.elms[this.mouseIdx];
    if (e) {
      const lines = [e.cls.replace(/Elm$/, '')];
      if (e.cls === 'ResistorElm') {
        lines.push(`I = ${unitText((e.volts[0] - e.volts[1]) / (e.value || 1), 'A')}`);
        lines.push(`V = ${unitText(e.volts[0] - e.volts[1], 'V')}`);
      } else if (e.volts.length > 0) {
        lines.push(`V = ${unitText(e.volts[0], 'V')}`);
      }
      return lines.join('\n');
    }
    return [`t = ${unitText(this.t, 's')}`, `time step = ${unitText(this.timeStep(), 's')}`].join('\n');
  }

  // ---- rendering --------------------------------------------------------

  texts(): string {
    return this.textList.join('\u001f');
  }

  render(measure: (text: string, sizePx: number, bold: boolean) => number): Float64Array {
    const ops: number[] = [];
    const texts: string[] = [];
    const intern = (s: string): number => {
      const i = texts.indexOf(s);
      if (i >= 0) return i;
      texts.push(s);
      return texts.length - 1;
    };
    const color = (r: number, g: number, b: number): void => {
      ops.push(Op.COLOR, r, g, b);
    };
    const white = this.opts.whiteBackground ? 0 : 255;
    const bg = this.opts.whiteBackground ? 255 : 0;
    color(white, white, white);
    void bg;

    const voltageColor = (v: number): [number, number, number] => {
      if (!this.opts.showVoltage) return [white, white, white];
      const range = this.header.voltageRange || 5;
      const c = Math.max(0, Math.min(31, Math.round(((v + range) * 31) / (range * 2))));
      const t = c / 31;
      if (t < 0.5) {
        const k = t * 2;
        return [128 + (0 - 128) * k, 128 + (255 - 128) * k, 128 + (0 - 128) * k];
      }
      const k = (t - 0.5) * 2;
      return [0 + (255 - 0) * k, 255 + (0 - 255) * k, 0 + (0 - 0) * k];
    };

    for (let i = 0; i < this.elms.length; i++) {
      const e = this.elms[i];
      const hot = e.selected || i === this.mouseIdx;
      const v0 = e.volts[0] ?? 0;
      const v1 = e.volts[1] ?? v0;
      if (hot) color(0, 255, 255);
      else {
        const c = voltageColor(e.cls === 'GroundElm' ? 0 : v0);
        color(c[0], c[1], c[2]);
      }
      ops.push(Op.LINE_WIDTH, e.cls === 'WireElm' ? (hot ? 3 : 1) : 3);
      this.drawLead(ops, e.x1, e.y1, e.x2, e.y2);

      switch (e.cls) {
        case 'ResistorElm':
          this.drawResistor(ops, e);
          break;
        case 'CapacitorElm':
        case 'PolarCapacitorElm':
          this.drawCapacitor(ops, e);
          break;
        case 'InductorElm':
          this.drawInductor(ops, e);
          break;
        case 'GroundElm':
          this.drawGround(ops, e);
          break;
        case 'DCVoltageElm':
        case 'ACVoltageElm':
        case 'VoltageElm':
        case 'RailElm':
        case 'ACRailElm':
        case 'SquareRailElm':
        case 'VarRailElm':
          this.drawSource(ops, e, intern, measure);
          break;
        case 'SwitchElm':
        case 'Switch2Elm':
          this.drawSwitch(ops, e);
          break;
        case 'OutputElm': {
          if (e.flags & 1) {
            const s = unitText(e.volts[0] ?? 0, 'V');
            const w = measure(s, 14, hot);
            ops.push(Op.FONT, 14, hot ? 1 : 0);
            ops.push(Op.TEXT, intern(s), Math.round(e.x2 + 4), Math.round(e.y2 + 5));
            void w;
          }
          break;
        }
        case 'TextElm': {
          const s = textOf(e.toks, 5);
          ops.push(Op.FONT, 14, hot ? 1 : 0);
          ops.push(Op.TEXT, intern(s), e.x1, e.y2);
          break;
        }
        case 'LogicInputElm':
        case 'LogicOutputElm': {
          const s = (e.volts[0] ?? 0) > 2.5 ? '1' : '0';
          ops.push(Op.FONT, 12, 0);
          ops.push(Op.TEXT, intern(s), (e.x1 + e.x2) / 2, (e.y1 + e.y2) / 2);
          break;
        }
        default:
          ops.push(Op.RECT, Math.min(e.x1, e.x2) - 6, Math.min(e.y1, e.y2) - 6, Math.abs(e.x2 - e.x1) + 12, Math.abs(e.y2 - e.y1) + 12);
          break;
      }

      if (this.opts.showValues && (e.cls === 'ResistorElm' || e.cls === 'CapacitorElm' || e.cls === 'InductorElm')) {
        const unit = e.cls === 'ResistorElm' ? OHM : e.cls === 'CapacitorElm' ? 'F' : 'H';
        const s = e.cls === 'ResistorElm' ? unitText(e.value, unit) : `${fmt(e.value)} ${unit}`;
        ops.push(Op.FONT, 12, 0);
        const w = measure(s, 12, false);
        ops.push(Op.TEXT, intern(s), Math.round((e.x1 + e.x2) / 2 - w / 2), Math.round((e.y1 + e.y2) / 2 - 8));
      }

      // V = ... annotations, and the current dots the original draws on wires.
      if (this.opts.showValues && (e.cls === 'ResistorElm' || e.cls === 'WireElm')) {
        const v = Math.abs(v0 - v1) > 1e-9 ? v0 - v1 : v0;
        const s = unitText(v, 'V');
        ops.push(Op.FONT, 12, 0);
        ops.push(Op.TEXT, intern(s), Math.round((e.x1 + e.x2) / 2 + 6), Math.round((e.y1 + e.y2) / 2 + 14));
      }
      if (this.opts.showCurrent && e.cls === 'WireElm') {
        const c = this.currentColor();
        color(c[0], c[1], c[2]);
        ops.push(Op.FILL_OVAL, Math.round((e.x1 + e.x2) / 2) - 2, Math.round((e.y1 + e.y2) / 2) - 2, 5, 5);
      }
    }

    // Posts last, as the core does.
    for (const e of this.elms) {
      const n = postCount(e.cls);
      for (let p = 0; p < n; p++) {
        const px = p === 0 ? e.x1 : e.x2;
        const py = p === 0 ? e.y1 : e.y2;
        color(255, 255, 255);
        ops.push(Op.FILL_OVAL, px - 3, py - 3, 7, 7);
      }
    }

    if (this.selectionRect) {
      const [x0, y0, x1, y1] = this.selectionRect;
      color(255, 255, 255);
      ops.push(
        Op.RECT,
        Math.min(x0, x1),
        Math.min(y0, y1),
        Math.abs(x1 - x0),
        Math.abs(y1 - y0),
      );
    }

    ops.push(Op.END);
    this.textList = texts;
    return Float64Array.from(ops);
  }

  private currentColor(): [number, number, number] {
    return this.opts.whiteBackground ? [160, 160, 0] : [255, 255, 0];
  }

  private drawLead(ops: number[], x1: number, y1: number, x2: number, y2: number): void {
    ops.push(Op.LINE, x1, y1, x2, y2);
  }

  private drawResistor(ops: number[], e: MockElm): void {
    const midX = (e.x1 + e.x2) / 2;
    const midY = (e.y1 + e.y2) / 2;
    const horizontal = Math.abs(e.x2 - e.x1) > Math.abs(e.y2 - e.y1);
    const w = horizontal ? 40 : 16;
    const h = horizontal ? 16 : 40;
    ops.push(Op.RECT, Math.round(midX - w / 2), Math.round(midY - h / 2), w, h);
  }

  private drawCapacitor(ops: number[], e: MockElm): void {
    const midX = (e.x1 + e.x2) / 2;
    const midY = (e.y1 + e.y2) / 2;
    const horizontal = Math.abs(e.x2 - e.x1) > Math.abs(e.y2 - e.y1);
    const d = 4;
    if (horizontal) {
      ops.push(Op.LINE, Math.round(midX - d), Math.round(midY - 8), Math.round(midX - d), Math.round(midY + 8));
      ops.push(Op.LINE, Math.round(midX + d), Math.round(midY - 8), Math.round(midX + d), Math.round(midY + 8));
    } else {
      ops.push(Op.LINE, Math.round(midX - 8), Math.round(midY - d), Math.round(midX + 8), Math.round(midY - d));
      ops.push(Op.LINE, Math.round(midX - 8), Math.round(midY + d), Math.round(midX + 8), Math.round(midY + d));
    }
  }

  private drawInductor(ops: number[], e: MockElm): void {
    const midX = (e.x1 + e.x2) / 2;
    const midY = (e.y1 + e.y2) / 2;
    const horizontal = Math.abs(e.x2 - e.x1) > Math.abs(e.y2 - e.y1);
    for (let k = -1; k <= 1; k++) {
      const cx = horizontal ? midX + k * 10 : midX;
      const cy = horizontal ? midY : midY + k * 10;
      ops.push(Op.ARC, cx, cy, 5, 0, Math.PI * 2);
    }
  }

  private drawGround(ops: number[], e: MockElm): void {
    for (let k = 0; k < 3; k++) {
      const w = 12 - k * 4;
      ops.push(Op.LINE, e.x1 - w, e.y1 + k * 4, e.x1 + w, e.y1 + k * 4);
    }
  }

  private drawSource(
    ops: number[],
    e: MockElm,
    intern: (s: string) => number,
    measure: (t: string, s: number, b: boolean) => number,
  ): void {
    const midX = (e.x1 + e.x2) / 2;
    const midY = (e.y1 + e.y2) / 2;
    ops.push(Op.ARC, midX, midY, 12, 0, Math.PI * 2);
    const s = unitText(e.value, 'V');
    ops.push(Op.FONT, 12, 0);
    const w = measure(s, 12, false);
    ops.push(Op.TEXT, intern(s), Math.round(midX - w / 2), Math.round(midY - 16));
  }

  private drawSwitch(ops: number[], e: MockElm): void {
    const horizontal = Math.abs(e.x2 - e.x1) > Math.abs(e.y2 - e.y1);
    if (horizontal) {
      const y = e.y1;
      const x0 = Math.min(e.x1, e.x2);
      const x1 = Math.max(e.x1, e.x2);
      ops.push(Op.LINE, x0, y, x0 + 8, y);
      ops.push(Op.LINE, x1 - 8, y, x1, y);
      ops.push(
        Op.LINE,
        x0 + 8,
        y,
        e.closed ? x1 - 8 : x1 - 8,
        e.closed ? y : y - 10,
      );
    } else {
      const x = e.x1;
      const y0 = Math.min(e.y1, e.y2);
      const y1 = Math.max(e.y1, e.y2);
      ops.push(Op.LINE, x, y0, x, y0 + 8);
      ops.push(Op.LINE, x, y1 - 8, x, y1);
      ops.push(Op.LINE, x, y0 + 8, e.closed ? x : x - 10, e.closed ? y1 - 8 : y1 - 8);
    }
  }

  // ---- analysis ---------------------------------------------------------

  /** Union-find over shared post coordinates. */
  private solve(): void {
    const parent = new Map<string, string>();
    const find = (k: string): string => {
      let r = k;
      while (parent.get(r) !== undefined && parent.get(r) !== r) r = parent.get(r)!;
      let c = k;
      while (parent.get(c) !== undefined && parent.get(c) !== c) {
        const n = parent.get(c)!;
        parent.set(c, r);
        c = n;
      }
      return r;
    };
    const union = (a: string, b: string): void => {
      if (!parent.has(a)) parent.set(a, a);
      if (!parent.has(b)) parent.set(b, b);
      const ra = find(a);
      const rb = find(b);
      if (ra !== rb) parent.set(ra, rb);
    };
    const key = (x: number, y: number): string => `${x},${y}`;

    for (const e of this.elms) {
      if (!parent.has(key(e.x1, e.y1))) parent.set(key(e.x1, e.y1), key(e.x1, e.y1));
      if (postCount(e.cls) > 1 && !parent.has(key(e.x2, e.y2))) {
        parent.set(key(e.x2, e.y2), key(e.x2, e.y2));
      }
    }

    // Which net is the reference (node 0)? Mirrors `Simulator::set_ground_node`:
    // a ground element if there is one, otherwise post 0 of the first voltage
    // source — but only when no rail already provides a ground reference. That
    // choice is what makes `voltdivide.txt` (which has no ground element) read
    // 5 V rather than an arbitrary offset.
    const refKeys: string[] = [];
    const grounds = this.elms.filter((e) => e.cls === 'GroundElm');
    if (grounds.length > 0) {
      for (const g of grounds) refKeys.push(key(g.x1, g.y1));
    } else {
      const hasRail = this.elms.some((e) => isOneTerminalSource(e.cls));
      const src = this.elms.find((e) => isVoltageSource(e.cls));
      if (src && !hasRail) refKeys.push(key(src.x1, src.y1));
      else if (this.elms.length > 0) refKeys.push(key(this.elms[0].x1, this.elms[0].y1));
    }
    const refKey = refKeys[0];

    for (const e of this.elms) {
      const isShort =
        e.cls === 'WireElm' ||
        e.cls === 'InductorElm' ||
        ((e.cls === 'SwitchElm' || e.cls === 'Switch2Elm') && e.closed);
      if (isShort && postCount(e.cls) > 1) union(key(e.x1, e.y1), key(e.x2, e.y2));
    }
    for (const k of refKeys) union(k, refKey);

    // Number the nets. The reference net is always 0, so node indices stay
    // 1-based for the matrix.
    const ids = new Map<string, number>();
    let next = 1;
    const idOf = (x: number, y: number): number => {
      const r = find(key(x, y));
      if (r === find(refKey)) return 0;
      const hit = ids.get(r);
      if (hit !== undefined) return hit;
      ids.set(r, next);
      return next++;
    };

    // Voltage sources need one extra unknown each (their branch current), so
    // they are collected first and given rows once the node count is known.
    const sources: { elm: MockElm; a: number; b: number; row: number }[] = [];
    for (const e of this.elms) {
      e.nodeA = idOf(e.x1, e.y1);
      e.nodeB = postCount(e.cls) > 1 ? idOf(e.x2, e.y2) : -1;
      if (postCount(e.cls) > 1 && isVoltageSource(e.cls)) {
        sources.push({ elm: e, a: e.nodeA, b: e.nodeB, row: -1 });
      } else if (postCount(e.cls) === 1 && isOneTerminalSource(e.cls) && e.nodeA !== 0) {
        // A one-terminal rail is a source from ground to its post, matching
        // `stamp_voltage_source(0, n0, ...)` in the core.
        sources.push({ elm: e, a: 0, b: e.nodeA, row: -1 });
      }
    }
    const n = next;
    for (let i = 0; i < sources.length; i++) sources[i].row = n + i;
    const size = n + sources.length;

    if (n < 2 || size === 0) {
      for (const e of this.elms) e.volts = postCount(e.cls) > 1 ? [0, 0] : [0];
      return;
    }

    const A: number[][] = Array.from({ length: size }, () => new Array<number>(size + 1).fill(0));
    const idx = (node: number): number => node - 1;
    const stamp = (r: number, c: number, v: number): void => {
      if (r >= 0 && c >= 0 && r < size && c < size) A[r][c] += v;
    };
    const stampRhs = (r: number, v: number): void => {
      if (r >= 0 && r < size) A[r][size] += v;
    };

    for (const e of this.elms) {
      const a = e.nodeA;
      const b = e.nodeB < 0 ? 0 : e.nodeB;
      const ra = a > 0 ? idx(a) : -1;
      const rb = b > 0 ? idx(b) : -1;
      switch (e.cls) {
        case 'ResistorElm': {
          const g = 1 / (e.value || 1);
          stamp(ra, ra, g);
          stamp(rb, rb, g);
          stamp(ra, rb, -g);
          stamp(rb, ra, -g);
          break;
        }
        case 'CurrentElm': {
          stampRhs(ra, -e.value);
          stampRhs(rb, e.value);
          break;
        }
        default:
          break;
      }
    }
    for (const s of sources) {
      const ra = s.a > 0 ? idx(s.a) : -1;
      const rb = s.b > 0 ? idx(s.b) : -1;
      const k = s.row;
      // `stamp_voltage_source(a, b, k, v)` constrains V(b) - V(a) = v and makes
      // the source's current an extra unknown, so the two-terminal element's
      // *second* post is the positive one — `VoltageElm` dumps its value that
      // way round and the example circuits rely on it.
      stamp(k, ra, -1);
      stamp(k, rb, 1);
      stamp(ra, k, 1);
      stamp(rb, k, -1);
      stampRhs(k, s.elm.value);
    }

    const x = gauss(A, size);
    const volts = new Array<number>(n).fill(0);
    for (let i = 1; i < n; i++) volts[i] = x[i - 1] ?? 0;
    for (const e of this.elms) {
      const v0 = volts[e.nodeA] ?? 0;
      const v1 = e.nodeB >= 0 ? volts[e.nodeB] ?? 0 : 0;
      e.volts = postCount(e.cls) > 1 ? [v0, v1] : [v0];
      e.bbox = this.bboxOf(e);
    }
  }
}

/** Gaussian elimination with partial pivoting; returns the solution vector. */
function gauss(A: number[][], n: number): number[] {
  for (let col = 0; col < n; col++) {
    let piv = col;
    for (let r = col + 1; r < n; r++) {
      if (Math.abs(A[r][col]) > Math.abs(A[piv][col])) piv = r;
    }
    if (Math.abs(A[piv][col]) < 1e-15) continue;
    if (piv !== col) {
      const tmp = A[piv];
      A[piv] = A[col];
      A[col] = tmp;
    }
    const p = A[col][col];
    for (let r = col + 1; r < n; r++) {
      const f = A[r][col] / p;
      if (f === 0) continue;
      for (let c = col; c <= n; c++) A[r][c] -= f * A[col][c];
    }
  }
  const x = new Array<number>(n).fill(0);
  for (let r = n - 1; r >= 0; r--) {
    let sum = A[r][n];
    for (let c = r + 1; c < n; c++) sum -= A[r][c] * x[c];
    x[r] = Math.abs(A[r][r]) < 1e-15 ? 0 : sum / A[r][r];
  }
  return x;
}
