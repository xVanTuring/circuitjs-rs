// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * The application shell: menus, canvas, sidebar, status bar.
 *
 * The layout copies `war/circuitjs.html`'s structure (menu bar on top, canvas
 * filling the middle, controls down the right-hand side) and the sidebar's
 * contents come from `CirSim.init()`. Everything that decides *what* a circuit
 * looks like lives in Rust; everything here is chrome, event routing and the
 * handful of gestures the core does not own (double-click to edit, keyboard
 * shortcuts, menus).
 */

import { CircuitBrowser } from './circuit-browser';
import { showEditDialog, showMessage, showTextDialog, downloadText, pickFile } from './dialogs';
import { DRAW_MENU, MODE_ENTRIES, isGroup, type ElementEntry, type MenuNode } from './elements';
import { t } from './i18n';
import { compressToEncodedURIComponent, decompressFromEncodedURIComponent } from './lzstring';
import { TextMeasurer, replay, viewTransform } from './renderer';
import { drawScopeStrip, openScopeSettings, probeScopes, scopeAt, settingsWheelAt, type ScopeAdapter } from './scopes';
import { MeasurementPanel } from './probes';
import { SerialConsole } from './serial-console';
import {
  MOD_ALT,
  MOD_CTRL,
  MOD_MIDDLE,
  MOD_SHIFT,
  OptionSet,
  OPTION_CANDIDATES,
  type Backend,
  type OptionToggle,
  type SimLike,
} from './sim-api';

/** The original's `scopeHeightFraction`: how much of the canvas scopes may use. */
const SCOPE_HEIGHT_FRACTION = 0.25;
export interface PixelSample {
  /** Distinct RGB values in the sampled grid. */
  distinct: number;
  /** The first few pixels, as rgb triples. */
  values: number[];
  /** Samples that differ from the pixel at (0,0), i.e. actual drawing. */
  nonBackground: number;
}

export interface AppConfig {
  sim: SimLike;
  backend: Backend;
  editable: boolean;
  showSidebar: boolean;
  showMenu: boolean;
  showInfoBox: boolean;
  /**
   * Called when a core call throws. A Rust panic inside the wasm module leaves
   * the `Sim`'s internal borrow permanently taken, so *every* later call fails:
   * the only recovery is a fresh instance, which the caller owns.
   */
  onFatal?: (info: FatalInfo) => void;
}

export interface FatalInfo {
  /** Which call threw, for the message. */
  what: string;
  message: string;
  /** The last circuit that rendered without error, so recovery can restore it. */
  lastGoodText: string | null;
  lastGoodLabel: string;
}

interface DragState {
  active: boolean;
  lastX: number;
  lastY: number;
}

export interface CircuitEntry {
  kind: string;
  label: string;
  file: string;
  /** Nesting level of a menu entry, as `setSetupList` reports it. */
  depth?: number;
}

export class CircuitApp {
  readonly sim: SimLike;
  readonly opts: OptionSet;
  readonly backend: Backend;

  private canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private measurer = new TextMeasurer();
  private wrap: HTMLElement;
  private menuBar: HTMLElement;
  private sidebar: HTMLElement;
  private statusText: HTMLElement;
  private titleLabel!: HTMLElement;
  private runButton!: HTMLButtonElement;
  private powerSlider?: HTMLInputElement;
  private openMenuIndex = -1;
  private openMenus: { label: HTMLElement; panel: HTMLElement }[] = [];
  private drag: DragState = { active: false, lastX: 0, lastY: 0 };
  private lastFrame = 0;
  private scopeAdapter: ScopeAdapter | null = null;
  private lastScopeCount = -1;
  private scopeProbeAge = 1000;
  private stripFraction = 0;
  private console: SerialConsole;
  private probes: MeasurementPanel;
  private browser: CircuitBrowser;
  private setupItems: CircuitEntry[] | null = null;
  private messages: string[] = [];
  private readyFlag = false;
  private rafId = 0;
  private abort = new AbortController();
  private resizeObserver: ResizeObserver;
  private disposed = false;
  /** Set once a core call has thrown; stops the frame loop. */
  private crashed = false;
  /** Text of the last circuit that drew a frame, for crash recovery. */
  private lastGoodText: string | null = null;
  private lastGoodLabel = '';
  private pendingText: { text: string; label: string } | null = null;
  /** Mirrors the original's "Disable Editing" menu item. */
  editable: boolean;
  private showInfoBox: boolean;
  private onFatal?: (info: FatalInfo) => void;
  private circuitName = '';

