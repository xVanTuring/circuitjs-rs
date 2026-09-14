<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The cheat sheet: what this front-end binds, what the core binds, and what the
  pointer does.

  Two sources, and both are authoritative rather than remembered: the app's own
  keys are the list in `Session.onKeyDown`, and the single-letter element keys are
  `SHORTCUTS` in `crates/circuit-wasm/src/input.rs` — the table a test checks
  against every element the core can construct, so nothing here is a guess. The
  modifier-gesture precedence is that file's `mouse_down` (Alt, then Shift, then
  Ctrl/Cmd); the port does not have the original's Alt-Shift / Alt-Meta row and
  column drags, so they are not listed.

  Element names come from the Draw menu (`DRAW_MENU`), so a key here and the menu
  row that adds the same element always read the same.
-->
<script lang="ts">
  import { DRAW_MENU, isGroup } from '../lib/elements';
  import { t } from '../lib/i18n.svelte';

  let { open, onclose }: { open: boolean; onclose: () => void } = $props();

  /** Mirrors `MenuBar.svelte`: `Cmd` on macOS, `Ctrl` everywhere else. */
  const modKey = navigator.platform.toLowerCase().includes('mac') ? 'Cmd' : 'Ctrl';

  const uid = $props.id();
  const titleId = `${uid}-title`;

  interface Row {
    keys: string;
    /** English label, and the i18n key. */
    label: string;
  }

  interface Group {
    title: string;
    note?: string;
    rows: Row[];
  }

  /** Java class name → the Draw menu's label for it. */
  const elementLabels = new Map<string, string>();
  for (const node of DRAW_MENU) {
    if (isGroup(node)) {
      for (const entry of node.entries) elementLabels.set(entry.className, entry.label);
    } else {
      elementLabels.set(node.className, node.label);
    }
  }

  /** One element shortcut, named the way the Draw menu names it. */
  function element(key: string, className: string): Row {
    return { keys: key, label: elementLabels.get(className) ?? className };
  }

  const GROUPS: Group[] = [
    {
      title: 'Editing',
      rows: [
        { keys: `${modKey}+Z`, label: 'Undo' },
        { keys: `${modKey}+Y  ${modKey}+Shift+Z`, label: 'Redo' },
        { keys: `${modKey}+X`, label: 'Cut' },
        { keys: `${modKey}+C`, label: 'Copy' },
        { keys: `${modKey}+V`, label: 'Paste' },
        { keys: `${modKey}+D`, label: 'Duplicate' },
        { keys: `${modKey}+A`, label: 'Select All' },
        { keys: `${modKey}+S`, label: 'Export As Text…' },
        { keys: 'Delete  Backspace', label: 'Delete the selection' },
        { keys: 'Escape', label: 'Cancel placement, then clear the selection' },
      ],
    },
    {
      title: 'View',
      rows: [
        { keys: `${modKey}+K`, label: 'Command Palette' },
        { keys: '+  =', label: 'Zoom In' },
        { keys: '-  _', label: 'Zoom Out' },
        { keys: '0', label: 'Zoom 100%' },
        { keys: 'Space', label: 'Select mode (drag a box to select)' },
        { keys: '?', label: 'This sheet' },
      ],
    },
    {
      title: 'Pointer',
      note: 'Modifiers apply while the gesture lasts; the Draw ▸ Drag mode decides everything else.',
      rows: [
        { keys: 'Drag', label: 'Move or pan, depending on the Draw ▸ Drag mode' },
        { keys: 'Double-click', label: 'Edit the element (a switch flips on a single click)' },
        { keys: 'Wheel', label: 'Zoom about the pointer' },
        {
          keys: 'Wheel on R, C or L',
          label: 'Step that resistor, capacitor or inductor through the E12 values',
        },
        { keys: `${modKey}-drag`, label: 'Move one post (resize)' },
        { keys: 'Shift-drag', label: 'Select everything inside the box' },
        { keys: 'Alt-drag', label: 'Drag All: drag the whole circuit view' },
        { keys: `${modKey}-click`, label: 'Split a wire' },
      ],
    },
    {
      title: 'Wires and Labels',
      note: 'Press a key, then click in the circuit to place that element.',
      rows: [
        element('w', 'WireElm'),
        element('g', 'GroundElm'),
        element('t', 'TextElm'),
      ],
    },
    {
      title: 'Passive Components',
      rows: [
        element('r', 'ResistorElm'),
        element('c', 'CapacitorElm'),
        element('C', 'PolarCapacitorElm'),
        element('L', 'InductorElm'),
        element('T', 'TransformerElm'),
        element('X', 'CustomTransformerElm'),
      ],
    },
    {
      title: 'Semiconductors',
      rows: [
        element('d', 'DiodeElm'),
        element('z', 'ZenerElm'),
        element('l', 'LEDElm'),
      ],
    },
    {
      title: 'Switching',
      rows: [element('s', 'SwitchElm'), element('R', 'RelayElm')],
    },
    {
      title: 'Sources',
      rows: [element('V', 'RailElm')],
    },
    {
      title: 'Logic',
      rows: [
        element('1', 'InverterElm'),
        element('i', 'LogicInputElm'),
        element('o', 'LogicOutputElm'),
      ],
    },
    {
      title: 'Analog',
      rows: [element('a', 'OpAmpElm'), element('A', 'OpAmpSwapElm')],
    },
  ];

  let box = $state<HTMLDivElement | null>(null);

  // The sheet takes the focus while it is open, so Escape reaches it from
  // anywhere and closing hands the focus back to whatever had it before.
  $effect(() => {
    if (!open) return;
    const node = box;
    if (node === null) return;
    const previous = document.activeElement;
    node.focus();
    return () => {
      if (previous instanceof HTMLElement) previous.focus();
    };
  });

  /**
   * The sheet is modal, so it takes Escape on the window in the capture phase —
   * a click on the sheet's own text can leave the focus on the body, and the
   * canvas's window handler (registered first) would otherwise clear the
   * selection at the same time.
   */
  $effect(() => {
    if (!open) return;
    const handler = (e: KeyboardEvent): void => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopPropagation();
      onclose();
    };
    window.addEventListener('keydown', handler, true);
    return () => window.removeEventListener('keydown', handler, true);
  });

  function backdropDown(e: MouseEvent): void {
    if (e.target === e.currentTarget) onclose();
  }
