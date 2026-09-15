<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  Cmd/Ctrl+K: every menu row, every example circuit and a few aliases in one
  searchable list.

  Like the menu bar it never calls the simulator: a chosen row becomes a
  `MenuCommand` and the App dispatches it, so there is still exactly one place
  that knows what a command means. The session is read, never driven — the
  Circuits list (`loadSetupList`) and the option values the menu table resolves
  its rows with.

  The menu tree is the palette's spine rather than a copy of it: rows come from
  `MENUS`, so a new element in the Draw menu appears here without changes.
-->
<script lang="ts">
  import { t } from '../lib/i18n.svelte';
  import { MENUS, type MenuCommand, type MenuState } from '../lib/menu';
  import type { CircuitEntry, Session } from '../lib/session.svelte';

  let {
    session,
    open,
    oncommand,
    onclose,
  }: {
    session: Session;
    open: boolean;
    oncommand: (command: MenuCommand) => void;
    onclose: () => void;
  } = $props();

  /** Mirrors `MenuBar.svelte`, so a shortcut reads the same in both lists. */
  const modKey = navigator.platform.toLowerCase().includes('mac') ? 'Cmd' : 'Ctrl';

  /**
   * How many rows are rendered. The list holds 330 circuits plus ~130 menu rows;
   * building every one of them on each keystroke is what would make typing stutter,
   * and nobody reads the 61st match.
   */
  const MAX_ROWS = 60;

  const uid = $props.id();
  const titleId = `${uid}-title`;
  const inputId = `${uid}-search`;
  const listId = `${uid}-list`;

  /** Live state, read through getters so the row model stays reactive. */
  const menuState: MenuState = {
    get editable() {
      return session.editable;
    },
    get canUndo() {
      return session.canUndo;
    },
    get canRedo() {
      return session.canRedo;
    },
    get mouseMode() {
      return session.mouseMode;
    },
    option(candidates) {
      // The values live in the wasm instance; the version counter is what says
      // "ask again".
      void session.optionsVersion;
      return {
        value: session.optionValue(candidates),
        available: session.resolveOption(candidates) !== undefined,
      };
    },
  };

  /** One runnable row. */
  interface Entry {
    key: string;
    /** English section name, shown dim; also an i18n key. */
    section: string;
    /** Already translated: the search is over what the user sees. */
    label: string;
    /** Lower-cased label, for ranking. */
    lower: string;
    /** Extra haystack (a circuit's file name) that ranks below the label. */
    extra: string;
    shortcut: string;
    command: MenuCommand;
    enabled: boolean;
  }

  interface CircuitItem {
    file: string;
    label: string;
    /** The submenu the entry lives in, for the origin hint. */
    section: string;
  }

  /**
   * Rows the menu bar has no home for.
   *
   * `MenuCommand` is a closed union and every member already has a menu row, so a
   * palette-only row can only be a second, more searchable name for one of them.
   * It still travels as a `MenuCommand` through `oncommand` like every other row.
   */
  const ALIASES: { label: string; command: MenuCommand }[] = [
    { label: 'Fit the circuit in the window', command: { id: 'zoom-fit' } },
    { label: 'Zoom to 100%', command: { id: 'zoom-100' } },
    { label: 'Zoom in one step', command: { id: 'zoom-in' } },
    { label: 'Zoom out one step', command: { id: 'zoom-out' } },
  ];
  const ALIAS_SECTION = 'Palette';

  /** The menus, flattened: every panel row except the dynamic Circuits panel's. */
  function menuEntries(): Entry[] {
    const out: Entry[] = [];
    for (const menu of MENUS) {
      if (menu.dynamic !== undefined) continue;
      for (const item of menu.items) {
        if (item.kind !== 'action') continue;
        // A row whose option this build does not report would otherwise look
        // runnable and quietly do nothing; it stays visible but dimmed.
        const missing =
          item.optionCandidates !== undefined && !menuState.option(item.optionCandidates).available;
        const label = t(item.label);
        out.push({
          key: `menu:${menu.id}:${item.label}`,
          section: menu.label,
          label,
          lower: label.toLowerCase(),
          extra: '',
          shortcut: item.shortcut?.replace('Mod', modKey) ?? '',
          command: typeof item.command === 'function' ? item.command(menuState) : item.command,
          enabled: !missing && (item.enabled?.(menuState) ?? true),
        });
      }
    }
    return out;
  }

  function aliasEntries(): Entry[] {
    return ALIASES.map((alias) => ({
      key: `alias:${alias.label}`,
      section: ALIAS_SECTION,
      label: alias.label,
      lower: alias.label.toLowerCase(),
      extra: '',
      shortcut: '',
      command: alias.command,
      enabled: true,
    }));
  }

  /**
   * `setuplist.txt` as rows, carrying the submenu each entry sits in.
   *
   * The list is flat with a depth per line, so the enclosing menu is whatever
   * label is still on the stack when the item is reached.
   */
  function toCircuits(list: readonly CircuitEntry[]): CircuitItem[] {
    const out: CircuitItem[] = [];
    const open: { depth: number; label: string }[] = [];
    for (const entry of list) {
      const depth = entry.depth ?? 0;
      if (entry.kind === 'menu') {
        while (open.length > 0 && open[open.length - 1].depth >= depth) open.pop();
        open.push({ depth, label: entry.label });
        continue;
      }
      if (entry.file === '') continue;
      out.push({
        file: entry.file,
        label: entry.label,
        section: open.length > 0 ? open[open.length - 1].label : 'Circuits',
      });
    }
    return out;
  }

  function circuitEntries(list: readonly CircuitItem[]): Entry[] {
    return list.map((item) => {
      // The search hits both languages: the translated label is what the row
      // shows, and the English original sits in `extra` along with the file.
      const label = t(item.label);
      return {
        key: `circuit:${item.file}`,
        section: item.section,
        label,
        lower: label.toLowerCase(),
        extra: `${item.file} ${item.label}`.toLowerCase(),
        shortcut: '',
        command: { id: 'load-circuit', file: item.file, label: item.label },
        enabled: true,
      };
    });
  }

  // ------------------------------------------------------------ the row model

  let circuits = $state<CircuitItem[] | null>(null);
  let loading = $state(false);

  const entries: Entry[] = $derived([
    ...menuEntries(),
    ...aliasEntries(),
    ...(circuits === null ? [] : circuitEntries(circuits)),
  ]);

  let query = $state('');
  const needle = $derived(query.trim().toLowerCase());

  /** Prefix beats infix beats "only the file name matched"; -1 is no match. */
  function rankOf(entry: Entry, q: string): number {
    if (entry.lower.startsWith(q)) return 0;
    if (entry.lower.includes(q)) return 1;
    if (entry.extra.includes(q)) return 2;
    return -1;
  }

  const matches: Entry[] = $derived.by(() => {
    if (needle === '') return entries;
    const scored: { entry: Entry; score: number }[] = [];
    for (const entry of entries) {
      const score = rankOf(entry, needle);
      if (score >= 0) scored.push({ entry, score });
    }
    // The sort is stable, so equally ranked rows keep their menu order.
    scored.sort((a, b) => a.score - b.score);
    return scored.map((item) => item.entry);
  });

  const rows: Entry[] = $derived(matches.slice(0, MAX_ROWS));
  const hidden = $derived(matches.length - rows.length);

  interface Match {
    before: string;
    hit: string;
    after: string;
  }

  /** The label split around the query, so the match can be marked without HTML. */
  function parts(entry: Entry): Match {
    const plain: Match = { before: entry.label, hit: '', after: '' };
    if (needle === '') return plain;
    // `toLowerCase` may not be length-preserving in every locale; the indices
    // below are only sound when it is.
    if (entry.lower.length !== entry.label.length) return plain;
    const at = entry.lower.indexOf(needle);
    if (at < 0) return plain;
    return {
      before: entry.label.slice(0, at),
      hit: entry.label.slice(at, at + needle.length),
      after: entry.label.slice(at + needle.length),
    };
  }

  // -------------------------------------------------------------- interaction

  let input = $state<HTMLInputElement | null>(null);
  let list = $state<HTMLDivElement | null>(null);
  let itemEls = $state<(HTMLButtonElement | null)[]>([]);
  let active = $state(-1);
  let wasOpen = false;

  function firstEnabled(): number {
    return rows.findIndex((entry) => entry.enabled);
  }

  function activeId(): string {
    return active >= 0 && active < rows.length ? `${uid}-opt-${active}` : '';
  }

  function pick(index: number): void {
    if (rows[index]?.enabled === true) active = index;
  }

  /** Up/Down walk the enabled rows and wrap around the ends of the list. */
  function move(delta: 1 | -1): void {
    const count = rows.length;
    if (count === 0) return;
    let index = active < 0 ? (delta > 0 ? -1 : 0) : active;
    for (let step = 0; step < count; step++) {
      index = (index + delta + count) % count;
      if (rows[index].enabled) {
        active = index;
        itemEls[index]?.scrollIntoView({ block: 'nearest' });
        return;
      }
    }
  }

  function run(index: number): void {
    const entry = rows[index];
    if (entry === undefined || !entry.enabled) return;
    oncommand(entry.command);
    onclose();
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      move(e.key === 'ArrowDown' ? 1 : -1);
      return;
    }
    if (e.key === 'Enter') {
      e.preventDefault();
      run(active);
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      onclose();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
      // The key that opened the palette is the key that closes it.
      e.preventDefault();
      onclose();
    }
  }

  /**
   * The palette is modal, so it takes the keys on the window in the capture
   * phase: the canvas registers its own window handler earlier, and Escape here
   * must not also clear the selection. Capture rather than a handler on the
   * overlay, because a click on a part of the palette that cannot hold focus
   * (the notes line) drops the focus to the body in some browsers.
   */
  $effect(() => {
    if (!open) return;
    const handler = (e: KeyboardEvent): void => {
      onKey(e);
      // Anything the palette did not claim must still reach the search field.
      if (e.defaultPrevented) e.stopPropagation();
    };
    window.addEventListener('keydown', handler, true);
    return () => window.removeEventListener('keydown', handler, true);
  });

  function backdropDown(e: MouseEvent): void {
    if (e.target === e.currentTarget) onclose();
  }

  function onQuery(e: Event & { currentTarget: HTMLInputElement }): void {
    query = e.currentTarget.value;
    active = firstEnabled();
    if (list !== null) list.scrollTop = 0;
  }

  // Opening starts over: an empty query and the highlight on the first row that
  // can actually run. `open` is the only dependency, so typing is never undone
  // by a state change underneath.
  $effect(() => {
    if (open === wasOpen) return;
    wasOpen = open;
    if (!open) return;
    query = '';
    active = firstEnabled();
  });

  $effect(() => {
    if (open && input !== null) input.focus();
  });

  // 330 entries, one fetch, the first time the palette is opened.
  let asked = false;
  $effect(() => {
    if (!open || asked) return;
    asked = true;
    void load();
  });

  async function load(): Promise<void> {
    loading = true;
    const loaded = await session.loadSetupList();
    circuits = loaded === null ? [] : toCircuits(loaded);
    loading = false;
  }
