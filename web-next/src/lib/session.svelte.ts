// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * The one place that owns the simulator handle, the frame loop and the read-outs.
 *
 * Everything the UI shows about the circuit is either read from the core or mirrored
 * here as a Svelte rune. Gestures and commands go straight to the core through `sim`:
 * this class is deliberately *not* a second editor model, because hit-testing,
 * selection, undo and the view transform all live in `circuit-core` and two front-ends
 * that compute them independently disagree with each other and with what is drawn.
 *
 * Reading order inside a frame is part of the core's contract and is preserved here:
 * `sim.runFrame(elapsed)` first, then the read-outs, then every registered frame listener
 * (the circuit canvas now, the chart panel in a later phase).
 */

import {
  createSim,
  OPTION_CANDIDATES,
  OptionSet,
  type Backend,
  type SimLike,
} from './sim-api';
import { t } from './i18n.svelte';
import { compressToEncodedURIComponent, decompressFromEncodedURIComponent } from './lzstring';

/** One element's geometry, as `elementInfo(i)` reports it. */
export interface ElementInfo {
  kind: string;
  name: string;
  dumpType: number;
  x: number;
  y: number;
  x2: number;
  y2: number;
  bbox: [number, number, number, number];
  posts: [number, number][];
  selected: boolean;
  isSwitch: boolean;
  switchRect: [number, number, number, number];
}

/** One entry of `setuplist.txt`, as the core parses it. */
export interface CircuitEntry {
  depth?: number;
  kind: string;
  label: string;
  file: string;
}

/** Distinct colours and drawn-sample count read back from a canvas. */
export interface PixelSample {
  distinct: number;
  /** The first few sampled colours, packed as `0xRRGGBB`. */
  values: number[];
  nonBackground: number;
}

/** Default length of an element created by "add here", in circuit units. */
const DEFAULT_EXTENT = 32;

export class Session {
  backend = $state<Backend | null>(null);
  status = $state('loading the simulation core…');
  circuitName = $state('');
  /**
   * The example-circuit file the current document came from, or `''` for
   * blank/imported/shared circuits. The Inspector shows the Chinese description
   * of bundled examples through it, so it must not survive a non-example load.
   */
  circuitFile = $state('');
  ready = $state(false);
  running = $state(true);
  editable = $state(true);
  /** The circuit viewport in CSS pixels; the core's `View` works in these. */
  viewport = $state({ w: 0, h: 0 });
  /** Hover/clock lines from the core, refreshed every frame. */
  infoLines = $state<string[]>([]);
  stopMessage = $state('');
  canUndo = $state(false);
  canRedo = $state(false);
  mouseMode = $state('DragAll');
  /** Set when the wasm instance has panicked; the instance cannot be reused. */
  error = $state('');
  /** Bumped whenever an option changes, so derived styling can follow. */
  optionsVersion = $state(0);
  /** How many elements the document holds; changes as the user edits. */
  elements = $state(0);

  private options: OptionSet | null = null;
  private listeners = new Set<(elapsed: number) => void>();
  private rafId = 0;
  private lastFrame = 0;
  private crashed = false;
  private sampler: ((stride?: number) => PixelSample) | null = null;

  get sim(): SimLike | null {
    return this.backend?.sim ?? null;
  }

  get unavailable(): boolean {
    return this.backend !== null && this.backend.sim === null;
  }

  /** The circuit canvas clears with white when the core option says so. */
  whiteBackground = $derived.by(() => {
    void this.optionsVersion;
    return (this.options?.value(OPTION_CANDIDATES.whiteBackground) ?? 0) !== 0;
  });

  /** Simulation time in seconds, and the current (adaptive) timestep. */
  time(): number {
    return this.sim?.time() ?? 0;
  }

  timeStep(): number {
    return this.sim?.timeStep() ?? 0;
  }

