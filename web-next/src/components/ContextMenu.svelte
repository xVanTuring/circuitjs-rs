<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The right-click menu on the circuit canvas.

  The original's popup (`CirSim.doPopupMenu`) offers Edit / Cut / Copy / Delete /
  Duplicate / Swap Terminals / Split Wire / Sliders… plus its scope commands. Only
  the first five exist in the port: swapping terminals needs an editor-level rotate
  the core does not have, splitting a wire needs the point the user clicked (that is
  the core's ctrl-click), and creating scopes is not in the core at all. They are
  left out rather than offered as dead entries.

  What this front-end adds beyond the original is placing an element *here*: the
  point of a right-click is that it already says where.
-->
<script lang="ts">
  import { t } from '../lib/i18n.svelte';
  import type { MenuCommand } from '../lib/menu';
  import type { ContextPoint } from './CircuitCanvas.svelte';

  let {
    at,
    oncommand,
    onclose,
  }: {
    at: ContextPoint;
    oncommand: (command: MenuCommand, at: ContextPoint) => void;
    onclose: () => void;
  } = $props();

  interface Row {
    label?: string;
    command?: MenuCommand;
    shortcut?: string;
    separator?: boolean;
  }

  const mod = navigator.platform.toLowerCase().includes('mac') ? '⌘' : 'Ctrl+';

  /**
   * The rows for this click. Built per render rather than once: a second
   * right-click reuses this component, and the "add … here" entries carry the
   * coordinates of the click the menu is currently about.
   */
  function rowsFor(point: ContextPoint): Row[] {
    if (point.index >= 0) {
      const on = (action: 'cut' | 'copy' | 'duplicate' | 'delete'): MenuCommand => ({
        id: 'element-command',
        index: point.index,
        action,
      });
      return [
        { label: t('Edit…'), command: { id: 'edit-element', index: point.index }, shortcut: t('double-click') },
        { separator: true },
        { label: t('Cut'), command: on('cut'), shortcut: `${mod}X` },
        { label: t('Copy'), command: on('copy'), shortcut: `${mod}C` },
        { label: t('Duplicate'), command: on('duplicate'), shortcut: `${mod}D` },
        { label: t('Delete'), command: on('delete'), shortcut: t('Del') },
        { separator: true },
        { label: t('Add Probe Here'), command: { id: 'add-at', className: 'ProbeElm', x: point.x, y: point.y } },
      ];
    }
    return [
      { label: t('Paste'), command: { id: 'paste' }, shortcut: `${mod}V` },
      { label: t('Select All'), command: { id: 'select-all' }, shortcut: `${mod}A` },
      { separator: true },
      { label: t('Add Wire Here'), command: { id: 'add-at', className: 'WireElm', x: point.x, y: point.y } },
      { label: t('Add Resistor Here'), command: { id: 'add-at', className: 'ResistorElm', x: point.x, y: point.y } },
      { label: t('Add Probe Here'), command: { id: 'add-at', className: 'ProbeElm', x: point.x, y: point.y } },
      { separator: true },
      { label: t('Centre Circuit'), command: { id: 'zoom-fit' } },
      { label: t('Zoom 100%'), command: { id: 'zoom-100' } },
    ];
  }

  const rows = $derived(rowsFor(at));

  let box = $state<HTMLDivElement | null>(null);
  // Placed by the effect below, which also clamps it into the viewport.
  let left = $state(0);
  let top = $state(0);

  $effect(() => {
    // Focus the first row so Escape and Enter work without a click first.
    box?.querySelector('button')?.focus();
  });

  $effect(() => {
    const width = box?.offsetWidth ?? 220;
    const height = box?.offsetHeight ?? 240;
    left = Math.max(4, Math.min(at.clientX, window.innerWidth - width - 4));
    top = Math.max(4, Math.min(at.clientY, window.innerHeight - height - 4));
  });

  $effect(() => {
    const onDown = (event: MouseEvent): void => {
      if (box !== null && event.target instanceof Node && box.contains(event.target)) return;
      onclose();
    };
    const onKey = (event: KeyboardEvent): void => {
      if (event.key !== 'Escape') return;
      event.stopPropagation();
      onclose();
    };
    const dismiss = (): void => onclose();
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKey, true);
    window.addEventListener('resize', dismiss);
    window.addEventListener('wheel', dismiss, { passive: true });
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKey, true);
      window.removeEventListener('resize', dismiss);
      window.removeEventListener('wheel', dismiss);
    };
  });

  function run(row: Row): void {
    if (row.command === undefined) return;
    onclose();
    oncommand(row.command, at);
  }
</script>

<div class="context" bind:this={box} style:left="{left}px" style:top="{top}px" role="menu" aria-label={t('Edit…')}>
  {#each rows as row, i (row.separator === true ? `sep${i}` : row.label)}
    {#if row.separator === true}
      <div class="sep" role="separator"></div>
    {:else}
      <button
        type="button"
        class="row"
        role="menuitem"
        onclick={() => run(row)}
      >
        <span class="label">{row.label}</span>
        {#if row.shortcut}<span class="shortcut">{row.shortcut}</span>{/if}
      </button>
    {/if}
  {/each}
</div>

<style>
  .context {
    position: fixed;
    z-index: 40;
    min-width: 210px;
    padding: 4px;
    background: var(--bg-elevated);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    box-shadow: 0 10px 28px rgb(0 0 0 / 45%);
  }

  .row {
    display: flex;
    align-items: center;
    gap: 16px;
    width: 100%;
    padding: 5px 10px;
    background: none;
    border: 0;
    border-radius: var(--radius);
    text-align: left;
  }

  .row:hover,
  .row:focus-visible {
    background: var(--bg-hover);
  }

  .label {
    flex: 1;
  }

  .shortcut {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-faint);
  }

  .sep {
    height: 1px;
    margin: 4px 6px;
    background: var(--border);
  }
</style>
