<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  One oscilloscope, one canvas.

  The legend and the statistics are DOM rather than text painted into the plot, so
  they stay selectable and legible; the grid, the traces and the crosshair are the
  canvas, because they are the picture.

  The per-frame order is the core's contract, and it is the reason this reads the
  plot data itself rather than being handed it: `setScopeLayout` (which may resize
  and therefore clear the ring) and `scopeAdvanceScale` must both happen before
  anything is read, or the frame is drawn with last frame's scale or a stale ring.
-->
<script lang="ts">
  import { onMount } from 'svelte';
  import { t } from '../lib/i18n.svelte';
  import type { Session } from '../lib/session.svelte';
  import {
    formatHz,
    formatTime,
    formatValue,
    niceStep,
    parseScopeInfo,
    parseScopeStats,
    parseSpectrumInfo,
    parseXyInfo,
    plotScale,
    quantityLabel,
    type PlotScale,
    type ScopeInfo,
    type ScopePlotInfo,
    type ScopeStats,
    valueToY,
  } from '../lib/scopes';

  let {
    session,
    index,
    onsettings,
    stacked = false,
  }: {
    session: Session;
    index: number;
    onsettings: (index: number) => void;
    /** Inside a stacked column the dock draws the card, so the chart drops its own. */
    stacked?: boolean;
  } = $props();

  interface Trace {
    plot: ScopePlotInfo;
    data: Float64Array;
    stats: ScopeStats | null;
    scale: PlotScale;
  }

  let canvas = $state<HTMLCanvasElement | null>(null);
  let info = $state<ScopeInfo | null>(null);
  let traces = $state<Trace[]>([]);
  let selected = $state(false);
  let cursor = $state<{ x: number; time: number; values: string[] } | null>(null);
  let ctx: CanvasRenderingContext2D | null = null;
  let hoverX = $state<number | null>(null);

  /** Seconds per pixel column, as the core advanced the ring. */
  function stepSeconds(scope: ScopeInfo): number {
    // The core's own answer when the build has it; otherwise `max_time_step`,
    // which is what the ring advanced with.
    const fromCore = session.sim?.scopeSampleInterval?.(index);
    if (fromCore !== undefined && Number.isFinite(fromCore) && fromCore > 0) return fromCore;
    return session.maxTimeStep() * Math.max(1, scope.speed);
  }

  /** The midpoint of the newest column that holds samples. */
  function newestValue(trace: Trace): number {
    // The newest columns can be NaN: padding older than the recording (after a
    // zoom out) and the still-accumulating column under the write pointer.
    // The legend shows the newest column that actually has data.
    const n = trace.data.length;
    for (let k = n - 2; k >= 0; k -= 2) {
      const lo = trace.data[k];
      const hi = trace.data[k + 1];
      if (lo !== undefined && hi !== undefined && Number.isFinite(lo) && Number.isFinite(hi)) {
        return (lo + hi) / 2;
      }
    }
    return 0;
  }

  function draw(): void {
    const sim = session.sim;
    const c = canvas;
    if (sim === null || c === null || ctx === null) return;

    const dpr = window.devicePixelRatio || 1;
    const w = Math.max(40, Math.floor(c.clientWidth));
    const h = Math.max(30, Math.floor(c.clientHeight));
    if (c.width !== Math.round(w * dpr) || c.height !== Math.round(h * dpr)) {
      c.width = Math.round(w * dpr);
      c.height = Math.round(h * dpr);
    }

    // Layout first: it is what sizes (and on a shape change clears) the ring.
    sim.setScopeLayout(index, 0, 0, w, h);
    // Then the auto range for the frame about to be drawn.
    sim.scopeAdvanceScale?.(index);

    const scope = parseScopeInfo(sim.scopeInfo(index));
    if (scope === null) return;
    info = scope;

    const next: Trace[] = scope.plots.map((plot, p) => {
      const data = sim.scopePlotData(index, p);
      return {
        plot,
        data,
        stats: parseScopeStats(sim.scopePlotStats(index, p)),
        scale: plotScale(scope, plot, data),
      };
    });
    traces = next;
    selected = sim.scopeSelected() === index;
    paint(scope, next, w, h, dpr);
  }

  function paint(scope: ScopeInfo, list: Trace[], w: number, h: number, dpr: number): void {
    const g = ctx;
    if (g === null) return;
    const style = getComputedStyle(document.documentElement);
    const grid = style.getPropertyValue('--chart-grid').trim() || '#1d2836';
    const axis = style.getPropertyValue('--chart-axis').trim() || '#2f4055';
    const text = style.getPropertyValue('--text-dim').trim() || '#94a6bb';

    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, w, h);

    // The core decides which view a scope is in; the chart only draws it.
    if (scope.plot2d && session.sim?.scopeXyData !== undefined) {
      paintXy(g, scope, w, h, grid, axis);
      return;
    }
    if (scope.showFft && session.sim?.scopeSpectrum !== undefined) {
      paintSpectrum(g, list, w, h, grid, axis, text);
      return;
    }

    const first = list[0];
    const scale: PlotScale = first?.scale ?? { gridMax: 1, offset: 0 };
    const midY = h / 2;
    const halfH = h / 2;
    const step = stepSeconds(scope);
    // The original picks the first ladder value that covers about 20 px.
    const gridStepX = niceStep(1e-15, step * 20);
    const pxPerDivX = Math.max(8, Math.round(gridStepX / Math.max(1e-15, step)));
    const gridStepY = niceStep(1e-8, (20 * scale.gridMax) / Math.max(1, halfH));

    g.save();
    g.beginPath();
    g.rect(0, 0, w, h);
    g.clip();

    // Vertical (time) divisions, anchored at the right edge as the original did.
    g.lineWidth = 1;
    g.strokeStyle = grid;
    g.beginPath();
    for (let x = w; x >= 0; x -= pxPerDivX) {
      const px = Math.round(x) + 0.5;
      g.moveTo(px, 0);
      g.lineTo(px, h);
    }
    g.stroke();

    // Horizontal (value) divisions, the centre line drawn brighter.
    const pixelsPerUnit = halfH / Math.max(1e-12, scale.gridMax);
    const stepPx = gridStepY * pixelsPerUnit;
    if (stepPx > 1) {
      g.beginPath();
      for (let ll = -100; ll <= 100; ll++) {
        if (ll === 0) continue;
        const y = Math.round(midY - ll * stepPx + scale.offset * pixelsPerUnit) + 0.5;
        if (y < 0 || y > h) continue;
        g.moveTo(0, y);
        g.lineTo(w, y);
      }
      g.stroke();
      g.strokeStyle = axis;
      g.beginPath();
      g.moveTo(0, Math.round(midY) + 0.5);
      g.lineTo(w, Math.round(midY) + 0.5);
      g.stroke();
    }

    for (const trace of list) drawTraceBand(g, trace, w, midY, halfH);

    if (hoverX !== null) drawCrosshair(g, scope, list, hoverX, w, h, midY, halfH);
    g.restore();

    if (selected) {
      g.strokeStyle = style.getPropertyValue('--accent').trim() || '#58a6ff';
      g.lineWidth = 1;
      g.strokeRect(0.5, 0.5, w - 1, h - 1);
    }
  }

  /**
   * One trace, as the envelope the ring actually holds: a min/max pair per
   * column. The band between the columns' extremes is filled as a single
   * closed polygon, so its edges are one continuous anti-aliased line;
   * stroking each column separately — or joining a column's bottom to the
   * next column's top — puts sawtooth spikes along the envelope instead.
   *
   * A centre-line stroke goes on top afterwards, as wide as a column: where
   * the signal is steady (min == max) the band has no height, and the stroke
   * is what keeps the trace a continuous line there. Being the average of
   * the two edges, it never pokes outside the band where the band is thick.
   */
  function drawTraceBand(g: CanvasRenderingContext2D, trace: Trace, w: number, midY: number, halfH: number): void {
    const pairs = Math.floor(trace.data.length / 2);
    if (pairs < 1) return;
    const stepX = w / pairs;

    // Contiguous runs of finite columns; a NaN ends the current band.
    const xs: number[] = [];
    const tops: number[] = [];
    const bots: number[] = [];
    const flush = (): void => {
      const n = xs.length;
      if (n === 0) return;
      g.beginPath();
      if (n === 1) {
        g.moveTo(xs[0] as number, tops[0] as number);
        g.lineTo(xs[0] as number, bots[0] as number);
        g.lineWidth = Math.max(1, stepX);
        g.lineCap = 'round';
        g.stroke();
      } else {
        g.moveTo(xs[0] as number, tops[0] as number);
        for (let i = 1; i < n; i++) g.lineTo(xs[i] as number, tops[i] as number);
        for (let i = n - 1; i >= 0; i--) g.lineTo(xs[i] as number, bots[i] as number);
        g.closePath();
        g.fill();
        // The centre line, which lies strictly inside the band wherever the
        // band is at least as tall as the stroke.
        g.beginPath();
        for (let i = 0; i < n; i++) {
          const y = ((tops[i] as number) + (bots[i] as number)) / 2;
          if (i === 0) g.moveTo(xs[0] as number, y);
          else g.lineTo(xs[i] as number, y);
        }
        g.lineWidth = Math.max(1, stepX);
        g.lineJoin = 'round';
        g.lineCap = 'round';
        g.stroke();
      }
      xs.length = 0;
      tops.length = 0;
      bots.length = 0;
    };

    g.strokeStyle = trace.plot.color;
    g.fillStyle = trace.plot.color;
    for (let k = 0; k < pairs; k++) {
      const lo = trace.data[k * 2];
      const hi = trace.data[k * 2 + 1];
      if (lo === undefined || hi === undefined || !Number.isFinite(lo) || !Number.isFinite(hi)) {
        flush();
        continue;
      }
      xs.push((k + 0.5) * stepX);
      tops.push(valueToY(hi, trace.scale, midY, halfH));
      bots.push(valueToY(lo, trace.scale, midY, halfH));
    }
    flush();
  }

  /**
   * The spectrum, as the original's `drawFFT` drew it.
   *
   * Bins `0..spc/2` stretched over the width, so the right edge is Nyquist. Linear
   * magnitude by default; with the log flag the height is
   * `ln(mag)*ymult - ln(scale)*ymult` with `ymult = height/10`, referenced to the
   * scope's own per-unit scale — which is why the core hands the scale over.
   */
  function paintSpectrum(
    g: CanvasRenderingContext2D,
    list: Trace[],
    w: number,
    h: number,
    grid: string,
    axis: string,
    text: string,
  ): void {
    const sim = session.sim;
    if (sim?.scopeSpectrum === undefined) return;
    const raw = visiblePlotIndexes();
    const plot = raw[0] ?? 0;
    const magnitudes = sim.scopeSpectrum(index, plot);
    const header = parseSpectrumInfo(sim.scopeSpectrumInfo?.(index, plot) ?? 'null');
    const color = list.find((t) => t.plot)?.plot.color ?? '#ff0000';
    const log = (info?.logSpectrum ?? false) && header !== null;

    let peak = 0;
    for (let i = 0; i < magnitudes.length; i++) {
      const v = magnitudes[i];
      if (v !== undefined && Number.isFinite(v)) peak = Math.max(peak, v);
    }

    // Frequency grid: a ladder step that puts a line every ~80 px.
    const nyquist = header?.nyquistHz ?? 0;
    const bins = Math.max(1, magnitudes.length);
    const hzPerPx = nyquist / Math.max(1, w);
    const stepHz = niceStep(1e-9, hzPerPx * 80);

    g.save();
    g.strokeStyle = grid;
    g.lineWidth = 1;
    g.beginPath();
    for (let hz = 0; hz <= nyquist; hz += stepHz) {
      const x = Math.round((hz / Math.max(1e-12, nyquist)) * w) + 0.5;
      g.moveTo(x, 0);
      g.lineTo(x, h);
    }
    g.stroke();
    g.strokeStyle = axis;
    g.beginPath();
    g.moveTo(0, Math.round(h) - 0.5);
    g.lineTo(w, Math.round(h) - 0.5);
    g.stroke();

    const scale = header?.scale ?? 0;
    const ymult = h / 10;
    let peakBin = -1;
    let peakY = h;
    g.strokeStyle = color;
    g.beginPath();
    for (let i = 0; i < bins; i++) {
      const mag = magnitudes[i];
      if (mag === undefined || !Number.isFinite(mag)) continue;
      let y: number;
      if (log) {
        const floor = scale > 0 ? scale : 1e-12;
        y = h - (Math.log(Math.max(mag, 1e-15)) - Math.log(floor)) * ymult;
      } else {
        y = h - (mag / Math.max(1e-12, peak)) * (h - 2);
      }
      y = Math.max(0, Math.min(h, y));
      const x = (i / bins) * w;
      if (i === 0) g.moveTo(x, y);
      else g.lineTo(x, y);
      if (i > 0 && y < peakY) {
        peakY = y;
        peakBin = i;
      }
    }
    g.stroke();

    // The peak is the reason to look at a spectrum at all, so name it.
    if (peakBin > 0 && header !== null) {
      const hz = peakBin * header.binHz;
      const px = (peakBin / bins) * w;
      g.fillStyle = color;
      g.fillRect(Math.round(px), 0, 1, h);
      g.font = '10px ui-monospace, monospace';
      g.textBaseline = 'top';
      const label = formatHz(hz);
      g.fillText(label, Math.min(w - g.measureText(label).width - 2, px + 4), Math.max(2, peakY - 12));
    }

    // The axis read-out: DC on the left, Nyquist on the right.
    g.fillStyle = text;
    g.font = '10px ui-monospace, monospace';
    g.textBaseline = 'top';
    if (header !== null) {
      g.fillText('0 Hz', 4, 3);
      const label = formatHz(nyquist);
      g.fillText(label, w - g.measureText(label).width - 4, 3);
    }
    g.restore();
  }

  /** The X-Y locus: the original's `draw2d`, from the ring instead of a bitmap. */
  function paintXy(
    g: CanvasRenderingContext2D,
    scope: ScopeInfo,
    w: number,
    h: number,
    grid: string,
    axis: string,
  ): void {
    const sim = session.sim;
    if (sim?.scopeXyData === undefined) return;
    const points = sim.scopeXyData(index);
    const header = parseXyInfo(sim.scopeXyInfo?.(index) ?? 'null');
    const scaleX = header?.scaleX && header.scaleX > 0 ? header.scaleX : 1;
    const scaleY = header?.scaleY && header.scaleY > 0 ? header.scaleY : 1;

    const midX = w / 2;
    const midY = h / 2;
    g.save();
    g.strokeStyle = grid;
    g.lineWidth = 1;
    g.beginPath();
    for (let k = -4; k <= 4; k++) {
      if (k === 0) continue;
      const x = Math.round(midX + (k / 4) * midX) + 0.5;
      const y = Math.round(midY + (k / 4) * midY) + 0.5;
      g.moveTo(x, 0);
      g.lineTo(x, h);
      g.moveTo(0, y);
      g.lineTo(w, y);
    }
    g.stroke();
    g.strokeStyle = axis;
    g.beginPath();
    g.moveTo(0, Math.round(midY) + 0.5);
    g.lineTo(w, Math.round(midY) + 0.5);
    g.moveTo(Math.round(midX) + 0.5, 0);
    g.lineTo(Math.round(midX) + 0.5, h);
    g.stroke();

    const color = scope.plots[0]?.color ?? '#ff0000';
    g.strokeStyle = color;
    g.beginPath();
    let started = false;
    for (let i = 0; i + 1 < points.length; i += 2) {
      const x = points[i];
      const y = points[i + 1];
      if (x === undefined || y === undefined) continue;
      if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
      const px = midX + (x / scaleX) * midX;
      const py = midY - (y / scaleY) * midY;
      if (!started) {
        g.moveTo(px, py);
        started = true;
      } else {
        g.lineTo(px, py);
      }
    }
    g.stroke();
    g.restore();
  }

  /** Raw plot indexes the scope's flags admit, newest API when available. */
  function visiblePlotIndexes(): number[] {
    const raw = session.sim?.scopeVisiblePlots?.(index);
    if (raw !== undefined) {
      try {
        const parsed: unknown = JSON.parse(raw);
        if (Array.isArray(parsed)) return parsed.map((v) => Number(v));
      } catch {
        // Older core: fall through to the raw index.
      }
    }
    return [0];
  }

  /** The cursor: a vertical line and a dot on every trace, plus the read-out. */  function drawCrosshair(
    g: CanvasRenderingContext2D,
    scope: ScopeInfo,
    list: Trace[],
    x: number,
    w: number,
    h: number,
    midY: number,
    halfH: number,
  ): void {
    g.save();
    g.strokeStyle = 'rgba(230, 238, 246, 0.45)';
    g.setLineDash([3, 3]);
    g.beginPath();
    g.moveTo(Math.round(x) + 0.5, 0);
    g.lineTo(Math.round(x) + 0.5, h);
    g.stroke();
    g.setLineDash([]);

    const values: string[] = [];
    for (const trace of list) {
      const pairs = Math.floor(trace.data.length / 2);
      if (pairs < 1) continue;
      const k = Math.min(pairs - 1, Math.max(0, Math.round((x / w) * (pairs - 1))));
      const lo = trace.data[k * 2];
      const hi = trace.data[k * 2 + 1];
      // A NaN column has no reading; the crosshair says nothing about it.
      if (lo === undefined || hi === undefined || !Number.isFinite(lo) || !Number.isFinite(hi)) continue;
      const v = (lo + hi) / 2;
      values.push(formatValue(v, trace.plot.units));
      g.fillStyle = trace.plot.color;
      g.beginPath();
      g.arc(x, valueToY(v, trace.scale, midY, halfH), 2.5, 0, Math.PI * 2);
      g.fill();
    }
    // The newest column is "now"; the left edge is that much older. The core has
    // the authoritative mapping once it is there.
    const exact = session.sim?.scopeTimeAt?.(index, x);
    const secondsAgo = stepSeconds(scope) * (w - x);
    cursor = { x, time: exact ?? session.time() - secondsAgo, values };
    g.restore();
  }

  function onMove(event: MouseEvent): void {
    const c = canvas;
    if (c === null) return;
    const rect = c.getBoundingClientRect();
    hoverX = Math.max(0, Math.min(rect.width, event.clientX - rect.left));
  }

  function onLeave(): void {
    hoverX = null;
    cursor = null;
  }

  function onWheel(event: WheelEvent): void {
    // The original has no time-axis scroll: the trace is anchored at "now" and the
    // timebase is the speed. Wheel = one doubling, like its scope wheel.
    event.preventDefault();
    const next = event.deltaY < 0 ? scopeSpeed() * 2 : Math.max(1, Math.round(scopeSpeed() / 2));
    session.sim?.setScopeSpeed(index, next);
  }

  function scopeSpeed(): number {
    return info?.speed ?? 1;
  }

  function select(): void {
    session.sim?.setScopeSelected(index, true);
  }

  onMount(() => {
    const c = canvas;
    if (c === null) return;
    ctx = c.getContext('2d');
    if (ctx === null) throw new Error('Canvas2D is unavailable in this browser');
    const stop = session.onFrame(() => draw());
    return () => stop();
  });

  const title = $derived(info?.text !== null && info?.text !== undefined && info.text !== '' ? info.text : `${t('Scope')} #${index}`);