  /**
   * The step the scope ring advances by, in seconds.
   *
   * This is `max_time_step`, **not** `timeStep()`: the adaptive step shrinks and
   * grows with the circuit, while the ring advanced with the maximum (see
   * `Simulator::scopes_time_step`). Reading the wrong one puts every time label,
   * every grid line and the crosshair in the wrong place.
   */
  maxTimeStep(): number {
    const sim = this.sim;
    if (sim === null) return 5e-6;
    const value = sim.option('max_time_step');
    if (Number.isFinite(value) && value > 0) return value;
    const adaptive = sim.timeStep();
    return Number.isFinite(adaptive) && adaptive > 0 ? adaptive : 5e-6;
  }

  // --------------------------------------------------------------------- boot

  /** Load the wasm core and start the frame loop. */
  async boot(): Promise<Backend> {
    const backend = await createSim();
    this.backend = backend;
    if (backend.sim === null) {
      this.ready = true;
      this.status = t('simulation core unavailable');
      return backend;
    }
    this.options = new OptionSet(backend.sim);
    this.mouseMode = backend.sim.mouseMode();
    this.setRunning(this.running);
    backend.sim.setEditable?.(this.editable);
    // The option set only exists now, so anything that read an option before this
    // point (the sliders, the tick marks) is holding the fallback 0.
    this.optionsVersion++;
    // The canvas mounts before this resolves, so the viewport it reported was
    // dropped on a null simulator; hand it to the core now, or every later
    // `zoomToFit` is a no-op because the core still thinks the viewport is 0x0.
    if (this.viewport.w > 0 && this.viewport.h > 0) {
      this.setViewport(this.viewport.w, this.viewport.h);
    }
    this.status = 'back-end: wasm';
    this.ready = true;
    this.loopStart();
    return backend;
  }

  // ------------------------------------------------------------------ frames

  /** Register a per-frame consumer; returns an unsubscribe. */
  onFrame(cb: (elapsed: number) => void): () => void {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  }

  /** The canvas registers its read-back so the smoke test can sample pixels. */
  registerSampler(sampler: ((stride?: number) => PixelSample) | null): void {
    this.sampler = sampler;
  }

  samplePixels(stride = 3): PixelSample {
    return this.sampler?.(stride) ?? { distinct: 0, values: [], nonBackground: 0 };
  }

  private loopStart(): void {
    if (this.rafId !== 0) return;
    this.lastFrame = 0;
    this.rafId = requestAnimationFrame(this.tick);
  }

  private tick = (now: number): void => {
    if (this.crashed) return;
    const elapsed = this.lastFrame === 0 ? 0 : Math.min(now - this.lastFrame, 100);
    this.lastFrame = now;
    try {
      this.advance(elapsed);
    } catch (err) {
      this.crash('frame', err);
      return;
    }
    this.rafId = requestAnimationFrame(this.tick);
  };

  /**
   * Advance the simulation and repaint: one frame, without the clock.
   *
   * `run` is called even while stopped — the core refreshes the current-dot and
   * power multipliers from the frame time here, and those follow the sliders.
   */
  step(elapsedMs: number): void {
    if (this.crashed) return;
    this.advance(Math.min(elapsedMs, 100));
  }

  private advance(elapsed: number): void {
    const sim = this.sim;
    if (sim === null) return;
    sim.runFrame(elapsed);
    this.syncReadouts();
    for (const cb of [...this.listeners]) {
      try {
        cb(elapsed);
      } catch (err) {
        this.crash('draw', err);
        return;
      }
    }
  }

  private syncReadouts(): void {
    const sim = this.sim;
    if (sim === null) return;
    this.infoLines = sim.infoLines().split('\n').filter((line) => line.length > 0);
    this.stopMessage = sim.stopMessage();
    this.canUndo = sim.canUndo();
    this.canRedo = sim.canRedo();
    // Assigned only when it really changed: a rune written every frame would
    // re-render every subscriber 60 times a second for nothing.
    const count = sim.elementCount();
    if (count !== this.elements) this.elements = count;
  }

  private crash(what: string, err: unknown): void {
    this.crashed = true;
    const detail = err instanceof Error ? `${err.message}\n${err.stack ?? ''}` : String(err);
    this.error = `${what}: ${detail}`;
    this.message(t('the simulator core crashed'));
    console.error(`circuitjs: ${what} failed`, err);
  }

