<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  Every measuring element in the circuit, with its live reading.

  The reference front-end has no equivalent: a probe's value only exists as text the
  core paints next to it (and a data recorder's samples are unreachable). The list is
  what makes "which probe was that?" answerable, and clicking a row selects the
  element so the schematic highlights the one it is describing.

  The set of elements is rescanned on a throttle rather than every frame — a full
  scan is one crossing and one JSON parse per element — but the values of the known
  ones are refreshed every frame, so the numbers stay live.
-->
<script lang="ts">
  import { onMount } from 'svelte';
  import { t } from '../lib/i18n.svelte';
  import { headline, parseMeasurement, recorderFileName, type Measurement } from '../lib/measure';
  import type { Session } from '../lib/session.svelte';

  let { session }: { session: Session } = $props();

  interface Row {
    index: number;
    data: Measurement;
  }

  /** Frames between full rescans; the values themselves refresh every frame. */
  const RESCAN_EVERY = 30;

  let rows = $state<Row[]>([]);
  let frame = 0;
  let lastCount = -1;

  function available(): boolean {
    return typeof session.sim?.measurementInfo === 'function';
  }

  function read(index: number): Measurement | null {
    const sim = session.sim;
    if (sim?.measurementInfo === undefined) return null;
    return parseMeasurement(sim.measurementInfo(index));
  }

  function rescan(): void {
    const sim = session.sim;
    if (sim === null) return;
    const found: Row[] = [];
    const count = sim.elementCount();
    for (let i = 0; i < count; i++) {
      const data = read(i);
      if (data !== null) found.push({ index: i, data });
    }
    rows = found;
    lastCount = count;
  }

  function refresh(): void {
    const next: Row[] = [];
    for (const row of rows) {
      const data = read(row.index);
      if (data !== null) next.push({ index: row.index, data });
    }
    // A row that stopped measuring means the document changed underneath us.
    if (next.length !== rows.length) rescan();
    else rows = next;
  }

  function download(row: Row): void {
    const sim = session.sim;
    if (sim?.dataRecorderText === undefined) return;
    const text = sim.dataRecorderText(row.index);
    if (text.length === 0) {
      session.message(t('No Data Yet'));
      return;
    }
    session.download(recorderFileName(), text);
  }

  function locate(row: Row): void {
    session.selectElement(row.index, false);
    session.message(`${row.data.label} #${row.index}`);
  }

  onMount(() => {
    const stop = session.onFrame(() => {
      if (!available()) return;
      frame++;
      if (frame % RESCAN_EVERY === 0 || rows.length === 0 || session.elements !== lastCount) rescan();
      else refresh();
    });
    return () => stop();
  });

  const isRecorder = (row: Row): boolean => row.data.kind === 'DataRecorder';
</script>

{#if available()}
  <section class="probes">
    <h2>{t('Measurements')}</h2>
    {#if rows.length === 0}
      <p class="dim">{t('no probes, meters or recorders in this circuit')}</p>
    {:else}
      <ul>
        {#each rows as row (row.index)}
          <li>
            <button class="entry" onclick={() => locate(row)} title={t('Select this element')}>
              <span class="label">{row.data.label || row.data.kind}</span>
              <span class="value" data-testid="probe-value">
                {headline(row.data)?.text ?? `${headline(row.data)?.value ?? 0} ${headline(row.data)?.unit ?? ''}`}
              </span>
            </button>
            {#if row.data.rows.length > 1}
              <dl>
                {#each row.data.rows.slice(1) as line (line.name)}
                  <dt>{line.name}</dt>
                  <dd>{line.text ?? `${line.value.toPrecision(4)} ${line.unit}`}</dd>
                {/each}
              </dl>
            {/if}
            {#if isRecorder(row)}
              <button class="export" onclick={() => download(row)}>{t('Download')}</button>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}

<style>
  .probes {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  h2 {
    margin: 0;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  li {
    border-left: 2px solid var(--border-strong);
    padding-left: 6px;
  }

  .entry {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: 8px;
    width: 100%;
    padding: 2px 4px;
    background: none;
    border-color: transparent;
    text-align: left;
  }

  .entry:hover {
    background: var(--bg-hover);
  }

  .label {
    color: var(--text-dim);
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .value {
    font-family: var(--font-mono);
    font-size: 11.5px;
    color: var(--text);
    white-space: nowrap;
  }

  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 0 8px;
    margin: 2px 0 0;
    padding-left: 4px;
    font-size: 11px;
    color: var(--text-faint);
  }

  dt,
  dd {
    margin: 0;
  }

  dd {
    font-family: var(--font-mono);
    text-align: right;
    color: var(--text-dim);
  }

  .export {
    margin: 2px 0 0 4px;
    padding: 1px 6px;
    font-size: 11px;
  }

  .dim {
    margin: 0;
    color: var(--text-faint);
    font-size: 11.5px;
  }
</style>