</script>

{#if open}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="sheet-overlay" onmousedown={backdropDown}>
    <div class="sheet" role="dialog" aria-modal="true" aria-labelledby={titleId} tabindex="-1" bind:this={box}>
      <div class="sheet-head">
        <h2 id={titleId}>{t('Keyboard Shortcuts')}</h2>
        <button type="button" class="close" aria-label={t('Close')} onclick={onclose}>✕</button>
      </div>

      <div class="sheet-body">
        <div class="columns">
          {#each GROUPS as group (group.title)}
            <section class="group">
              <h3>{t(group.title)}</h3>
              {#if group.note !== undefined}
                <p class="note">{t(group.note)}</p>
              {/if}
              {#each group.rows as row (row.keys + row.label)}
                <div class="row">
                  <kbd class="keys">{row.keys}</kbd>
                  <span class="what">{t(row.label)}</span>
                </div>
              {/each}
            </section>
          {/each}
        </div>
      </div>
    </div>
  </div>
{/if}

<style>
  .sheet-overlay {
    position: fixed;
    inset: 0;
    z-index: 50;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: rgb(4 8 12 / 62%);
  }

  .sheet {
    display: flex;
    flex-direction: column;
    width: min(720px, 100%);
    /* Never taller than the viewport: the body scrolls instead. */
    max-height: 100%;
    background: var(--bg-elevated);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: 0 16px 40px rgb(0 0 0 / 55%);
  }

  .sheet-head {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 14px;
    border-bottom: 1px solid var(--border);
  }

  .sheet-head h2 {
    flex: 1;
    margin: 0;
    font-size: 13px;
    font-weight: 600;
  }

  .close {
    padding: 0 7px;
    line-height: 1.6;
    color: var(--text-dim);
    background: none;
    border-color: transparent;
  }

  .sheet-body {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    padding: 12px 14px 16px;
  }

  .columns {
    column-gap: 26px;
    column-count: 2;
  }

  /* One column when two would leave each too narrow to read. */
  @media (max-width: 620px) {
    .columns {
      column-count: 1;
    }
  }

  .group {
    /* Keep a heading and its rows in the same column. */
    break-inside: avoid;
    margin: 0 0 14px;
  }

  .group h3 {
    margin: 0 0 4px;
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .note {
    margin: 0 0 6px;
    font-size: 11px;
    color: var(--text-faint);
  }

  .row {
    display: grid;
    grid-template-columns: auto 1fr;
    align-items: baseline;
    gap: 4px 10px;
    padding: 1px 0;
  }

  .keys {
    font-family: var(--font-mono);
    font-size: 11px;
    white-space: nowrap;
    color: var(--text);
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 0 4px;
  }

  .what {
    font-size: 12px;
    color: var(--text-dim);
  }
</style>
