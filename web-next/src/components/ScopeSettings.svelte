<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  Scope properties.

  The original has no `getEditInfo` for a scope: `ScopePropertiesDialog` writes the
  scope's fields directly. This does the same through the wasm surface, and re-reads
  `scopeInfo` after every change — the reference front-end's panel does not, which is
  why its scale read-out goes stale the moment you touch the speed.

  Everything the core does not expose yet is disabled with a reason rather than
  shown as a control that does nothing.
-->
<script lang="ts">
  import { t } from '../lib/i18n.svelte';
  import { FLAG, parseScopeInfo, type ScopeInfo } from '../lib/scopes';
  import type { Session } from '../lib/session.svelte';
  import Modal from './Modal.svelte';

  let {
    session,
    index,
    onclose,
  }: {
    session: Session;
    index: number;
    onclose: () => void;
  } = $props();

  let info = $state<ScopeInfo | null>(null);

  function reload(): void {
    const sim = session.sim;
    info = sim === null ? null : parseScopeInfo(sim.scopeInfo(index));
  }

  reload();

  function flag(bit: number, on: boolean): void {
    session.sim?.setScopeFlag(index, bit, on);
    reload();
  }


  function speed(factor: number): void {
    const sim = session.sim;
    if (sim === null) return;
    const next = Math.min(1024, Math.max(1, Math.round((info?.speed ?? 1) * factor)));
    sim.setScopeSpeed(index, next);
    reload();
  }

  /** Seconds per division at the current speed: what the time grid shows. */
  const secondsPerDiv = $derived((info?.speed ?? 1) * session.maxTimeStep() * 20);

  function setPlotScale(plot: number, value: number): void {
    session.sim?.setScopePlotScale?.(index, plot, value);
    reload();
  }

  function setAc(plot: number, on: boolean): void {
    session.sim?.setScopePlotAc?.(index, plot, on);
    reload();
  }

  const hasPlotSetters = $derived(typeof session.sim?.setScopePlotScale === 'function');
  const hasAcSetter = $derived(typeof session.sim?.setScopePlotAc === 'function');
  const spectra = $derived(typeof session.sim?.scopeSpectrum === 'function');
</script>