  constructor(root: HTMLElement, cfg: AppConfig) {
    this.sim = cfg.sim;
    this.backend = cfg.backend;
    this.opts = new OptionSet(cfg.sim);
    this.showInfoBox = cfg.showInfoBox;
    this.editable = cfg.editable;
    this.sim.setEditable?.(this.editable);
    this.onFatal = cfg.onFatal;
    this.resizeObserver = new ResizeObserver(() => this.resize());

    root.textContent = '';
    root.className = 'app';

    this.menuBar = document.createElement('div');
    this.menuBar.className = 'menubar';
    if (cfg.showMenu) root.appendChild(this.menuBar);

    const body = document.createElement('div');
    body.className = 'app-body';
    root.appendChild(body);

    // The canvas column: the serial console sits under the canvas rather than
    // beside it, because a sketch's output needs the width the 166 px sidebar
    // does not have. It takes no height at all until a board is in the circuit.
    const main = document.createElement('div');
    main.className = 'app-main';
    body.appendChild(main);

    this.wrap = document.createElement('div');
    this.wrap.className = 'canvas-wrap';
    this.canvas = document.createElement('canvas');
    this.canvas.tabIndex = 0;
    this.canvas.setAttribute('aria-label', 'circuit');
    this.wrap.appendChild(this.canvas);
    main.appendChild(this.wrap);
    const ctx = this.canvas.getContext('2d', { alpha: false });
    if (!ctx) throw new Error('Canvas2D is unavailable in this browser');
    this.ctx = ctx;

    this.console = new SerialConsole(cfg.sim);
    if (this.console.element) main.appendChild(this.console.element);

    this.probes = new MeasurementPanel(cfg.sim, (msg) => this.message(msg));
    this.browser = new CircuitBrowser({
      loadSetupList: () => this.loadSetupList(),
      loadCircuitFile: (file, label) => this.loadCircuitFile(file, label),
      isWhiteBackground: () => this.opts.value(OPTION_CANDIDATES.whiteBackground) !== 0,
    });

    this.sidebar = document.createElement('div');
    this.sidebar.className = 'sidebar';
    if (cfg.showSidebar) body.appendChild(this.sidebar);

    const status = document.createElement('div');
    status.className = 'statusbar';
    this.statusText = document.createElement('span');
    this.statusText.className = 'status-text';
    const attribution = document.createElement('span');
    attribution.className = 'attribution';
    attribution.innerHTML =
      `${t('made with')} <a href="https://github.com/pfalstad/circuitjs1" target="_blank" rel="noreferrer">CircuitJS1</a>` +
      ` &mdash; ${t('original project')} &copy; Paul Falstad and Iain Sharp, GPL-2.0-or-later`;
    status.append(this.statusText, attribution);
    root.appendChild(status);

    if (cfg.showMenu) this.buildMenuBar();
    this.buildSidebar();

    this.bindEvents();
    this.resize();
    this.setStatus(
      this.backend.kind === 'wasm'
        ? 'back-end: wasm'
        : `${t('back-end')}: mock — ${this.backend.note}`,
    );
    this.loop(performance.now());
  }

  // ------------------------------------------------------------------ status

  setStatus(text: string): void {
    this.statusText.textContent = text;
  }

  private message(text: string): void {
    this.messages.push(text);
    this.setStatus(text);
  }

  // ------------------------------------------------------------------ layout

  private resize(): void {
    const dpr = window.devicePixelRatio || 1;
    const cssW = Math.max(1, Math.floor(this.wrap.clientWidth));
    const cssH = Math.max(1, Math.floor(this.wrap.clientHeight));
    this.canvas.width = Math.round(cssW * dpr);
    this.canvas.height = Math.round(cssH * dpr);
    this.canvas.style.width = `${cssW}px`;
    this.canvas.style.height = `${cssH}px`;
    this.sim.setViewport(cssW, cssH * (1 - this.stripFraction));
  }

  private get cssSize(): { w: number; h: number } {
    const dpr = window.devicePixelRatio || 1;
    return { w: this.canvas.width / dpr, h: this.canvas.height / dpr };
  }

  // --------------------------------------------------------------- rendering

  private loop = (now: number): void => {
    if (this.disposed || this.crashed) return;
    const elapsed = this.lastFrame === 0 ? 0 : Math.min(now - this.lastFrame, 100);
    this.lastFrame = now;
    if (!this.guard('frame', () => this.frame(elapsed))) return;
    this.rafId = requestAnimationFrame(this.loop);
  };

  private frame(elapsed: number): void {
    // The strip appears/disappears with the scope count, which changes as the
    // user loads circuits and probes elements.
    this.refreshScopes();
    // Every frame, not just while running: the core refreshes the current-dot
    // and power multipliers from the frame time here, and those follow the
    // sliders even when the simulation is stopped.
    this.sim.runFrame(elapsed);
    // After the run, so a sketch's output for this frame is already in the
    // core's buffer; before the draw, so the panel and the canvas agree. A
    // console that just appeared has taken canvas height away, exactly like
    // the scope strip does: the viewport has to follow before the circuit is
    // re-framed, or it is fitted into a canvas that is about to shrink.
    if (this.console.refresh()) {
      this.resize();
      this.sim.zoomToFit();
    }
    this.probes.refresh();
    this.draw();
    if (this.pendingText) {
      this.lastGoodText = this.pendingText.text;
      this.lastGoodLabel = this.pendingText.label;
      this.pendingText = null;
    }
    if (!this.readyFlag) {
      this.readyFlag = true;
      document.dispatchEvent(new CustomEvent('sim-ready'));
      document.body.dataset.simReady = '1';
    }
  }

  /**
   * Run a core call, turning a panic into an orderly shutdown.
   *
   * `wasm-bindgen` leaves a panicked `Sim` borrowed forever, so catching here
   * is the difference between "this circuit is unsupported" and "the tab is
   * dead": the caller gets a new `Sim` and the app is rebuilt.
   */
  private guard(what: string, fn: () => void): boolean {
    try {
      fn();
      return true;
    } catch (err) {
      this.fatal(what, err);
      return false;
    }
  }

  private fatal(what: string, err: unknown): void {
    if (this.crashed) return;
    this.crashed = true;
    const message = err instanceof Error ? err.message : String(err);
    console.error(`circuitjs: the simulator core failed while ${what}`, err);
    const info: FatalInfo = {
      what,
      message,
      lastGoodText: this.lastGoodText,
      lastGoodLabel: this.lastGoodLabel,
    };
    this.dispose();
    this.onFatal?.(info);
  }

  dispose(): void {
    this.disposed = true;
    cancelAnimationFrame(this.rafId);
    this.abort.abort();
    this.resizeObserver.disconnect();
  }