</script>

{#if open}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="palette-overlay" onmousedown={backdropDown}>
    <div class="palette" role="dialog" aria-modal="true" aria-labelledby={titleId}>
      <h2 class="sr-only" id={titleId}>{t('Command Palette')}</h2>

      <div class="field">
        <label class="sr-only" for={inputId}>{t('Search commands')}</label>
        <input
          id={inputId}
          bind:this={input}
          type="text"
          role="combobox"
          aria-expanded="true"
          aria-controls={listId}
          aria-activedescendant={activeId()}
          aria-autocomplete="list"
          autocomplete="off"
          spellcheck="false"
          placeholder={t('Type a command or a circuit name')}
          value={query}
          oninput={onQuery}
        />
      </div>

      <div class="list" id={listId} role="listbox" aria-label={t('Commands')} bind:this={list}>
        {#each rows as entry, i (entry.key)}
          {@const part = parts(entry)}
          <button
            type="button"
            class="row"
            class:active={i === active}
            class:off={!entry.enabled}
            role="option"
            id={`${uid}-opt-${i}`}
            aria-selected={i === active}
            aria-disabled={!entry.enabled}
            tabindex="-1"
            bind:this={itemEls[i]}
            onclick={() => run(i)}
            onmouseenter={() => pick(i)}
          >
            <span class="label">
              <span>{part.before}</span><mark class="hit">{part.hit}</mark><span>{part.after}</span>
            </span>
            <span class="origin">{t(entry.section)}</span>
            {#if entry.shortcut !== ''}<span class="shortcut">{entry.shortcut}</span>{/if}
          </button>
        {/each}
      </div>

      {#if loading || hidden > 0 || rows.length === 0}
        <div class="notes">
          {#if loading}
            <div>{t('Loading…')}</div>
          {/if}
          {#if hidden > 0}
            <div>{t('{0} more matches — keep typing to narrow them down', hidden)}</div>
          {/if}
          {#if rows.length === 0 && !loading}
            <div>{t('No matching command')}</div>
          {/if}
        </div>
      {/if}
    </div>
  </div>
{/if}

<style>
  .palette-overlay {
    position: fixed;
    inset: 0;
    z-index: 50;
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding: 10vh 16px 16px;
    background: rgb(4 8 12 / 62%);
  }

  .palette {
    display: flex;
    flex-direction: column;
    width: min(560px, 100%);
    /* Never taller than the viewport: the list scrolls instead. */
    max-height: 100%;
    background: var(--bg-elevated);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: 0 16px 40px rgb(0 0 0 / 55%);
  }

  .field {
    flex: none;
    padding: 10px 12px;
    border-bottom: 1px solid var(--border);
  }

  .field input {
    width: 100%;
  }

  .list {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    padding: 4px;
  }

  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 4px 8px;
    color: var(--text);
    background: none;
    border: 0;
    border-radius: 4px;
    text-align: left;
    cursor: default;
  }

  .row.active {
    background: var(--bg-hover);
  }

  .row.off {
    color: var(--text-faint);
  }

  .label {
    flex: 1;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  /* `mark`'s default highlighter yellow is not part of the theme. */
  .hit {
    color: var(--accent);
    background: none;
  }

  .origin {
    flex: none;
    font-size: 10.5px;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .shortcut {
    flex: none;
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-faint);
  }

  .notes {
    flex: none;
    padding: 5px 12px;
    font-size: 11px;
    color: var(--text-faint);
    border-top: 1px solid var(--border);
  }

  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: -1px;
    padding: 0;
    overflow: hidden;
    white-space: nowrap;
    border: 0;
    clip-path: inset(50%);
  }
</style>
