<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The element palette: the Draw menu's catalogue, searchable.

  The same catalogue as `lib/elements.ts`, because long-time users look for
  components where the Draw menu puts them; the filter is what the menu cannot do
  (a hundred rows, where the class names are the only way to tell four kinds of
  transistor apart). The drawer is stacked next to the canvas rather than floating
  over it, so the circuit stays visible while picking — a pick arms placement.

  It never calls the simulator: a pick emits the class name and the App decides
  what placement means. The one exception is the pointer mode in the footer, which
  is a plain read of `session.mouseMode`, so the user can see what a pick armed.
-->
<script lang="ts">
  import { tick } from 'svelte';
  import { DRAW_MENU, isGroup, type ElementEntry } from '../lib/elements';
  import { ICONS, iconFor } from '../lib/icons';
  import { t } from '../lib/i18n.svelte';
  import type { Session } from '../lib/session.svelte';

  let {
    session,
    open,
    onpick,
    onclose,
  }: {
    session: Session;
    open: boolean;
    onpick: (className: string) => void;
    onclose: () => void;
  } = $props();

  interface Row {
    key: string;
    /** Empty on a group heading: that row is a label, not a pick. */
    className: string;
    label: string;
    icon: string;
    group: boolean;
    /** Lower-cased label plus class name, folded once so typing is a scan. */
    haystack: string;
  }

  const searchId = $props.id();

  let query = $state('');
  let focus = $state(0);
  let searchEl = $state<HTMLInputElement | null>(null);
  let listEl = $state<HTMLDivElement | null>(null);

  function rowOf(entry: ElementEntry): Row {
    return {
      key: entry.className,
      className: entry.className,
      label: entry.label,
      icon: iconFor(entry.className),
      group: false,
      // The translated label is what the user reads, so it is what they type.
      haystack: `${t(entry.label)} ${entry.className}`.toLowerCase(),
    };
  }

  /** The whole catalogue with its group headings: what an empty query shows. */
  const catalogue: Row[] = $derived(
    DRAW_MENU.flatMap((node) =>
      isGroup(node)
        ? [
            {
              key: `group:${node.label}`,
              className: '',
              label: node.label,
              icon: 'misc',
              group: true,
              haystack: '',
            },
            ...node.entries.map(rowOf),
          ]
        : rowOf(node),
    ),
  );

  /** Matches carry no headings — a flat list is what a search result should read as. */
  const visible: Row[] = $derived.by(() => {
    const needle = query.trim().toLowerCase();
    if (needle === '') return catalogue;
    return catalogue.filter((row) => !row.group && row.haystack.includes(needle));
  });

  function pick(row: Row | undefined): void {
    if (row === undefined || row.group) return;
    onpick(row.className);
  }

  /**
   * Bring a row into view.
   *
   * Only the keyboard asks for this: scrolling on hover would fight the wheel,
   * since the row under a resting pointer changes as the list scrolls.
   */
  async function reveal(index: number): Promise<void> {
    await tick();
    listEl?.querySelector<HTMLElement>(`[data-i="${index}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  /** Up/Down walk the rows that can be picked, wrapping at both ends. */
  function move(delta: 1 | -1): void {
    const selectable = visible.flatMap((row, i) => (row.group ? [] : [i]));
    if (selectable.length === 0) return;
    const at = selectable.indexOf(focus);
    const next =
      at < 0
        ? delta > 0
          ? selectable[0]
          : selectable[selectable.length - 1]
        : selectable[(at + delta + selectable.length) % selectable.length];
    focus = next;
    void reveal(next);
  }

  function onKeyDown(e: KeyboardEvent): void {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      move(1);
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      move(-1);
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      onclose();
      return;
    }
    if (e.key !== 'Enter') return;
    // A focused row is a button and activates itself; everywhere else (the search
    // box, the list itself) Enter has to be turned into the pick — once.
    if (e.target instanceof HTMLButtonElement) return;
    e.preventDefault();
    pick(visible[focus]);
  }

  // A closed drawer keeps nothing: the query and the highlight would otherwise
  // come back the next time it opens.
  $effect(() => {
    if (open) return;
    query = '';
    focus = 0;
  });

  // The palette is keyboard-first, so the box that filters it takes the focus.
  $effect(() => {
    if (open) searchEl?.focus();
  });

  // The list changes under the highlight when the query (or the language) does,
  // so the highlight goes back to the first row that can be picked.
  $effect(() => {
    if (!open) return;
    const first = visible.findIndex((row) => !row.group);
    focus = first;
    void reveal(first);
  });
</script>

{#if open}
  <aside class="palette" aria-label={t('Elements')}>
    <div class="search">
      <label class="sr-only" for={searchId}>{t('Search elements')}</label>
      <input
        id={searchId}
        bind:this={searchEl}
        bind:value={query}
        type="search"
        autocomplete="off"
        spellcheck="false"
        placeholder={t('Search elements…')}
        onkeydown={onKeyDown}
      />
    </div>

    <div
      class="list"
      role="listbox"
      aria-label={t('Elements')}
      tabindex="-1"
      bind:this={listEl}
      onkeydown={onKeyDown}
    >
      {#each visible as row, i (row.key)}
        {#if row.group}
          <div class="group" role="presentation">{t(row.label)}</div>
        {:else}
          <button
            type="button"
            class="row"
            class:active={i === focus}
            role="option"
            aria-selected={i === focus}
            data-i={i}
            title={`${t(row.label)} — ${row.className}`}
            onclick={() => pick(row)}
            onmouseenter={() => (focus = i)}
          >
            <svg
              class="icon"
              viewBox="0 0 24 24"
              width="16"
              height="16"
              aria-hidden="true"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linecap="round"
              stroke-linejoin="round"
            >
              <path d={ICONS[row.icon]} />
            </svg>
            <span class="label">{t(row.label)}</span>
            <span class="class">{row.className}</span>
          </button>
        {/if}
      {:else}
        <div class="note" role="presentation">{t('No match')}</div>
      {/each}
    </div>

    <div class="foot">
      <span class="foot-label">{t('Mode')}</span>
      <span class="mode">{session.mouseMode}</span>
    </div>
  </aside>
{/if}

<style>
  .palette {
    flex: none;
    display: flex;
    flex-direction: column;
    width: 260px;
    /* Narrow windows: the canvas keeps the larger share of the row. */
    max-width: 30vw;
    min-height: 0;
    background: var(--bg-panel);
    border-right: 1px solid var(--border);
  }

  .search {
    flex: none;
    padding: 8px;
    border-bottom: 1px solid var(--border);
  }

  .search input {
    width: 100%;
  }

  .list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 4px;
  }

  .group {
    padding: 8px 8px 3px;
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 3px 8px;
    color: var(--text);
    background: none;
    border: 0;
    border-radius: 4px;
    text-align: left;
    cursor: default;
  }

  /* The row the keys act on. Hover is the pointer's own feedback and is the same
     token, so the two read alike whether the user is on the mouse or the keys. */
  .row:hover,
  .row.active {
    background: var(--bg-hover);
  }

  .icon {
    flex: none;
    color: var(--text-dim);
  }

  .row.active .icon {
    color: var(--accent);
  }

  .label {
    flex: 1;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  /* The class name takes what it needs and no more, so the label — the readable
     half — gets the rest. Both truncate at the longest labels ("Add
     Voltage-Controlled Voltage Source") because the drawer is 260px wide; the
     row's title has the full text, and search is the real way in. */
  .class {
    flex: none;
    max-width: 42%;
    overflow: hidden;
    font-family: var(--font-mono);
    font-size: 10px;
    color: var(--text-faint);
    text-overflow: ellipsis;
  }

  .note {
    padding: 6px 8px;
    color: var(--text-dim);
  }

  .foot {
    flex: none;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 5px 10px;
    border-top: 1px solid var(--border);
    font-size: 11px;
    color: var(--text-faint);
  }

  .mode {
    font-family: var(--font-mono);
    color: var(--text-dim);
  }

  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: -1px;
    padding: 0;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