  // ------------------------------------------------------------------ running

  setRunning(on: boolean): void {
    const sim = this.sim;
    if (sim === null) return;
    sim.setRunning(on);
    this.running = on;
  }

  reset(): void {
    const sim = this.sim;
    if (sim === null) return;
    sim.reset();
    this.setRunning(true);
  }

  // ------------------------------------------------------------------ options

  /** First candidate name the core knows, for the menus and the URL parameters. */
  resolveOption(candidates: readonly string[]): string | undefined {
    return this.options?.resolve(candidates);
  }

  optionValue(candidates: readonly string[], fallback = 0): number {
    return this.options?.value(candidates, fallback) ?? fallback;
  }

  setOption(candidates: readonly string[], value: number): boolean {
    if (this.options === null) return false;
    const ok = this.options.set(candidates, value);
    if (ok) this.optionsVersion++;
    return ok;
  }

  toggleOption(candidates: readonly string[]): boolean {
    const on = this.optionValue(candidates) !== 0;
    return this.setOption(candidates, on ? 0 : 1);
  }

  optionNames(): string[] {
    return this.options?.list() ?? [];
  }

  // ------------------------------------------------------------------- editing

  setEditable(on: boolean): void {
    this.editable = on;
    this.sim?.setEditable?.(on);
  }

  private guardEditable(): boolean {
    if (this.editable) return true;
    this.message(t('editing is disabled'));
    return false;
  }

  pushUndo(): void {
    this.sim?.pushUndo();
  }

  undo(): void {
    const sim = this.sim;
    if (sim === null) return;
    if (!sim.undo()) this.message(t('nothing to undo'));
  }

  redo(): void {
    const sim = this.sim;
    if (sim === null) return;
    if (!sim.redo()) this.message(t('nothing to redo'));
  }

  cut(): void {
    if (!this.guardEditable()) return;
    this.sim?.cut();
  }

  copy(): void {
    this.sim?.copy();
  }

  paste(): void {
    if (!this.guardEditable()) return;
    this.sim?.paste();
  }

  duplicate(): void {
    if (!this.guardEditable()) return;
    this.sim?.duplicate();
  }

  deleteSelection(): void {
    if (!this.guardEditable()) return;
    this.sim?.deleteSelection();
  }

  selectAll(): void {
    this.sim?.selectAll();
  }

  /**
   * Select one element, optionally keeping the rest selected.
   *
   * The context menu folds its element into the selection before acting: the
   * original's `willDelete` is `isSelected() || isMouseElm()`, so Delete removes
   * the selection *and* the element the menu was opened on.
   */
  selectElement(index: number, additive = true): void {
    this.sim?.selectElement(index, additive);
  }

  clearSelection(): void {
    this.sim?.clearSelection();
  }

  /** Enter placement mode for a Java class name (the Draw menu and the palette). */
  startAdd(className: string): boolean {
    if (!this.guardEditable()) return false;
    const sim = this.sim;
    if (sim === null) return false;
    if (sim.startAdd(className)) return true;
    this.message(`${t('Could not create')} ${className}`);
    return false;
  }

  /**
   * Place an element at a canvas point, as one gesture.
   *
   * The core discards a zero-sized element (`creation_failed`), and a wire needs at
   * least 32 circuit units before it is worth creating, so "here" means a default
   * extent of two default grid cells to the right. Placement mode is restored
   * afterwards — the caller asked for one element at one point, not for the pointer
   * to change behaviour.
   */
  addAt(className: string, x: number, y: number): boolean {
    const sim = this.sim;
    if (sim === null) return false;
    const previous = sim.mouseMode();
    if (!this.startAdd(className)) return false;
    const perUnit = sim.view()[0] || 1;
    const right = x + DEFAULT_EXTENT * perUnit;
    sim.mouseDown(x, y, 0);
    sim.mouseDrag(right, y);
    sim.mouseUp(right, y);
    if (previous !== sim.mouseMode()) this.setMouseMode(previous);
    return true;
  }

