<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The chart dock: the bottom panel that holds one chart per docked scope.

  The reference front-end paints its scopes into a strip inside the circuit canvas
  and reserves a quarter of the height whether or not a scope exists. A panel that
  only exists while there is something to plot is both simpler and better for the
  circuit: the canvas gets the space back, and a resize re-frames the circuit
  (`Session.setViewport` re-fits until the user moves the view themselves).
-->
<script lang="ts">
  import { onMount } from 'svelte';
  import { t } from '../lib/i18n.svelte';
  import type { Session } from '../lib/session.svelte';
  import { parseScopeInfo } from '../lib/scopes';
  import ScopeChart from './ScopeChart.svelte';

  let {
    session,
    onsettings,
  }: {
    session: Session;
    onsettings: (index: number) => void;
  } = $props();

  const HEIGHT_KEY = 'circuitjs-rs.charts.height';
  const MIN = 120;

  let height = $state(savedHeight());
  let collapsed = $state(false);
  let count = $state(0);
  /** Scopes grouped by their strip column: one card per column, stacked inside. */
  let groups = $state<{ position: number; indexes: number[] }[]>([]);

  function savedHeight(): number {
    const raw = Number(localStorage.getItem(HEIGHT_KEY));
    return Number.isFinite(raw) && raw >= MIN ? Math.round(raw) : 240;
  }

  /**
   * Group the scopes by the column the document gives them.
   *
   * The original lays its strip out in columns and stacks the scopes that share
   * one, sharing the first's timebase (`CirSim.setupScopes` then `layoutScopes`);
   * the dock keeps the same grouping, one card per column. Both the grouping and
   * the shared timebase are only touched when they actually change — writing a
   * rune every frame would re-render the charts 60 times a second.
   */
  function regroup(): void {
    const sim = session.sim;
    if (sim === null) return;
    const byPosition = new Map<number, number[]>();
    const speeds = new Map<number, number>();
    for (let i = 0; i < count; i++) {
      const info = parseScopeInfo(sim.scopeInfo(i));
      const position = info?.position ?? 0;
      const list = byPosition.get(position);
      if (list === undefined) byPosition.set(position, [i]);
      else list.push(i);
      if (info !== null) speeds.set(i, info.speed);
    }
    const next = [...byPosition.entries()]
      .sort((a, b) => a[0] - b[0])
      .map(([position, list]) => ({ position, indexes: list }));
    const key = next.map((g) => `${g.position}:${g.indexes.join('+')}`).join('|');
    if (key === groups.map((g) => `${g.position}:${g.indexes.join('+')}`).join('|')) return;
    groups = next;

    // A stacked column shares one timebase, as the original's layout forced.
    for (const group of next) {
      const first = group.indexes[0];
      const speed = first === undefined ? undefined : speeds.get(first);
      if (speed === undefined) continue;
      for (const i of group.indexes) {
        if (i !== first && speeds.get(i) !== speed) sim.setScopeSpeed(i, speed);
      }
    }
  }

  function startResize(event: MouseEvent): void {
    event.preventDefault();
    const startY = event.clientY;
    const startHeight = height;
    const onMove = (move: MouseEvent): void => {
      // Dragging the top edge up makes the panel taller, capped so the circuit
      // always keeps most of the window.
      const next = startHeight + (startY - move.clientY);
      height = Math.round(Math.min(window.innerHeight * 0.7, Math.max(MIN, next)));
    };
    const onUp = (): void => {
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
      localStorage.setItem(HEIGHT_KEY, String(height));
    };
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
  }

  function resizeByKey(event: KeyboardEvent): void {
    if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return;
    event.preventDefault();
    const delta = event.key === 'ArrowUp' ? 16 : -16;
    height = Math.round(Math.min(window.innerHeight * 0.7, Math.max(MIN, height + delta)));
    localStorage.setItem(HEIGHT_KEY, String(height));
  }

  onMount(() => {
    const stop = session.onFrame(() => {
      const n = session.sim?.scopeCount() ?? 0;
      if (n !== count) count = n;
      if (count > 0) regroup();
    });
    return () => stop();
  });
</script>

{#if count > 0}
  <section class="dock" style:height={collapsed ? 'auto' : `${height}px`} aria-label={t('Charts')}>
    {#if !collapsed}
      <!-- The handle is the panel's top edge; a button, so it works from the keyboard too. -->
      <button
        class="resize"
        type="button"
        aria-label={t('Resize')}
        onmousedown={startResize}
        onkeydown={resizeByKey}
      ></button>
    {/if}

    <header>
      <button
        class="twist"
        aria-expanded={!collapsed}
        aria-label={collapsed ? t('Expand') : t('Collapse')}
        onclick={() => (collapsed = !collapsed)}
      >
        <svg viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
          <path
            d={collapsed ? 'M4 2 L8 6 L4 10' : 'M2 4 L6 8 L10 4'}
            fill="none"
            stroke="currentColor"
            stroke-width="1.6"
            stroke-linecap="round"
          />
        </svg>
      </button>
      <span class="title">{t('Charts')}</span>
      <span class="count">{count}</span>
    </header>

    {#if !collapsed}
      <div class="charts">
        {#each groups as group (group.position)}
          <div class="group" class:stacked={group.indexes.length > 1}>
            {#each group.indexes as i (i)}
              <ScopeChart {session} index={i} {onsettings} stacked={group.indexes.length > 1} />
            {/each}
          </div>
        {/each}
      </div>
    {/if}
  </section>
{/if}

<style>
  .dock {
    display: flex;
    flex-direction: column;
    flex: none;
    min-height: 0;
    background: var(--bg-panel);
    border-top: 1px solid var(--border);
  }

  .resize {
    height: 5px;
    flex: none;
    cursor: ns-resize;
    background: linear-gradient(to bottom, transparent 40%, var(--border) 40%, var(--border) 60%, transparent 60%);
  }

  .resize:hover {
    background: var(--accent-dim);
  }

  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 3px 10px;
    font-size: 11.5px;
    color: var(--text-dim);
  }

  .twist {
    display: inline-flex;
    padding: 2px 4px;
    background: none;
    border-color: transparent;
    color: var(--text-dim);
  }

  .twist:hover {
    color: var(--text);
    background: var(--bg-hover);
  }

  .title {
    font-weight: 600;
    letter-spacing: 0.03em;
    text-transform: uppercase;
    font-size: 10.5px;
  }

  .count {
    font-family: var(--font-mono);
    color: var(--text-faint);
  }

  .charts {
    display: flex;
    gap: 8px;
    flex: 1;
    min-height: 0;
    padding: 0 8px 8px;
    overflow-x: auto;
  }

  /* One card per column of the document's strip layout. */
  .group {
    display: flex;
    flex-direction: column;
    gap: 6px;
    flex: 1 1 320px;
    min-width: 260px;
    min-height: 0;
  }

  .group.stacked {
    padding: 4px 6px;
    background: var(--bg);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    overflow-y: auto;
  }
</style>