</script>

<figure class="chart" class:selected class:stacked>
  <figcaption>
    <!-- One line, never wrapped: the values are a read-out, and a legend that
         reflows makes the whole dock row jump. It scrolls instead. -->
    <div class="headline">
      <button class="name" onclick={select}>{title}</button>
      {#if info?.plot2d}
        <span class="axes">
          x {traces[0]?.plot.label ?? ''} · y {traces[1]?.plot.label ?? ''}
        </span>
      {/if}
      <span class="legend">
        {#each traces as trace, i (i)}
          <span class="entry">
            <span class="swatch" style:background={trace.plot.color}></span>
            <span class="qty">{quantityLabel(trace.plot.value)}</span>
            {trace.plot.label}
            <b>{formatValue(newestValue(trace), trace.plot.units)}</b>
          </span>
        {/each}
      </span>
    </div>
    <button
      class="gear"
      title={t('Scope Properties')}
      aria-label={t('Scope Properties')}
      onclick={(e) => {
        e.stopPropagation();
        onsettings(index);
      }}
    >
      <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true">
        <g stroke="currentColor" stroke-width="1.4" stroke-linecap="round" fill="none">
          <line x1="1.5" y1="4.5" x2="14.5" y2="4.5" />
          <line x1="1.5" y1="11.5" x2="14.5" y2="11.5" />
          <circle cx="10.5" cy="4.5" r="1.9" fill="var(--bg-elevated)" />
          <circle cx="5.5" cy="11.5" r="1.9" fill="var(--bg-elevated)" />
        </g>
      </svg>
    </button>
  </figcaption>

  <div class="plot">
    <canvas
      bind:this={canvas}
      onclick={select}
      onmousemove={onMove}
      onmouseleave={onLeave}
      onwheel={onWheel}
      aria-label={`${t('Scope')} #${index}`}
    ></canvas>
    {#if cursor !== null}
      <div class="cursor">
        <span>t = {formatTime(cursor.time)}</span>
        {#each cursor.values as value}<span>{value}</span>{/each}
      </div>
    {/if}
  </div>

  <div class="stats">
    {#if info?.showMax}<span>max {formatValue(traces[0]?.stats?.max ?? 0, traces[0]?.plot.units ?? 0)}</span>{/if}
    {#if info?.showMin}<span>min {formatValue(traces[0]?.stats?.min ?? 0, traces[0]?.plot.units ?? 0)}</span>{/if}
    {#if info?.showRms}<span>rms {formatValue(traces[0]?.stats?.rms ?? 0, traces[0]?.plot.units ?? 0)}</span>{/if}
    {#if info?.showAverage}<span>avg {formatValue(traces[0]?.stats?.average ?? 0, traces[0]?.plot.units ?? 0)}</span>{/if}
    {#if info?.showFreq}<span>f {formatHz(traces[0]?.stats?.frequency ?? 0)}</span>{/if}
    {#if info?.showDutyCycle}<span>duty {((traces[0]?.stats?.dutyCycle ?? 0) * 100).toFixed(1)}%</span>{/if}
    {#if info?.showScale}
      <span>{(traces[0]?.scale.gridMax ?? 1).toPrecision(3)} /div</span>
    {/if}
    <span class="dim">{t('speed')} {info?.speed ?? 1}</span>
    {#if traces.length > 1}<span class="dim">{traces.length} {t('plots')}</span>{/if}
  </div>
</figure>

<style>
  .chart {
    display: flex;
    flex-direction: column;
    flex: 1 1 320px;
    min-width: 260px;
    margin: 0;
    background: var(--bg-elevated);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    overflow: hidden;
  }

  .chart.stacked {
    flex: 1 1 0;
    background: none;
    border: 0;
    border-radius: 0;
    min-height: 120px;
  }

  .chart.selected {
    border-color: var(--accent);
  }

  figcaption {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 6px 4px 8px;
    border-bottom: 1px solid var(--border);
    font-size: 11.5px;
  }

  /* The read-out stays on one line and scrolls; the settings button does not
     scroll away with it. */
  .headline {
    display: flex;
    align-items: center;
    gap: 10px;
    flex: 1;
    min-width: 0;
    overflow-x: auto;
    white-space: nowrap;
    scrollbar-width: thin;
  }

  .name {
    flex: none;
    color: var(--text);
    font-weight: 600;
    white-space: nowrap;
    background: none;
    border-color: transparent;
    padding: 1px 4px;
  }

  .name:hover {
    color: var(--text);
    background: var(--bg-hover);
    border-color: var(--border);
  }

  .axes {
    font-size: 11px;
    color: var(--text-faint);
    white-space: nowrap;
  }

  .legend {
    display: flex;
    flex-wrap: nowrap;
    gap: 10px;
    flex: none;
  }

  .entry {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    flex: none;
    color: var(--text-dim);
    white-space: nowrap;
  }

  .entry b {
    color: var(--text);
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
    font-weight: 500;
    display: inline-block;
    /* The read-out lives in a fixed box: a changing sign, digit count or unit
       prefix moves the text inside it, not the entries that follow it. */
    min-width: 10ch;
  }

  .swatch {
    width: 8px;
    height: 8px;
    border-radius: 2px;
  }

  .qty {
    font-family: var(--font-mono);
    color: var(--text-faint);
  }

  .gear {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    padding: 3px 5px;
    background: none;
    border-color: transparent;
    color: var(--text-dim);
  }

  .gear:hover {
    color: var(--text);
    background: var(--bg-hover);
    border-color: var(--border);
  }

  .plot {
    position: relative;
    flex: 1;
    min-height: 60px;
  }

  canvas {
    display: block;
    width: 100%;
    height: 100%;
    cursor: crosshair;
  }

  .cursor {
    position: absolute;
    top: 4px;
    left: 6px;
    display: flex;
    gap: 10px;
    padding: 2px 6px;
    border-radius: var(--radius);
    background: color-mix(in srgb, var(--bg) 78%, transparent);
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text);
    pointer-events: none;
  }

  /* Like the headline: a read-out row never re-wraps (a second line would
     make the dock row jump as values change width), it scrolls instead. */
  .stats {
    display: flex;
    flex-wrap: nowrap;
    gap: 10px;
    padding: 3px 8px;
    border-top: 1px solid var(--border);
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-dim);
    overflow-x: auto;
    white-space: nowrap;
    scrollbar-width: thin;
  }

  .stats span {
    flex: none;
  }

  .dim {
    color: var(--text-faint);
  }
</style>