  private refreshScopes(): void {
    // Probing is cheap against the wasm binding (one `scopeCount` call), so it
    // runs every frame and the strip tracks the document immediately. The
    // dump-scanning fallback is not cheap, so it is throttled — otherwise the
    // mock back-end would re-scan the whole document 60 times a second.
    this.scopeProbeAge++;
    const fallback = this.scopeAdapter?.backend === 'fallback';
    if (fallback && this.scopeProbeAge < 20) return;
    this.scopeProbeAge = 0;
    const adapter = probeScopes(this.sim);
    const count = adapter?.count() ?? 0;
    this.scopeAdapter = adapter;
    // The original always reserves the bottom quarter; doing so with no scopes
    // on screen wastes a quarter of a small window, so the strip only takes
    // space once something is being plotted.
    const fraction = count > 0 ? SCOPE_HEIGHT_FRACTION : 0;
    if (count !== this.lastScopeCount || fraction !== this.stripFraction) {
      this.lastScopeCount = count;
      this.stripFraction = fraction;
      this.resize();
      // The circuit is framed into the area the strip leaves, the way the
      // original fitted it into its always-reserved `circuitArea`. Without
      // this, a circuit that is loaded before its scopes are counted — the
      // default LRC circuit at start-up — stays fitted to the full canvas and
      // is drawn down into the strip, where the press belongs to a scope and
      // not to the element underneath it.
      this.sim.zoomToFit();
    }
  }

  private draw(): void {
    const dpr = window.devicePixelRatio || 1;
    const { w, h } = this.cssSize;
    const stripH = h * this.stripFraction;
    const circuitH = h - stripH;
    const white = this.opts.value(OPTION_CANDIDATES.whiteBackground) !== 0;

    const ctx = this.ctx;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.fillStyle = white ? '#ffffff' : '#000000';
    ctx.fillRect(0, 0, this.canvas.width, this.canvas.height);

    // `render` is where a panicking element takes the instance down, so this
    // one call is wrapped rather than the whole frame.
    let ops: Float64Array;
    try {
      ops = this.sim.render(this.measurer.measure);
    } catch (err) {
      this.fatal('render', err);
      return;
    }
    const texts = this.sim.texts().split('\u001f');
    ctx.setTransform(...viewTransform(this.sim.view(), dpr));
    ctx.save();
    replay(ctx, ops, texts);
    ctx.restore();

    // Chrome (scope strip, info panel) is drawn in CSS pixels.
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    let scopesRight = 0;
    if (this.scopeAdapter && stripH > 0) {
      scopesRight = drawScopeStrip(ctx, this.scopeAdapter, {
        top: circuitH,
        width: w,
        height: stripH,
        unavailableNote: t('scope data unavailable'),
      });
    }
    this.drawInfoBox(ctx, w, circuitH, scopesRight);
    if (!this.sim.running()) this.drawStopped(ctx, circuitH);
  }

  /** The original's bottom-of-canvas info panel, fed by `infoLines()`. */
  private drawInfoBox(
    ctx: CanvasRenderingContext2D,
    w: number,
    circuitH: number,
    scopesRight: number,
  ): void {
    if (!this.showInfoBox) return;
    const lines = this.sim.infoLines().split('\n').filter((l) => l.length > 0);
    if (lines.length === 0) return;
    const stop = this.sim.stopMessage();
    if (stop) lines.unshift(stop);
    const x = Math.max(w * (2 / 3), scopesRight + 20);
    ctx.save();
    ctx.font = '14px sans-serif';
    ctx.textAlign = 'left';
    ctx.textBaseline = 'alphabetic';
    ctx.fillStyle = '#ffffff';
    if (this.stripFraction > 0) {
      // The original draws these in the strip's info column, to the right of
      // the scopes.
      lines.forEach((line, i) => ctx.fillText(line, x, circuitH + 15 * (i + 1)));
    } else {
      // With no strip, keep them on screen at the bottom of the circuit area.
      lines.forEach((line, i) => ctx.fillText(line, x, circuitH - 8 - 15 * (lines.length - 1 - i)));
    }
    ctx.restore();
  }

  private drawStopped(ctx: CanvasRenderingContext2D, circuitH: number): void {
    ctx.save();
    ctx.font = 'bold 14px sans-serif';
    ctx.textAlign = 'left';
    ctx.textBaseline = 'middle';
    ctx.fillStyle = '#ff8080';
    ctx.fillText(`■ ${t('Stop')}`, 10, circuitH - 16);
    ctx.restore();
  }

  // ------------------------------------------------------------------ events

  private point(e: MouseEvent): [number, number] {
    const r = this.canvas.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  }

  private static mods(e: MouseEvent | KeyboardEvent): number {
    let m = 0;
    if (e.shiftKey) m |= MOD_SHIFT;
    if (e.ctrlKey || e.metaKey) m |= MOD_CTRL;
    if (e.altKey) m |= MOD_ALT;
    if ('button' in e && (e as MouseEvent).button === 1) m |= MOD_MIDDLE;
    return m;
  }

