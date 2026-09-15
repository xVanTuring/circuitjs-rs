<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The right-hand inspector: the slow controls, and the read-out the original painted
  into the bottom of its canvas.

  The read-out is DOM here rather than canvas text so it can be selected and copied,
  and so it stays legible when the circuit is zoomed out.
-->
<script lang="ts">
  import { OPTION_CANDIDATES } from '../lib/sim-api';
  import ProbePanel from './ProbePanel.svelte';
  import SerialConsole from './SerialConsole.svelte';
  import type { Session } from '../lib/session.svelte';
  import { circuitDesc, t } from '../lib/i18n.svelte';

  let { session, showInfoBox = true }: { session: Session; showInfoBox?: boolean } = $props();

  /** Read an option, re-reading it whenever anything changed an option. */
  function opt(candidates: readonly string[]): number {
    void session.optionsVersion;
    return session.optionValue(candidates);
  }
</script>

<aside class="inspector">
  <section>
    <label for="speed">{t('Simulation Speed')}</label>
    <input
      id="speed"
      type="range"
      min="0"
      max="260"
      step="1"
      value={opt(OPTION_CANDIDATES.speed)}
      oninput={(e) => session.setOption(OPTION_CANDIDATES.speed, Number(e.currentTarget.value))}
    />
    <div class="value">{opt(OPTION_CANDIDATES.speed)}</div>
  </section>

  <section>
    <label for="current">{t('Current Speed')}</label>
    <input
      id="current"
      type="range"
      min="1"
      max="100"
      step="1"
      value={opt(OPTION_CANDIDATES.currentSpeed)}
      oninput={(e) => session.setOption(OPTION_CANDIDATES.currentSpeed, Number(e.currentTarget.value))}
    />
    <div class="value">{opt(OPTION_CANDIDATES.currentSpeed)}</div>
  </section>

  <section>
    <label for="power">{t('Power Brightness')}</label>
    <input
      id="power"
      type="range"
      min="1"
      max="100"
      step="1"
      disabled={opt(OPTION_CANDIDATES.showPower) === 0}
      value={opt(OPTION_CANDIDATES.powerBrightness)}
      oninput={(e) => session.setOption(OPTION_CANDIDATES.powerBrightness, Number(e.currentTarget.value))}
    />
    <div class="value">{opt(OPTION_CANDIDATES.powerBrightness)}</div>
  </section>

  <section class="circuit">
    <h2>{t('Current Circuit:')}</h2>
    <div class="name">{session.circuitName ? t(session.circuitName) : t('no circuit loaded')}</div>
    <div class="dim">{session.elements} {t('elements')} · {session.mouseMode}</div>
    {#if circuitDesc(session.circuitFile) !== ''}
      <div class="desc-head">{t('About this circuit')}</div>
      <p class="desc">{circuitDesc(session.circuitFile)}</p>
    {/if}
  </section>

  {#if showInfoBox}
  <section class="readout">
    <h2>{t('Readout')}</h2>
    <div class="lines" data-testid="readout">
      {#each session.infoLines as line}
        <div>{line}</div>
      {:else}
        <div class="dim">—</div>
      {/each}
    </div>
    {#if session.stopMessage}
      <div class="stopped">{session.stopMessage}</div>
    {/if}
  </section>
  {/if}

  <ProbePanel {session} />

  <SerialConsole {session} />
</aside>

<style>
  .inspector {
    width: 232px;
    flex: none;
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 12px;
    overflow-y: auto;
    background: var(--bg-panel);
    border-left: 1px solid var(--border);
  }

  section {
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

  label {
    font-size: 12px;
  }

  input[type='range'] {
    width: 100%;
    accent-color: var(--accent);
  }

  .value {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-dim);
    text-align: right;
  }

  .name {
    font-size: 12px;
    word-break: break-all;
  }

  .dim {
    color: var(--text-faint);
    font-size: 11px;
  }

  .desc-head {
    margin-top: 8px;
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.04em;
    color: var(--text-faint);
    text-transform: uppercase;
  }

  .desc {
    margin: 2px 0 0;
    font-size: 11px;
    line-height: 1.6;
    color: var(--text-dim);
  }

  .readout {
    flex: 1;
    min-height: 60px;
  }

  .lines {
    font-family: var(--font-mono);
    font-size: 11.5px;
    color: var(--text);
    white-space: pre-wrap;
    word-break: break-word;
  }

  .stopped {
    margin-top: 6px;
    color: var(--bad);
    font-size: 11.5px;
  }
</style>