  setMouseMode(mode: string): boolean {
    const sim = this.sim;
    if (sim === null) return false;
    if (!sim.setMouseMode(mode)) {
      this.message(`${t('Section not available:')} ${mode}`);
      return false;
    }
    this.mouseMode = sim.mouseMode();
    return true;
  }

  // --------------------------------------------------------------------- view

  /**
   * The canvas reports its CSS size; the core needs it for zoom and hit-testing.
   *
   * A resize re-frames the circuit *unless* the user has moved the view since the
   * last load: the original keeps a circuit centred as the window changes, and
   * re-fitting is the closest this core offers (its `View` has no separate centre).
   */
  setViewport(w: number, h: number): void {
    this.viewport = { w, h };
    this.sim?.setViewport(w, h);
    if (!this.viewTouched && w > 0 && h > 0) this.sim?.zoomToFit();
  }

  /**
   * The user moved the view (a drag or the wheel), so a resize must not re-frame
   * the circuit out from under them.
   */
  markViewTouched(): void {
    this.viewTouched = true;
  }

  private viewTouched = false;

  zoomBy(factor: number, x?: number, y?: number): void {
    const sim = this.sim;
    if (sim === null) return;
    this.viewTouched = true;
    sim.zoom(factor, x ?? this.viewport.w / 2, y ?? this.viewport.h / 2);
  }

  /** The core's `zoom` is relative, so ask for the current scale and correct it. */
  zoom100(): void {
    const sim = this.sim;
    if (sim === null) return;
    const scale = sim.view()[0] || 1;
    if (scale <= 0) return;
    this.zoomBy(1 / scale);
  }

  /** Frame the whole circuit. Re-fits on resize until the view is touched again. */
  zoomToFit(): void {
    this.viewTouched = false;
    this.sim?.zoomToFit();
  }

  // ----------------------------------------------------------------- circuits

  async loadSetupList(): Promise<CircuitEntry[] | null> {
    const sim = this.sim;
    if (sim === null) return null;
    try {
      const res = await fetch(new URL('setuplist.txt', document.baseURI));
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const parsed: unknown = JSON.parse(sim.setSetupList(await res.text()));
      return Array.isArray(parsed) ? (parsed as CircuitEntry[]) : [];
    } catch (err) {
      this.message(`${t('setuplist.txt unavailable')}: ${err instanceof Error ? err.message : String(err)}`);
      return null;
    }
  }

  async loadCircuitFile(file: string, label = ''): Promise<boolean> {
    try {
      const res = await fetch(new URL(`circuits/${file}`, document.baseURI));
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      this.loadCircuitText(await res.text(), label || file);
      this.circuitFile = file;
      return true;
    } catch (err) {
      this.message(`${t("Can't open file")}: ${file} (${err instanceof Error ? err.message : String(err)})`);
      return false;
    }
  }

  /** Load circuit text; returns the number of lines the parser skipped. */
  loadCircuitText(text: string, name = 'circuit'): number {
    const sim = this.sim;
    if (sim === null) return -1;
    const skipped = sim.load(text);
    sim.setTitle(name);
    sim.zoomToFit();
    this.circuitName = name;
    // Text that did not come from the examples list has no description;
    // `loadCircuitFile` re-arms `circuitFile` after this call.
    this.circuitFile = '';
    this.status = `${name} loaded`;
    return skipped;
  }

  loadCompressed(ctz: string): void {
    const text = decompressFromEncodedURIComponent(ctz);
    if (text === null) {
      this.message(t('the ?ctz= payload could not be decompressed'));
      return;
    }
    this.loadCircuitText(text, t('shared circuit'));
  }

  newBlank(): void {
    const sim = this.sim;
    if (sim === null) return;
    sim.load('');
    sim.setTitle('');
    sim.zoomToFit();
    this.circuitName = '';
    this.circuitFile = '';
    this.message(t('new blank circuit'));
  }

  exportText(): string {
    return this.sim?.dump() ?? '';
  }

  exportLink(): string {
    const url = new URL(location.href);
    url.search = '';
    url.hash = '';
    url.searchParams.set('ctz', compressToEncodedURIComponent(this.exportText()));
    return url.toString();
  }