  private bindEvents(): void {
    const c = this.canvas;
    const signal = this.abort.signal;
    c.addEventListener(
      'mousedown',
      (e) => {
        if (e.button === 2) return;
        c.focus();
        e.preventDefault();
        const [x, y] = this.point(e);
        // The scope strip is chrome, not circuit: a press there must not become
        // a click on whatever element happens to be underneath.
        if (this.scopeAdapter && scopeAt(this.scopeAdapter, x, y) >= 0) return;
        this.drag = { active: true, lastX: x, lastY: y };
        this.guard('mousedown', () => this.sim.mouseDown(x, y, CircuitApp.mods(e)));
      },
      { signal },
    );
    c.addEventListener(
      'click',
      (e) => {
        if (!this.scopeAdapter) return;
        const [x, y] = this.point(e);
        const index = scopeAt(this.scopeAdapter, x, y);
        if (index < 0) return;
        if (settingsWheelAt(this.scopeAdapter, x, y) === index) {
          openScopeSettings(this.scopeAdapter, index);
          return;
        }
        // Anywhere else on the scope picks it, as `Scope.mouseDown` did.
        this.guard('scope select', () => this.sim.setScopeSelected(index, true));
      },
      { signal },
    );
    c.addEventListener(
      'mousemove',
      (e) => {
        const [x, y] = this.point(e);
        this.guard('mousemove', () => {
          if (this.drag.active) this.sim.mouseDrag(x, y);
          else this.sim.mouseMove(x, y);
        });
      },
      { signal },
    );
    window.addEventListener(
      'mouseup',
      (e) => {
        if (!this.drag.active) return;
        const [x, y] = this.point(e);
        this.drag.active = false;
        this.guard('mouseup', () => this.sim.mouseUp(x, y));
      },
      { signal },
    );
    c.addEventListener(
      'mouseleave',
      () => {
        if (!this.drag.active) this.guard('mousemove', () => this.sim.mouseMove(-1000, -1000));
      },
      { signal },
    );
    c.addEventListener(
      'dblclick',
      (e) => {
        e.preventDefault();
        const [x, y] = this.point(e);
        this.guard('double-click', () => {
          if (!this.editable) return;
          this.sim.mouseMove(x, y);
          const index = this.sim.mouseElm();
          if (index < 0) return;
          // The original refuses to open the editor for switches: a click has
          // already flipped them.
          if (this.elementInfo(index)?.isSwitch) return;
          showEditDialog(this.sim, index, () => this.sim.pushUndo());
        });
      },
      { signal },
    );
    c.addEventListener(
      'wheel',
      (e) => {
        e.preventDefault();
        const [x, y] = this.point(e);
        this.guard('wheel', () => this.sim.wheel(e.deltaY, x, y));
      },
      { passive: false, signal },
    );
    c.addEventListener('contextmenu', (e) => e.preventDefault(), { signal });

    window.addEventListener('keydown', (e) => this.onKeyDown(e), { signal });
    window.addEventListener('resize', () => this.resize(), { signal });
    this.resizeObserver.observe(this.wrap);
  }

  private onKeyDown(e: KeyboardEvent): void {
    const target = e.target as HTMLElement | null;
    if (target && /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName)) return;
    const mod = e.ctrlKey || e.metaKey;
    const key = e.key;
    const lower = key.toLowerCase();
    const run = (fn: () => void): void => {
      e.preventDefault();
      e.stopPropagation();
      fn();
    };

    if (mod && lower === 'z' && !e.shiftKey) return run(() => this.undo());
    if (mod && (lower === 'y' || (lower === 'z' && e.shiftKey))) return run(() => this.redo());
    if (mod && lower === 'x') return run(() => this.cut());
    if (mod && lower === 'c') return run(() => this.copy());
    if (mod && lower === 'v') return run(() => this.paste());
    if (mod && lower === 'd') return run(() => this.duplicate());
    if (mod && lower === 'a') return run(() => this.selectAll());
    if (mod && lower === 's') return run(() => this.exportAsText());

