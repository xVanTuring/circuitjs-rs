<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The element editor, generated from the core's `editRows(i)` — the same dialog the
  original built from `CircuitElm.getEditInfo`, so a new editable property in Rust
  needs no work here.
-->
<script lang="ts">
  import type { Session } from '../lib/session.svelte';
  import { t } from '../lib/i18n.svelte';
  import { fmt } from '../lib/units';
  import { parseEditRows, parseUnits, type EditRow } from '../lib/editrows';
  import Modal from './Modal.svelte';

  let {
    session,
    index,
    onclose,
  }: { session: Session; index: number; onclose: () => void } = $props();

  /** A row plus the widget state the core's numbers are edited in. */
  interface Row {
    core: EditRow;
    /** The row's position in the core's list — what `setEditValue` takes. */
    slot: number;
    /** A text row's contents, re-parsed on apply. */
    text: string;
    checked: boolean;
    selected: number;
    invalid: boolean;
  }

  let rows = $state<Row[]>([]);
  /** `pushUndo` snapshots the circuit, so it belongs before the first write, once. */
  let undoPushed = false;

  const info = $derived(session.elementInfo(index));
  const title = $derived(`${t('Element Editor')}: ${info?.name ?? `#${index}`}`);
  const hasTextSetter = $derived(typeof session.sim?.setEditText === 'function');

  function isStringRow(core: EditRow): boolean {
    return core.widget === 'textarea' || (core.widget === 'text' && core.text !== undefined);
  }

  // Re-read after every write: the core flags a row whose value changes the shape
  // of the dialog (a model picker) with `new_dialog`, which is not in the payload.
  function reload(): void {
    const sim = session.sim;
    const parsed = sim === null ? [] : parseEditRows(sim.editRows(index));
    rows = parsed.map((core, slot) => ({
      core,
      slot,
      text: isStringRow(core) ? (core.text ?? '') : fmt(core.value, 6),
      checked: core.checked ?? core.value !== 0,
      selected: core.selected ?? Math.max(0, Math.round(core.value)),
      invalid: false,
    }));
  }

  function write(slot: number, value: number): void {
    const sim = session.sim;
    if (sim === null) return;
    if (!undoPushed) {
      undoPushed = true;
      session.pushUndo();
    }
    sim.setEditValue(index, slot, value);
  }

  function writeText(slot: number, value: string): void {
    const sim = session.sim;
    if (sim === null || typeof sim.setEditText !== 'function') return;
    if (!undoPushed) {
      undoPushed = true;
      session.pushUndo();
    }
    sim.setEditText(index, slot, value);
  }

  function valueOf(row: Row): number | null {
    if (row.core.widget === 'checkbox') return row.checked ? 1 : 0;
    if (row.core.widget === 'choice') return row.selected;
    return parseUnits(row.text);
  }

  function coreValue(row: Row): number {
    if (row.core.widget === 'choice') {
      return row.core.selected ?? Math.max(0, Math.round(row.core.value));
    }
    return row.core.value;
  }

  /** Checkbox and choice rows reach the core as soon as they are touched. */
  function writeThrough(row: Row): void {
    const value = valueOf(row);
    if (value !== null) write(row.slot, value);
    reload();
  }

  /** A button row acts at once rather than waiting for Apply; it edits no value. */
  function press(row: Row): void {
    session.sim?.setEditValue(index, row.slot, 0);
    reload();
  }

  function apply(andClose: boolean): void {
    let anyBad = false;
    for (const row of rows) {
      if (row.core.widget === 'button') continue;
      if (isStringRow(row.core)) {
        if (hasTextSetter && row.text !== (row.core.text ?? '')) {
          writeText(row.slot, row.text);
        }
        continue;
      }
      const value = valueOf(row);
      if (value === null) {
        row.invalid = true;
        anyBad = true;
        continue;
      }
      if (value !== coreValue(row)) write(row.slot, value);
    }
    reload();
    if (andClose && !anyBad) onclose();
  }

  reload();

  // Pointing an open editor at another element (a host that reuses the component
  // instead of remounting it) starts the editor over. -1 is no element's index.
  let shown = -1;
  $effect(() => {
    if (index === shown) return;
    shown = index;
    undoPushed = false;
    reload();
  });
</script>

<Modal {title} {onclose} actions={[
  { label: t('Apply'), action: () => apply(false) },
  { label: t('OK'), primary: true, action: () => apply(true) },
  { label: t('Cancel'), action: onclose },
]}>
  {#snippet children()}
    <div class="edit-rows">
      {#each rows as row (row.slot)}
        {#if row.core.widget === 'button'}
          <div class="edit-row">
            <span class="row-name">{row.core.name}</span>
            <span class="cell">
              <button class="row-button" onclick={() => press(row)}>
                {row.core.text ?? row.core.name}
              </button>
            </span>
          </div>
        {:else if row.core.widget === 'checkbox'}
          <label class="edit-row">
            <span class="row-name">{row.core.name}</span>
            <span class="cell">
              <input
                type="checkbox"
                checked={row.checked}
                onchange={(e) => {
                  row.checked = e.currentTarget.checked;
                  writeThrough(row);
                }}
              />
            </span>
          </label>
        {:else if row.core.widget === 'choice'}
          <label class="edit-row">
            <span class="row-name">{row.core.name}</span>
            <span class="cell">
              <select
                value={String(row.selected)}
                onchange={(e) => {
                  row.selected = e.currentTarget.selectedIndex;
                  writeThrough(row);
                }}
              >
                {#each row.core.choices ?? [] as choice, i}
                  <option value={String(i)}>{choice}</option>
                {/each}
              </select>
            </span>
          </label>
        {:else if row.core.widget === 'textarea'}
          <label class="edit-row">
            <span class="row-name">{row.core.name}</span>
            <span class="cell">
              <textarea
                rows="4"
                readonly={!hasTextSetter}
                value={row.text}
                oninput={(e) => {
                  row.text = e.currentTarget.value;
                }}
              ></textarea>
              {#if !hasTextSetter}
                <span class="edit-note">
                  {t('read-only: setEditValue() carries a number, so this back-end cannot write text back')}
                </span>
              {/if}
            </span>
          </label>
        {:else if row.core.text !== undefined}
          <label class="edit-row">
            <span class="row-name">{row.core.name}</span>
            <span class="cell">
              <input
                type="text"
                readonly={!hasTextSetter}
                value={row.text}
                oninput={(e) => {
                  row.text = e.currentTarget.value;
                }}
              />
            </span>
          </label>
        {:else}
          <label class="edit-row">
            <span class="row-name">{row.core.name}</span>
            <span class="cell">
              <input
                type="text"
                value={row.text}
                title={row.core.text}
                class:invalid={row.invalid}
                oninput={(e) => {
                  row.text = e.currentTarget.value;
                  row.invalid = parseUnits(row.text) === null;
                }}
              />
            </span>
          </label>
        {/if}
      {:else}
        <p class="empty">{t('This element has no editable values.')}</p>
      {/each}
    </div>
  {/snippet}
</Modal>

<style>
  .edit-rows {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .edit-row {
    display: grid;
    grid-template-columns: minmax(96px, 38%) 1fr;
    align-items: center;
    gap: 10px;
    font-size: 12px;
  }

  .row-name {
    color: var(--text-dim);
    overflow-wrap: anywhere;
  }

  .cell {
    display: flex;
    flex-direction: column;
    align-items: start;
    gap: 4px;
    min-width: 0;
  }

  .cell input[type='text'],
  .cell select,
  .cell textarea {
    width: 100%;
  }

  .cell textarea {
    font-family: var(--font-mono);
    font-size: 11.5px;
    resize: vertical;
  }

  input.invalid {
    border-color: var(--bad);
  }

  .row-button {
    align-self: start;
  }

  .edit-note {
    color: var(--text-faint);
    font-size: 11px;
  }

  .empty {
    margin: 0;
    color: var(--text-dim);
  }
</style>