<Modal title={`${t('Scope Properties')} #${index}`} {onclose} actions={[{ label: t('Close'), primary: true, action: onclose }]}>
  {#snippet children()}
    {#if info === null}
      <p class="dim">{t('scope data unavailable')}</p>
    {:else}
      <section>
        <h3>{t('Vertical Scale')}</h3>
        <div class="radios">
          <label class="edit-row">
            <input
              type="radio"
              name="scale"
              checked={!info.manualScale && !info.maxScale}
              onchange={() => {
                flag(FLAG.MAN_SCALE, false);
                flag(FLAG.MAX_SCALE, false);
              }}
            />
            {t('Auto')}
          </label>
          <label class="edit-row">
            <input
              type="radio"
              name="scale"
              checked={info.maxScale}
              onchange={() => {
                flag(FLAG.MAN_SCALE, false);
                flag(FLAG.MAX_SCALE, true);
              }}
            />
            {t('Auto (Max Scale)')}
          </label>
          <label class="edit-row">
            <input
              type="radio"
              name="scale"
              checked={info.manualScale}
              onchange={() => flag(FLAG.MAN_SCALE, true)}
            />
            {t('Manual')}
          </label>
        </div>
        {#if info.manualScale && !hasPlotSetters}
          <p class="dim">{t('manual per-division values need a newer simulation core')}</p>
        {/if}
      </section>

      {#if info.manualScale && hasPlotSetters}
        <section>
          <h3>{t('Volts/Div')}</h3>
          {#each info.plots as plot, p (p)}
            <label class="edit-row">
              <span class="name"><span class="swatch" style:background={plot.color}></span>{plot.label}</span>
              <input
                type="text"
                value={String(plot.manScale)}
                onchange={(e) => {
                  const value = Number.parseFloat(e.currentTarget.value);
                  if (Number.isFinite(value) && value > 0) setPlotScale(p, value);
                }}
              />
            </label>
          {/each}
        </section>
      {/if}

      <section>
        <h3>{t('Vertical Position')}</h3>
        {#each info.plots as plot, p (p)}
          <label class="edit-row">
            <span class="name"><span class="swatch" style:background={plot.color}></span>{plot.label}</span>
            <input
              type="range"
              min="-100"
              max="100"
              step="1"
              disabled={!hasPlotSetters}
              value={plot.manVPosition}
              oninput={(e) => session.sim?.setScopePlotPosition?.(index, p, Number(e.currentTarget.value))}
              onchange={reload}
            />
          </label>
        {/each}
      </section>

      <section>
        <h3>{t('Horizontal Scale')}</h3>
        <div class="row">
          <button onclick={() => speed(0.5)} aria-label={t('Slower')}>◀</button>
          <span class="readout">
            {info.speed} {t('timesteps/pixel')} · {secondsPerDiv < 1e-3 ? `${(secondsPerDiv * 1e6).toFixed(1)} µs` : `${(secondsPerDiv * 1e3).toFixed(2)} ms`}/{t('div')}
          </span>
          <button onclick={() => speed(2)} aria-label={t('Faster')}>▶</button>
        </div>
      </section>

      <section>
        <h3>{t('Show')}</h3>
        <div class="checks">
          <label class="edit-row">
            <input type="checkbox" checked={(info.flags & FLAG.SHOW_V) !== 0} onchange={(e) => flag(FLAG.SHOW_V, e.currentTarget.checked)} />
            {t('Show Voltage')}
          </label>
          <label class="edit-row">
            <input type="checkbox" checked={(info.flags & FLAG.SHOW_I) !== 0} onchange={(e) => flag(FLAG.SHOW_I, e.currentTarget.checked)} />
            {t('Show Current')}
          </label>
          <label class="edit-row">
            <input type="checkbox" checked={info.showScale} onchange={(e) => flag(FLAG.SHOW_SCALE, e.currentTarget.checked)} />
            {t('Show Scale')}
          </label>
          <label class="edit-row">
            <input type="checkbox" checked={info.showMax} onchange={(e) => flag(FLAG.MAX_OFF, !e.currentTarget.checked)} />
            {t('Show Peak Value')}
          </label>
          <label class="edit-row">
            <input type="checkbox" checked={info.showMin} onchange={(e) => flag(FLAG.SHOW_MIN, e.currentTarget.checked)} />
            {t('Show Negative Peak Value')}
          </label>
          <label class="edit-row">
            <input type="checkbox" checked={info.showFreq} onchange={(e) => flag(FLAG.SHOW_FREQ, e.currentTarget.checked)} />
            {t('Show Frequency')}
          </label>
          <label class="edit-row">
            <input type="checkbox" checked={info.showAverage} onchange={(e) => flag(FLAG.SHOW_AVG, e.currentTarget.checked)} />
            {t('Show Average')}
          </label>
          <label class="edit-row">
            <input type="checkbox" checked={info.showRms} onchange={(e) => flag(FLAG.SHOW_RMS, e.currentTarget.checked)} />
            {t('Show RMS Average')}
          </label>
          <label class="edit-row">
            <input type="checkbox" checked={info.showDutyCycle} onchange={(e) => flag(FLAG.SHOW_DUTY, e.currentTarget.checked)} />
            {t('Show Duty Cycle')}
          </label>
        </div>
      </section>

      <section>
        <h3>{t('Display')}</h3>
        <div class="checks">
          <label class="edit-row">
            <input
              type="checkbox"
              checked={info.showFft}
              disabled={!spectra}
              onchange={(e) => {
                const on = e.currentTarget.checked;
                const sim = session.sim;
                if (sim?.setScopeDisplay !== undefined) sim.setScopeDisplay(index, on ? 'fft' : 'time');
                else flag(FLAG.SHOW_FFT, on);
              }}
            />
            {t('Spectrum')}
          </label>
          <label class="edit-row">
            <input
              type="checkbox"
              checked={info.logSpectrum}
              disabled={!spectra}
              onchange={(e) => flag(FLAG.LOG_SPECTRUM, e.currentTarget.checked)}
            />
            {t('Log Spectrum')}
          </label>
          <label class="edit-row">
            <input
              type="checkbox"
              checked={info.plot2d}
              disabled={!spectra}
              onchange={(e) => (e.currentTarget.checked ? session.sim?.setScopeDisplay?.(index, 'xy') : session.sim?.setScopeDisplay?.(index, 'time'))}
            />
            {t('V-vs-I (X-Y)')}
          </label>
        </div>
        {#if !spectra}
          <p class="dim">{t('the spectrum and X-Y views need a newer simulation core')}</p>
        {/if}
        {#if hasAcSetter}
          <h3>{t('Coupling')}</h3>
          {#each info.plots as plot, p (p)}
            {#if plot.units === 0}
              <label class="edit-row">
                <span class="name"><span class="swatch" style:background={plot.color}></span>{plot.label}</span>
                <input type="checkbox" checked={plot.acCoupled} onchange={(e) => setAc(p, e.currentTarget.checked)} />
                {t('AC coupled')}
              </label>
            {/if}
          {/each}
        {/if}
      </section>

      <section>
        <h3>{t('Label')}</h3>
        <input
          type="text"
          value={info.text ?? ''}
          placeholder={info.plots.map((p) => p.label).join(', ')}
          disabled={typeof session.sim?.setScopeText !== 'function'}
          onchange={(e) => session.sim?.setScopeText?.(index, e.currentTarget.value)}
        />
      </section>
    {/if}
  {/snippet}
</Modal>

<style>
  section {
    margin-bottom: 14px;
  }

  h3 {
    margin: 0 0 6px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .edit-row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 2px 0;
  }

  .radios,
  .checks {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 18px;
  }

  .checks {
    flex-direction: column;
    gap: 2px;
  }

  .name {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex: 1;
    min-width: 0;
  }

  .swatch {
    width: 8px;
    height: 8px;
    border-radius: 2px;
    flex: none;
  }

  .edit-row input[type='text'] {
    width: 90px;
  }

  .edit-row input[type='range'] {
    flex: 1;
    max-width: 200px;
    accent-color: var(--accent);
  }

  .row {
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .readout {
    font-family: var(--font-mono);
    font-size: 11.5px;
    color: var(--text-dim);
  }

  .dim {
    color: var(--text-faint);
    font-size: 11.5px;
  }

</style>