    if (key === 'Delete' || key === 'Backspace') {
      return run(() => {
        if (this.editable) this.sim.deleteSelection();
      });
    }
    if (key === 'Escape') {
      return run(() => {
        this.sim.clearSelection();
        this.closeMenus();
      });
    }
    if (key === '+' || key === '=') return run(() => this.zoomBy(1.2));
    if (key === '-' || key === '_') return run(() => this.zoomBy(1 / 1.2));
    if (key === '0') return run(() => this.zoom100());
    if (key === ' ') return run(() => this.sim.setMouseMode('Select'));
    // Anything else is the core's business (element-specific shortcuts).
    if (this.sim.key(key, CircuitApp.mods(e))) run(() => undefined);
  }

  // -------------------------------------------------------------------- menus

  private buildMenuBar(): void {
    this.menuBar.textContent = '';
    this.openMenus = [];
    const defs: { label: string; build: (panel: HTMLElement) => void }[] = [
      { label: 'File', build: (p) => this.buildFileMenu(p) },
      { label: 'Edit', build: (p) => this.buildEditMenu(p) },
      { label: 'Draw', build: (p) => this.buildDrawMenu(p) },
      { label: 'Scopes', build: (p) => this.buildScopesMenu(p) },
      { label: 'Options', build: (p) => this.buildOptionsMenu(p) },
      { label: 'Circuits', build: (p) => this.buildCircuitsMenu(p) },
    ];
    defs.forEach((def, i) => {
      const label = document.createElement('div');
      label.className = 'menu-label';
      label.textContent = t(def.label);
      const panel = document.createElement('div');
      panel.className = 'menu-panel';
      def.build(panel);
      label.addEventListener('click', (e) => {
        e.stopPropagation();
        if (this.openMenuIndex === i) this.closeMenus();
        else this.openMenu(i);
      });
      label.addEventListener('mouseenter', () => {
        if (this.openMenuIndex >= 0 && this.openMenuIndex !== i) this.openMenu(i);
      });
      this.menuBar.append(label, panel);
      this.openMenus.push({ label, panel });
    });
    const demosBtn = document.createElement('button');
    demosBtn.type = 'button';
    demosBtn.className = 'menubar-action';
    demosBtn.textContent = t('Demos');
    demosBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      this.closeMenus();
      void this.browser.open();
    });
    this.menuBar.appendChild(demosBtn);
    document.addEventListener('click', () => this.closeMenus());
  }

  private openMenu(i: number): void {
    this.closeMenus();
    this.openMenuIndex = i;
    const m = this.openMenus[i];
    if (!m) return;
    m.label.classList.add('open');
    m.panel.classList.add('open');
    // Keep the panel inside the window on narrow layouts.
    const rect = m.panel.getBoundingClientRect();
    if (rect.right > window.innerWidth) {
      m.panel.style.left = `${Math.max(0, window.innerWidth - rect.width - 4)}px`;
    }
  }

  private closeMenus(): void {
    this.openMenuIndex = -1;
    for (const m of this.openMenus) {
      m.label.classList.remove('open');
      m.panel.classList.remove('open');
      m.panel.style.left = '';
    }
  }

  private menuItem(
    parent: HTMLElement,
    label: string,
    onClick: () => void,
    opts: { shortcut?: string; enabled?: boolean; checked?: boolean; header?: boolean } = {},
  ): HTMLElement {
    const el = document.createElement('div');
    el.className = opts.header ? 'menu-header' : 'menu-item';
    if (opts.checked !== undefined) {
      const box = document.createElement('span');
      box.className = 'menu-check';
      box.textContent = opts.checked ? '\u2713' : '';
      el.appendChild(box);
    }
    const text = document.createElement('span');
    text.className = 'menu-text';
    text.textContent = label;
    el.appendChild(text);
    if (opts.shortcut) {
      const sc = document.createElement('span');
      sc.className = 'menu-shortcut';
      sc.textContent = opts.shortcut;
      el.appendChild(sc);
    }
    parent.appendChild(el);
    if (opts.header) return el;
    if (opts.enabled === false) {
      el.classList.add('disabled');
      return el;
    }
    el.addEventListener('click', (e) => {
      e.stopPropagation();
      this.closeMenus();
      onClick();
    });
    parent.appendChild(el);
    return el;
  }

  private buildFileMenu(p: HTMLElement): void {
    const ctrl = CircuitApp.ctrlName();
    this.menuItem(p, t('New Blank Circuit'), () => this.newBlank());
    this.menuItem(p, t('Open File…'), () => void this.openFile());
    this.menuItem(p, t('Import From Text…'), () => this.importFromText());
    this.menuItem(p, t('Export As Text…'), () => this.exportAsText(), { shortcut: `${ctrl}-S` });
    this.menuItem(p, t('Export As Link…'), () => this.exportAsLink());
  }

  private buildEditMenu(p: HTMLElement): void {
    const ctrl = CircuitApp.ctrlName();
    this.menuItem(p, t('Undo'), () => this.undo(), { shortcut: `${ctrl}-Z` });
    this.menuItem(p, t('Redo'), () => this.redo(), { shortcut: `${ctrl}-Y` });
    this.menuItem(p, '', () => undefined, { header: true });
    this.menuItem(p, t('Cut'), () => this.cut(), { shortcut: `${ctrl}-X` });
    this.menuItem(p, t('Copy'), () => this.copy(), { shortcut: `${ctrl}-C` });
    this.menuItem(p, t('Paste'), () => this.paste(), { shortcut: `${ctrl}-V` });
    this.menuItem(p, t('Duplicate'), () => this.duplicate(), { shortcut: `${ctrl}-D` });
    this.menuItem(p, '', () => undefined, { header: true });
    this.menuItem(p, t('Select All'), () => this.selectAll(), { shortcut: `${ctrl}-A` });
    this.menuItem(p, '', () => undefined, { header: true });
    this.menuItem(p, t('Centre Circuit'), () => this.centreCircuit());
    this.menuItem(p, t('Zoom 100%'), () => this.zoom100(), { shortcut: '0' });
    this.menuItem(p, t('Zoom In'), () => this.zoomBy(1.2), { shortcut: '+' });
    this.menuItem(p, t('Zoom Out'), () => this.zoomBy(1 / 1.2), { shortcut: '-' });
  }

  private buildDrawMenu(p: HTMLElement): void {
    const add = (entry: MenuNode | ElementEntry, parent: HTMLElement): void => {
      if (isGroup(entry)) {
        this.menuItem(parent, t(entry.label), () => undefined, { header: true });
        for (const e of entry.entries) add(e, parent);
        return;
      }
      this.menuItem(parent, t(entry.label), () => this.startAdd(entry));
    };
    for (const node of DRAW_MENU) add(node, p);
    this.menuItem(p, t('Drag'), () => undefined, { header: true });
    for (const m of MODE_ENTRIES) {
      this.menuItem(p, `${t(m.label)} ${m.hint ?? ''}`.trim(), () => this.sim.setMouseMode(m.mode));
    }
    p.classList.add('scroll');
  }

  private buildScopesMenu(p: HTMLElement): void {
    const actions: [string, string][] = [
      ['Stack All', 'stackAll'],
      ['Unstack All', 'unstackAll'],
      ['Combine All', 'combineAll'],
      ['Separate All', 'separateAll'],
    ];
    for (const [label, action] of actions) {
      this.menuItem(p, t(label), () => this.scopeAction(action));
    }
  }

  private scopeAction(action: string): void {
    const count = this.sim.scopeCount();
    if (action === 'stackAll') {
      for (let i = 0; i < count; i++) this.sim.setScopePosition(i, 0);
      this.message(`${t('Stack All')} (${count})`);
      return;
    }
    if (action === 'unstackAll') {
      for (let i = 0; i < count; i++) this.sim.setScopePosition(i, i);
      this.message(`${t('Unstack All')} (${count})`);
      return;
    }
    if (action === 'combineAll' && typeof this.sim.combineAllScopes === 'function') {
      const after = this.sim.combineAllScopes();
      this.refreshScopes();
      this.message(`${t('Combine All')} (${after})`);
      return;
    }
    if (action === 'separateAll' && typeof this.sim.separateAllScopes === 'function') {
      const after = this.sim.separateAllScopes();
      this.refreshScopes();
      this.message(`${t('Separate All')} (${after})`);
      return;
    }
    const fn = (this.sim as unknown as Record<string, unknown>)[action];
    if (typeof fn === 'function') {
      (fn as () => void).call(this.sim);
      return;
    }
    this.message(`${t('Section not available:')} ${action}()`);
  }

  private buildOptionsMenu(p: HTMLElement): void {
    // `grid_size` is not a flag — the core only accepts 8 or 16 — so each
    // toggle carries the values it writes rather than assuming 0/1.
    const toggles: OptionToggle[] = [
      { label: 'Show Current', candidates: OPTION_CANDIDATES.showCurrent },
      { label: 'Show Voltage', candidates: OPTION_CANDIDATES.showVoltage },
      { label: 'Show Power', candidates: OPTION_CANDIDATES.showPower },
      { label: 'Show Values', candidates: OPTION_CANDIDATES.showValues },
      {
        label: 'Small Grid',
        candidates: OPTION_CANDIDATES.smallGrid,
        on: 8,
        off: 16,
        checked: (v) => v === 8,
      },
      { label: 'European Resistors', candidates: OPTION_CANDIDATES.euroResistors },
      { label: 'IEC Gates', candidates: OPTION_CANDIDATES.euroGates },
      { label: 'White Background', candidates: OPTION_CANDIDATES.whiteBackground },
      { label: 'Conventional Current Motion', candidates: OPTION_CANDIDATES.conventionalCurrent },
      { label: 'Show Cross Hairs', candidates: OPTION_CANDIDATES.crossHair },
    ];
    for (const toggle of toggles) {
      const name = this.opts.resolve(toggle.candidates);
      const value = this.opts.value(toggle.candidates);
      const on = toggle.checked ? toggle.checked(value) : value !== 0;
      this.menuItem(
        p,
        t(toggle.label),
        () => {
          if (name === undefined) return;
          const now = this.opts.value(toggle.candidates);
          const wasOn = toggle.checked ? toggle.checked(now) : now !== 0;
          this.opts.set(toggle.candidates, wasOn ? (toggle.off ?? 0) : (toggle.on ?? 1));
          this.syncSidebar();
        },
        { checked: on, enabled: name !== undefined },
      );
    }
    this.menuItem(p, t('Disable Editing'), () => {
      this.editable = !this.editable;
      this.sim.setEditable?.(this.editable);
      this.message(this.editable ? t('editing enabled') : t('editing disabled'));
    }, { checked: !this.editable });
  }

  private buildCircuitsMenu(p: HTMLElement): void {
    this.menuItem(p, t('Browse Gallery (Grid & Previews)…'), () => {
      void this.browser.open();
    });
    this.menuItem(p, '', () => undefined, { header: true });
    const loading = this.menuItem(p, t('Loading…'), () => undefined, { enabled: false });
    void this.loadSetupList().then((items) => {
      loading.remove();
      if (!items || items.length === 0) {
        this.menuItem(p, t('setuplist.txt unavailable'), () => undefined, { enabled: false });
        return;
      }
      this.renderCircuitTree(p, items);
    });
  }

  /**
   * Build the Circuits menu.
   *
   * `setSetupList` reports a `depth` per entry; entries are appended to the
   * container that depth names. (The Java original expressed the same thing
   * with `+name` / `-` lines, and the wasm wrapper flattened it.)
   */
  /**
   * Build the Circuits menu.
   *
   * `setSetupList` reports a `depth` per entry. The Java original used nested
   * menus with `+name` / `-` markers; with 330 entries a single scrolling list
   * with indented group headers is far easier to navigate, so depth becomes
   * indentation. Entries are still, in effect, submenus of "Circuits".
   */
  private renderCircuitTree(p: HTMLElement, items: CircuitEntry[]): void {
    for (const item of items) {
      const depth = Math.max(1, Math.round(item.depth ?? 1));
      const indent = 6 + (depth - 1) * 10;
      if (item.kind === 'menu') {
        if (!item.label) continue;
        const header = this.menuItem(p, t(item.label), () => undefined, { header: true });
        header.classList.add('group');
        header.style.paddingLeft = `${indent}px`;
        continue;
      }
      const el = this.menuItem(p, t(item.label), () => void this.loadCircuitFile(item.file, item.label));
      el.style.paddingLeft = `${indent}px`;
    }
    if (items.length > 0) p.classList.add('scroll');
  }

  async loadSetupList(): Promise<CircuitEntry[] | null> {
    if (this.setupItems) return this.setupItems;
    try {
      const res = await fetch(new URL('setuplist.txt', document.baseURI));
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const text = await res.text();
      const json = this.sim.setSetupList(text);
      const parsed: unknown = JSON.parse(json);
      this.setupItems = Array.isArray(parsed) ? (parsed as CircuitEntry[]) : [];
      return this.setupItems;
    } catch (err) {
      this.message(`setuplist.txt: ${err instanceof Error ? err.message : String(err)}`);
      return null;
    }
  }

  // ------------------------------------------------------------------ sidebar

  private buildSidebar(): void {
    const s = this.sidebar;
    s.textContent = '';

    const buttons = document.createElement('div');
    buttons.className = 'button-row';
    const reset = document.createElement('button');
    reset.className = 'top-button';
    reset.textContent = t('Reset');
    reset.addEventListener('click', () => {
      this.sim.reset();
      this.sim.setRunning(true);
      this.syncSidebar();
    });
    this.runButton = document.createElement('button');
    this.runButton.className = 'top-button';
    this.runButton.addEventListener('click', () => {
      this.sim.setRunning(!this.sim.running());
      this.syncSidebar();
    });
    buttons.append(reset, this.runButton);
    s.appendChild(buttons);

    const speed = this.addSlider(s, 'Simulation Speed', OPTION_CANDIDATES.speed, 0, 260, 1);
    this.addSlider(s, 'Current Speed', OPTION_CANDIDATES.currentSpeed, 1, 100, 1);
    this.powerSlider = this.addSlider(s, 'Power Brightness', OPTION_CANDIDATES.powerBrightness, 1, 100, 1);
    void speed;

    const label = document.createElement('div');
    label.className = 'side-label top-space';
    label.textContent = t('Current Circuit:');
    this.titleLabel = document.createElement('div');
    this.titleLabel.className = 'side-title';
    s.append(label, this.titleLabel);
    if (this.probes.element) s.appendChild(this.probes.element);

    this.syncSidebar();
  }

  private addSlider(
    parent: HTMLElement,
    label: string,
    candidates: readonly string[],
    min: number,
    max: number,
    step: number,
  ): HTMLInputElement {
    const wrapper = document.createElement('div');
    wrapper.className = 'slider-block';
    const name = document.createElement('div');
    name.className = 'side-label top-space';
    name.textContent = t(label);
    const input = document.createElement('input');
    input.type = 'range';
    input.min = String(min);
    input.max = String(max);
    input.step = String(step);
    const known = this.opts.resolve([...candidates]) !== undefined;
    if (!known) {
      input.disabled = true;
      wrapper.title = `no option named ${candidates.join(' / ')}`;
    }
    input.addEventListener('input', () => {
      if (!this.opts.set([...candidates], Number(input.value))) return;
      this.syncSidebar();
    });
    wrapper.append(name, input);
    parent.appendChild(wrapper);
    input.dataset.candidates = candidates.join(',');
    return input;
  }

  /** Pull every control's state back from the core — they can be changed elsewhere. */
  private syncSidebar(): void {
    if (!this.runButton) return;
    this.runButton.textContent = this.sim.running() ? t('RUN') : t('Stop');
    this.runButton.classList.toggle('running', this.sim.running());
    for (const input of this.sidebar.querySelectorAll<HTMLInputElement>('input[type=range]')) {
      const candidates = (input.dataset.candidates ?? '').split(',').filter(Boolean);
      if (candidates.length === 0) continue;
      const value = this.opts.value(candidates, Number(input.value));
      input.value = String(value);
    }
    // Power brightness only means something while power is being shown.
    if (this.powerSlider) {
      const showPower = this.opts.value(OPTION_CANDIDATES.showPower) !== 0;
      this.powerSlider.disabled = !showPower || this.opts.resolve([...OPTION_CANDIDATES.powerBrightness]) === undefined;
    }
    this.titleLabel.textContent = this.sim.title() || t('no circuit loaded');
  }

  // ------------------------------------------------------------------ actions

  private elementInfo(index: number): Record<string, unknown> | null {
    try {
      const v: unknown = JSON.parse(this.sim.elementInfo(index));
      return v && typeof v === 'object' ? (v as Record<string, unknown>) : null;
    } catch {
      return null;
    }
  }

  private startAdd(entry: ElementEntry): void {
    if (!this.editable) {
      this.message(t('editing is disabled'));
      return;
    }
    if (!this.sim.startAdd(entry.className)) {
      this.message(`${t('Could not create')} ${entry.className}`);
      return;
    }
    this.setStatus(`${entry.className}: ${this.sim.mouseMode()}`);
  }

  private undo(): void {
    if (!this.sim.undo()) this.message(t('nothing to undo'));
  }

  private redo(): void {
    if (!this.sim.redo()) this.message(t('nothing to redo'));
  }

  private cut(): void {
    if (!this.editable) return;
    this.sim.cut();
  }

  private copy(): void {
    this.sim.copy();
  }

  private paste(): void {
    if (!this.editable) return;
    this.sim.paste();
  }

  private duplicate(): void {
    if (!this.editable) return;
    this.sim.duplicate();
  }

  private selectAll(): void {
    this.sim.selectAll();
  }

  private centreCircuit(): void {
    this.sim.zoomToFit();
  }

  private zoomBy(factor: number): void {
    const { w, h } = this.cssSize;
    this.sim.zoom(factor, w / 2, (h * (1 - this.stripFraction)) / 2);
  }

  private zoom100(): void {
    // `View::set_scale` needs the viewport; the core's `zoom` is relative, so
    // ask for the current scale and correct it in one step.
    const view = this.sim.view();
    const scale = view[0] || 1;
    if (scale <= 0) return;
    const { w, h } = this.cssSize;
    this.sim.zoom(1 / scale, w / 2, (h * (1 - this.stripFraction)) / 2);
  }

  newBlank(): void {
    this.sim.load('');
    this.circuitName = '';
    this.sim.setTitle('');
    this.sim.zoomToFit();
    this.probes.invalidate();
    this.syncSidebar();
    this.setStatus(t('new blank circuit'));
  }

  /** Load circuit text; `name` becomes the "Current Circuit:" label. */
  loadCircuitText(text: string, name = ''): number {
    let skipped: number;
    try {
      skipped = this.sim.load(text);
      this.sim.setTitle(name);
      this.sim.zoomToFit();
    } catch (err) {
      this.fatal('load', err);
      return -1;
    }
    this.circuitName = name;
    // Held until a frame draws successfully, so a circuit that crashes the
    // renderer is never the one recovery restores.
    this.pendingText = { text, label: name };
    // Element indices are positions in the new list, so any console attached
    // to the old boards belongs to elements that no longer exist.
    this.console.reset();
    this.probes.invalidate();
    this.syncSidebar();
    this.setStatus(
      skipped === 0 ? `${name || 'circuit'} loaded` : `${name || 'circuit'}: ${skipped} element line(s) skipped`,
    );
    return skipped;
  }

  async loadCircuitFile(file: string, label = ''): Promise<void> {
    try {
      const res = await fetch(new URL(`circuits/${file}`, document.baseURI));
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const text = await res.text();
      this.loadCircuitText(text, label || file);
    } catch (err) {
      showMessage(t("Can't open file"), `${file}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  private async openFile(): Promise<void> {
    const picked = await pickFile();
    if (!picked) return;
    this.loadCircuitText(picked.text, picked.name);
  }

  private importFromText(): void {
    showTextDialog(t('Import From Text'), '', {
      acceptLabel: t('Import From Text'),
      onAccept: (text) => {
        if (!text.trim()) {
          this.message(t('Clipboard is empty.'));
          return;
        }
        this.loadCircuitText(text, t('Uploaded Circuit'));
      },
    });
  }

  private exportAsText(): void {
    const text = this.sim.dump();
    showTextDialog(t('Export As Text'), text, {
      readOnly: true,
      extraButtons: [
        {
          label: t('Download'),
          onClick: () => downloadText(`${this.circuitName || 'circuit'}.txt`, text),
        },
      ],
    });
  }

  private exportAsLink(): void {
    const dump = this.sim.dump();
    const ctz = compressToEncodedURIComponent(dump);
    const url = new URL(location.href);
    url.search = '';
    url.hash = '';
    url.searchParams.set('ctz', ctz);
    showTextDialog(t('Export As Link'), url.toString(), {
      readOnly: true,
      onAccept: () => void navigator.clipboard?.writeText(url.toString()),
    });
  }

  /** Public entry used by `main.ts` for `?cct=` / `?ctz=` links. */
  loadCompressed(ctz: string): void {
    const text = decompressFromEncodedURIComponent(ctz);
    if (text == null) {
      showMessage(t('Import From Text'), t('the ?ctz= payload could not be decompressed'));
      return;
    }
    this.loadCircuitText(text, 'shared circuit');
  }

  // --------------------------------------------------------------- debug hook

  /**
   * Everything the smoke test needs, and nothing the app itself uses.
   *
   * `drawnTexts()` returns what the renderer actually painted, so a test can
   * assert on a node voltage without reading pixels back.
   */
  debugApi(): Record<string, unknown> {
    return {
      backend: this.backend.kind,
      note: this.backend.note,
      version: (this.sim as unknown as { constructor?: { version?: () => string } }).constructor?.version?.() ?? '',
      sim: this.sim,
      options: this.opts.list(),
      isReady: () => this.readyFlag,
      loadCircuit: (file: string) => this.loadCircuitFile(file),
      loadText: (text: string, name?: string) => this.loadCircuitText(text, name ?? 'inline'),
      step: (ms: number) => {
        this.refreshScopes();
        this.sim.run(ms);
        this.probes.refresh();
        this.draw();
      },
      drawnTexts: () => this.sim.texts().split('\u001f').filter((s) => s.length > 0),
      infoLines: () => this.sim.infoLines().split('\n'),
      title: () => this.sim.title(),
      elementCount: () => this.sim.elementCount(),
      status: () => this.statusText.textContent,
      message: (text: string) => this.message(text),
      canvasSize: () => this.cssSize,
      scopeCount: () => this.scopeAdapter?.count() ?? 0,
      scopeBackend: () => this.scopeAdapter?.backend ?? 'none',
      pixelSample: (stride?: number) => this.samplePixels(stride),
      /** The scope strip only: its own distinct-colour count proves traces drew. */
      scopeStripSample: (stride?: number) => this.sampleScopeStrip(stride),
      zoom: (f: number) => this.zoomBy(f),
      setOption: (name: string, v: number) => this.sim.setOption(name, v),
      optionValue: (name: string) => this.sim.option(name),
    };
  }

  private lastSample: PixelSample | null = null;

  /**
   * Read the canvas back so a test can assert it is not blank.
   *
   * The whole frame is read once and sampled on a stride: probing individual
   * pixels through `getImageData` misses thin strokes (a 3-unit line at 100%
   * zoom is ~4 device pixels, and a 24x24 grid can step straight over every
   * one of them — which is exactly what the first version of this did).
   */
  samplePixels(stride = 3): PixelSample {
    const ctx = this.ctx;
    const w = this.canvas.width;
    const h = this.canvas.height;
    return this.countColours(ctx.getImageData(0, 0, w, h).data, w, h, stride);
  }

  /** The same read-back, restricted to the scope strip. */
  sampleScopeStrip(stride = 1): PixelSample {
    const w = this.canvas.width;
    const h = this.canvas.height;
    if (this.stripFraction <= 0) return { distinct: 0, values: [], nonBackground: 0 };
    const stripTop = Math.floor(h * (1 - this.stripFraction));
    const rows = h - stripTop;
    return this.countColours(this.ctx.getImageData(0, stripTop, w, rows).data, w, rows, stride);
  }

  /** Distinct colours and drawn-sample count over one `getImageData` buffer. */
  private countColours(
    img: Uint8ClampedArray,
    w: number,
    h: number,
    stride: number,
  ): PixelSample {
    const seen = new Set<number>();
    const values: number[] = [];
    let nonBackground = 0;
    const bg = (img[0] << 16) | (img[1] << 8) | img[2];
    for (let y = 0; y < h; y += stride) {
      for (let x = 0; x < w; x += stride) {
        const i = (y * w + x) * 4;
        const key = (img[i] << 16) | (img[i + 1] << 8) | img[i + 2];
        seen.add(key);
        if (key !== bg) nonBackground++;
        if (values.length < 12) values.push(img[i], img[i + 1], img[i + 2]);
      }
    }
    this.lastSample = { distinct: seen.size, values, nonBackground };
    return this.lastSample;
  }

  static ctrlName(): string {
    return navigator.platform.toLowerCase().includes('mac') ? 'Cmd' : 'Ctrl';
  }
}
