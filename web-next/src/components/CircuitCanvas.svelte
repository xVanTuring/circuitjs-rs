<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The circuit canvas: display-list replay plus the pointer gestures the core expects.

  All semantics stay in the core. These handlers only translate a pointer event into
  the call the core documents (`mouseDown`/`mouseDrag`/`mouseUp`, `wheel`, `key`), so
  this front-end cannot disagree with the reference one about what a click does.
-->
<script module lang="ts">
  /** Where a right-click landed: canvas pixels for the core, viewport for the menu. */
  export interface ContextPoint {
    x: number;
    y: number;
    clientX: number;
    clientY: number;
    /** The element under the pointer, or -1 for empty space. */
    index: number;
  }
</script>

<script lang="ts">
  import { onMount } from 'svelte';
  import { TextMeasurer, replay, viewTransform } from '../lib/renderer';
  import { OPTION_CANDIDATES, type SimLike } from '../lib/sim-api';
  import { CIRCUIT_BG, CIRCUIT_BG_WHITE, GRID_DARK, GRID_LIGHT } from '../lib/theme';
  import { modsOf, type KeyCommands, type PixelSample, type Session } from '../lib/session.svelte';
  import { t } from '../lib/i18n.svelte';

  let {
    session,
    commands = {},
    onEditElement,
    onContextMenu,
  }: {
    session: Session;
    commands?: KeyCommands;
    onEditElement?: (index: number) => void;
    onContextMenu?: (at: ContextPoint) => void;
  } = $props();

  let wrap = $state<HTMLDivElement | null>(null);
  let canvas = $state<HTMLCanvasElement | null>(null);
  let ctx: CanvasRenderingContext2D | null = null;
  const measurer = new TextMeasurer();
  let dragging = false;

  const dpr = (): number => window.devicePixelRatio || 1;

  function resize(): void {
    const c = canvas;
    const box = wrap;
    if (c === null || box === null) return;
    const ratio = dpr();
    const w = Math.max(1, Math.floor(box.clientWidth));
    const h = Math.max(1, Math.floor(box.clientHeight));
    c.width = Math.round(w * ratio);
    c.height = Math.round(h * ratio);
    c.style.width = `${w}px`;
    c.style.height = `${h}px`;
    session.setViewport(w, h);
    draw();
  }

  function draw(): void {
    const c = canvas;
    const sim = session.sim;
    if (c === null || ctx === null || sim === null) return;
    const ratio = dpr();
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.fillStyle = session.whiteBackground ? CIRCUIT_BG_WHITE : CIRCUIT_BG;
    ctx.fillRect(0, 0, c.width, c.height);
    drawGrid(sim);

    const ops = sim.render(measurer.measure);
    const texts = sim.texts().split('\u001f');
    ctx.setTransform(...viewTransform(sim.view(), ratio));
    ctx.save();
    replay(ctx, ops, texts);
    ctx.restore();
  }

  /**
   * The background grid: one cell per core grid step (the `grid_size` option,
   * 8 or 16 circuit units), so posts visibly sit on intersections.
   *
   * This is front-end decoration, like the dark background itself — the
   * original never painted a grid, so it stays out of the core's display list.
   * Every fourth line is the major one; when zoomed out past legibility the
   * spacing doubles until cells are at least ~7 device pixels apart.
   */
  function drawGrid(sim: SimLike): void {
    const c = canvas;
    const g = ctx;
    if (c === null || g === null) return;
    const view = sim.view();
    const scale = view[0] * dpr(); // device pixels per circuit unit
    if (!Number.isFinite(scale) || scale <= 0) return;
    let step = session.optionValue(OPTION_CANDIDATES.smallGrid) || 16;
    while (step * scale < 7) step *= 2;
    const px = step * scale;
    const palette = session.whiteBackground ? GRID_LIGHT : GRID_DARK;
    g.save();
    g.setTransform(1, 0, 0, 1, 0, 0);
    g.lineWidth = 1;
    // The minor pass skips every fourth line; the major pass draws only those.
    const isMajor = (k: number): boolean => ((k % 4) + 4) % 4 === 0;
    for (const [major, color] of [
      [false, palette.minor],
      [true, palette.major],
    ] as const) {
      g.strokeStyle = color;
      g.beginPath();
      const x0 = view[4] * dpr();
      const y0 = view[5] * dpr();
      for (let k = Math.ceil(-x0 / px); k * px + x0 <= c.width; k++) {
        if (isMajor(k) !== major) continue;
        const x = Math.round(k * px + x0) + 0.5;
        g.moveTo(x, 0);
        g.lineTo(x, c.height);
      }
      for (let k = Math.ceil(-y0 / px); k * px + y0 <= c.height; k++) {
        if (isMajor(k) !== major) continue;
        const y = Math.round(k * px + y0) + 0.5;
        g.moveTo(0, y);
        g.lineTo(c.width, y);
      }
      g.stroke();
    }
    g.restore();
  }

  function point(e: MouseEvent): [number, number] {
    const c = canvas;
    if (c === null) return [0, 0];
    const rect = c.getBoundingClientRect();
    return [e.clientX - rect.left, e.clientY - rect.top];
  }

  /**
   * Read the canvas back so the smoke test can prove the frame is not stale.
   *
   * The whole frame is sampled on a stride: probing single pixels through
   * `getImageData` misses thin strokes (a 3-unit line at 100% zoom is about four
   * device pixels, and a 24x24 grid can step straight over every one of them).
   * "Background" is the most common colour rather than the pixel in the corner —
   * a wire or a label can land in the corner, and then every background pixel
   * would count as drawn.
   */
  function sample(stride = 3): PixelSample {
    const c = canvas;
    if (c === null || ctx === null) return { distinct: 0, values: [], nonBackground: 0 };
    const w = c.width;
    const h = c.height;
    const img = ctx.getImageData(0, 0, w, h).data;
    const key = (i: number): number => (img[i] << 16) | (img[i + 1] << 8) | img[i + 2];

    const counts = new Map<number, number>();
    const values: number[] = [];
    for (let y = 0; y < h; y += stride) {
      for (let x = 0; x < w; x += stride) {
        const k = key((y * w + x) * 4);
        counts.set(k, (counts.get(k) ?? 0) + 1);
        if (values.length < 12) values.push(k);
      }
    }
    let background = 0;
    let most = -1;
    for (const [k, n] of counts) {
      if (n > most) {
        most = n;
        background = k;
      }
    }
    let nonBackground = 0;
    for (const [k, n] of counts) {
      if (k !== background) nonBackground += n;
    }
    return { distinct: counts.size, values, nonBackground };
  }

  function onMouseDown(e: MouseEvent): void {
    if (e.button === 2) return; // the context menu opens on the same event
    canvas?.focus();
    e.preventDefault();
    const [x, y] = point(e);
    dragging = true;
    session.markViewTouched();
    session.sim?.mouseDown(x, y, modsOf(e));
  }

  function onMouseMove(e: MouseEvent): void {
    const sim = session.sim;
    if (sim === null) return;
    const [x, y] = point(e);
    if (dragging) sim.mouseDrag(x, y);
    else sim.mouseMove(x, y);
  }

  function onMouseLeave(): void {
    if (dragging) return;
    // Far off-canvas: the core clears its hover element, as the original did.
    session.sim?.mouseMove(-1000, -1000);
  }

  function onDblClick(e: MouseEvent): void {
    e.preventDefault();
    const sim = session.sim;
    if (sim === null || !session.editable) return;
    const [x, y] = point(e);
    sim.mouseMove(x, y);
    const index = sim.mouseElm();
    if (index < 0) return;
    // The original refuses to open the editor for switches: a click has already
    // flipped them.
    if (session.elementInfo(index)?.isSwitch === true) return;
    onEditElement?.(index);
  }

  function onContextMenuEvent(e: MouseEvent): void {
    e.preventDefault();
    const sim = session.sim;
    const [x, y] = point(e);
    // `mouseMove` first: the core decides which element the menu is about.
    const index = sim === null ? -1 : (sim.mouseMove(x, y), sim.mouseElm());
    onContextMenu?.({ x, y, clientX: e.clientX, clientY: e.clientY, index });
  }

  onMount(() => {
    const c = canvas;
    if (c === null || wrap === null) return;
    ctx = c.getContext('2d', { alpha: false });
    if (ctx === null) throw new Error('Canvas2D is unavailable in this browser');

    const stopFrame = session.onFrame(() => draw());
    session.registerSampler((stride) => sample(stride));
    const observer = new ResizeObserver(() => resize());
    observer.observe(wrap);

    const onWheel = (e: WheelEvent): void => {
      e.preventDefault();
      const [x, y] = point(e);
      session.markViewTouched();
      session.sim?.wheel(e.deltaY, x, y);
    };
    c.addEventListener('wheel', onWheel, { passive: false });

    const onWindowResize = (): void => resize();
    window.addEventListener('resize', onWindowResize);

    const onMouseUp = (e: MouseEvent): void => {
      if (!dragging) return;
      dragging = false;
      const [x, y] = point(e);
      session.sim?.mouseUp(x, y);
    };
    window.addEventListener('mouseup', onMouseUp);

    const onKeyDown = (e: KeyboardEvent): void => session.onKeyDown(e, commands);
    window.addEventListener('keydown', onKeyDown);

    resize();

    return () => {
      stopFrame();
      session.registerSampler(null);
      observer.disconnect();
      c.removeEventListener('wheel', onWheel);
      window.removeEventListener('resize', onWindowResize);
      window.removeEventListener('mouseup', onMouseUp);
      window.removeEventListener('keydown', onKeyDown);
    };
  });