  /** Open a `.txt`/`.circuitjs` file from disk. */
  openFile(): void {
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = '.txt,.circuitjs,.cct,text/plain';
    input.addEventListener('change', () => {
      const file = input.files?.[0];
      if (!file) return;
      const reader = new FileReader();
      reader.addEventListener('load', () => {
        this.loadCircuitText(String(reader.result ?? ''), file.name);
      });
      reader.readAsText(file);
    });
    input.click();
  }

  download(name: string, text: string): void {
    const blob = new Blob([text], { type: 'text/plain' });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = name;
    anchor.click();
    URL.revokeObjectURL(url);
  }

  // ------------------------------------------------------------------- lookups

  elementInfo(index: number): ElementInfo | null {
    const sim = this.sim;
    if (sim === null || index < 0 || index >= sim.elementCount()) return null;
    try {
      const parsed: unknown = JSON.parse(sim.elementInfo(index));
      return parsed === null ? null : (parsed as ElementInfo);
    } catch {
      return null;
    }
  }

  /** What the renderer actually painted, so a test can assert on values. */
  drawnTexts(): string[] {
    return (this.sim?.texts() ?? '').split('\u001f').filter((s) => s.length > 0);
  }

  title(): string {
    return this.sim?.title() ?? '';
  }

  elementCount(): number {
    return this.sim?.elementCount() ?? 0;
  }

  // ----------------------------------------------------------------- keyboard

  /**
   * The command keys, in one place.
   *
   * Anything this does not recognise is handed to the core, which owns the element
   * shortcuts (`r` for a resistor, `w` for a wire, …).
   */
  onKeyDown(e: KeyboardEvent, commands: KeyCommands = {}): void {
    const target = e.target as HTMLElement | null;
    if (target !== null && /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName)) return;
    const mod = e.ctrlKey || e.metaKey;
    const key = e.key;
    const lower = key.toLowerCase();
    const run = (fn: () => void): void => {
      e.preventDefault();
      e.stopPropagation();
      fn();
    };

    if (mod && lower === 'k') {
      const open = commands.commandPalette;
      if (open !== undefined) return run(open);
    }
    if (mod && lower === 'z' && !e.shiftKey) return run(() => this.undo());
    if (mod && (lower === 'y' || (lower === 'z' && e.shiftKey))) return run(() => this.redo());
    if (mod && lower === 'x') return run(() => this.cut());
    if (mod && lower === 'c') return run(() => this.copy());
    if (mod && lower === 'v') return run(() => this.paste());
    if (mod && lower === 'd') return run(() => this.duplicate());
    if (mod && lower === 'a') return run(() => this.selectAll());
    if (mod && lower === 's') {
      const save = commands.exportAsText;
      if (save !== undefined) return run(save);
    }

    if (key === 'Delete' || key === 'Backspace') return run(() => this.deleteSelection());
    if (key === 'Escape') {
      return run(() => {
        // The core's own Escape drops the element being placed and the rubber
        // band (and leaves Select mode); the reference front-end adds clearing
        // the selection on top, so do both.
        this.sim?.key('Escape', 0);
        this.clearSelection();
      });
    }
    if (key === '+' || key === '=') return run(() => this.zoomBy(1.2));
    if (key === '-' || key === '_') return run(() => this.zoomBy(1 / 1.2));
    if (key === '0') return run(() => this.zoom100());
    if (key === ' ') return run(() => this.setMouseMode('Select'));

    const sim = this.sim;
    if (sim !== null && sim.key(key, modsOf(e))) run(() => undefined);
  }

  message(text: string): void {
    this.status = text;
  }
}

/** Callbacks the App provides for keys whose effect is the App's, not the core's. */
export interface KeyCommands {
  commandPalette?: () => void;
  exportAsText?: () => void;
}

/** The modifier bit packing the core expects. */
export function modsOf(e: MouseEvent | KeyboardEvent): number {
  let m = 0;
  if (e.shiftKey) m |= 1;
  if (e.ctrlKey || e.metaKey) m |= 2;
  if (e.altKey) m |= 4;
  if ('button' in e && (e as MouseEvent).button === 1) m |= 8;
  return m;
}