</script>

<div class="canvas-wrap" bind:this={wrap}>
  <canvas
    bind:this={canvas}
    tabindex="0"
    aria-label={t('Circuit Editor')}
    onmousedown={onMouseDown}
    onmousemove={onMouseMove}
    onmouseleave={onMouseLeave}
    ondblclick={onDblClick}
    oncontextmenu={onContextMenuEvent}
  ></canvas>

  {#if !session.running}
    <div class="overlay-stop">■ {t('Stop')}</div>
  {/if}

  {#if session.stopMessage}
    <div class="overlay-message">{session.stopMessage}</div>
  {/if}
</div>

<style>
  .canvas-wrap {
    position: relative;
    flex: 1;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }

  canvas {
    display: block;
    outline: none;
    cursor: crosshair;
    touch-action: none;
  }

  .overlay-stop {
    position: absolute;
    left: 10px;
    bottom: 10px;
    color: #ff8080;
    font-weight: 600;
    pointer-events: none;
  }

  .overlay-message {
    position: absolute;
    left: 50%;
    top: 10px;
    translate: -50% 0;
    padding: 4px 10px;
    border-radius: var(--radius);
    background: color-mix(in srgb, var(--bad) 22%, var(--bg-panel));
    border: 1px solid color-mix(in srgb, var(--bad) 45%, var(--border));
    pointer-events: none;
  }
</style>
