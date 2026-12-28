<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The single top row: the menus from `lib/menu.ts`, rendered, with the
  interaction the original has (click to open, hover to switch, click away or
  Escape to close), plus the always-visible controls — run/stop, reset, fit,
  the element palette, language, command palette, shortcuts — that used to
  stand as a second bar of their own.

  It never calls the simulator. Choosing a row emits a `MenuCommand` and the App
  dispatches it, so there is one place that knows what a command means and the
  menu stays a view. The two exceptions are the Circuits list, which is a read-only
  fetch of `setuplist.txt` (330 entries, and one round trip through the App would
  only add a state variable to keep in step), and reading option values for ticks.
-->
<script lang="ts">
  import { LANGS, type Lang } from '../lib/i18n';
  import { lang, setLang, t } from '../lib/i18n.svelte';
  import { ICONS } from '../lib/icons';
  import type { Session } from '../lib/session.svelte';
  import {
    MENUS,
    circuitItems,
    type MenuCommand,
    type MenuId,
    type MenuItem,
    type MenuState,
  } from '../lib/menu';

  /** Language names are always shown in their own language: that is the point. */
  const LANG_NAMES: Record<Lang, string> = {
    en: 'English',
    zh: '中文',
    fr: 'Français',
    ru: 'Русский',
  };

  let {
    session,
    oncommand,
    onpalette,
    ondemos,
    oncommands,
    onshortcuts,
    showMenus = true,
  }: {
    session: Session;
    oncommand: (command: MenuCommand) => void;
    onpalette: () => void;
    ondemos: () => void;
    oncommands: () => void;
    onshortcuts: () => void;
    /** `?hideMenu=1` drops the menus; the controls stay. */
    showMenus?: boolean;
  } = $props();

  /** Mirrors `CircuitApp.ctrlName()`. */
  const modKey = navigator.platform.toLowerCase().includes('mac') ? 'Cmd' : 'Ctrl';
  /** The symbol form, for the command palette's tooltip. */
  const kbdMod = navigator.platform.toLowerCase().includes('mac') ? '⌘' : 'Ctrl';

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
      // The option values live in the wasm instance, so nothing is reactive about
      // reading them; the version counter is what says "ask again".
      void session.optionsVersion;
      return {
        value: session.optionValue(candidates),
        available: session.resolveOption(candidates) !== undefined,
      };
    },
  };

  /** One row, resolved. Only the open panel's rows exist. */
  interface Row {
    key: string;
    kind: MenuItem['kind'];
    label: string;
    /** Icon key for `ICONS`, on the rows that have one (the Draw menu's elements). */
    icon?: string;
    hint?: string;
    shortcut?: string;
    indent?: number;
    checkable: boolean;
    checked: boolean;
    enabled: boolean;
    title: string;
    indentPx: string | null;
  }

  let open = $state<MenuId | null>(null);
  /** Index into the open panel's rows, for the arrow keys; -1 when nothing is picked. */
  let focus = $state(-1);
  let root = $state<HTMLElement | null>(null);
  let titleEls = $state<(HTMLButtonElement | null)[]>([]);
  let itemEls = $state<(HTMLButtonElement | null)[]>([]);

  let circuits = $state<MenuItem[] | null>(null);
  let circuitsLoading = $state(false);
  let circuitsNote = $state('');

  const menu = $derived(MENUS.find((m) => m.id === open) ?? null);
  const items = $derived(
    menu === null ? [] : menu.dynamic === 'circuits' ? (circuits ?? []) : menu.items,
  );
  const rows: Row[] = $derived(items.map(rowOf));
  /** Only the panels that have symbols reserve a column for them. */
  const iconsInPanel = $derived(rows.some((row) => row.icon !== undefined));
  const loading = $derived(menu?.dynamic === 'circuits' && circuits === null && circuitsNote === '');

  function rowOf(item: MenuItem, index: number): Row {
    if (item.kind === 'separator') {
      return { key: `${index}:separator`, kind: 'separator', label: '', indentPx: null, checkable: false, checked: false, enabled: true, title: '' };
    }
    if (item.kind === 'header') {
      return { key: `${index}:header`, kind: 'header', label: item.label, indentPx: indentOf(item.indent), checkable: false, checked: false, enabled: true, title: '' };
    }
    // A row whose option this build does not implement would otherwise look
    // clickable and quietly do nothing.
    const missing = item.optionCandidates !== undefined && !menuState.option(item.optionCandidates).available;
    return {
      key: `${index}:${item.label}`,
      kind: 'action',
      label: item.label,
      icon: item.icon,
      hint: item.hint,
      shortcut: item.shortcut?.replace('Mod', modKey),
      indentPx: indentOf(item.indent),
      checkable: item.checked !== undefined,
      checked: item.checked?.(menuState) ?? false,
      enabled: !missing && (item.enabled?.(menuState) ?? true),
      title: missing ? t('unavailable in this build') : '',
    };
  }

  function indentOf(indent: number | undefined): string | null {
    return indent === undefined ? null : `${indent}px`;
  }

  function commandOf(item: MenuItem): MenuCommand | null {
    if (item.kind !== 'action') return null;
    return typeof item.command === 'function' ? item.command(menuState) : item.command;
  }

  // ------------------------------------------------------------------ opening

  function show(id: MenuId): void {
    open = id;
    focus = -1;
    itemEls = [];
  }

  function close(): void {
    open = null;
    focus = -1;
  }

  function toggle(id: MenuId): void {
    if (open === id) close();
    else show(id);
  }

  function run(command: MenuCommand | null): void {
    if (command === null) return;
    close();
    oncommand(command);
  }

  /** Hovering another title while a menu is open follows the pointer, as the original does. */
  function hover(id: MenuId): void {
    if (open !== null && open !== id) show(id);
  }

  // ----------------------------------------------------------------- keyboard

  function menuIndex(): number {
    return open === null ? -1 : MENUS.findIndex((m) => m.id === open);
  }

  function stepMenu(delta: 1 | -1): void {
    const at = open === null ? titleEls.findIndex((el) => el !== null && el === document.activeElement) : menuIndex();
    const from = at < 0 ? (delta > 0 ? -1 : 0) : at;
    const index = (from + delta + MENUS.length) % MENUS.length;
    if (open !== null) show(MENUS[index].id);
    titleEls[index]?.focus();
  }

  function moveFocus(delta: 1 | -1): void {
    const enabled = rows.flatMap((row, i) => (row.kind === 'action' && row.enabled ? [i] : []));
    if (enabled.length === 0) return;
    const at = enabled.indexOf(focus);
    const next =
      at < 0
        ? delta > 0
          ? enabled[0]
          : enabled[enabled.length - 1]
        : enabled[(at + delta + enabled.length) % enabled.length];
    focus = next;
    itemEls[next]?.focus();
  }

  function onKeyDown(e: KeyboardEvent): void {
    if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
      e.preventDefault();
      stepMenu(e.key === 'ArrowRight' ? 1 : -1);
      return;
    }
    if (open === null) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      moveFocus(e.key === 'ArrowDown' ? 1 : -1);
    }
  }

  /** Escape closes from anywhere, so the handler has to be on the window. */
  $effect(() => {
    if (open === null) return;
    const onPointerDown = (e: PointerEvent): void => {
      if (root !== null && e.target instanceof Node && root.contains(e.target)) return;
      close();
    };
    const onWindowKey = (e: KeyboardEvent): void => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      const at = menuIndex();
      close();
      titleEls[at]?.focus();
    };
    window.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('keydown', onWindowKey);
    return () => {
      window.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('keydown', onWindowKey);
    };
  });

  // ----------------------------------------------------------------- circuits

  /** The list is 330 entries; fetch it once, the first time the menu is opened. */
  async function ensureCircuits(): Promise<void> {
    if (circuits !== null || circuitsLoading) return;
    circuitsLoading = true;
    const entries = await session.loadSetupList();
    if (entries === null || entries.length === 0) {
      circuits = [];
      circuitsNote = t('setuplist.txt unavailable');
    } else {
      circuits = circuitItems(entries);
    }
    circuitsLoading = false;
  }

  $effect(() => {
    if (open === 'circuits') void ensureCircuits();
  });
</script>

<header class="topbar">
  <div class="brand">Circuit Simulator</div>

  {#if showMenus}
    <div class="menubar" role="menubar" tabindex="-1" bind:this={root} onkeydown={onKeyDown}>
  {#each MENUS as menu, i (menu.id)}
    <div class="menu">
      <button
        type="button"
        class="title"
        class:open={open === menu.id}
        role="menuitem"
        aria-haspopup="menu"
        aria-expanded={open === menu.id}
        bind:this={titleEls[i]}
        onclick={() => toggle(menu.id)}
        onmouseenter={() => hover(menu.id)}
      >{t(menu.label)}</button>

      {#if open === menu.id}
        <div class="panel" class:with-icons={iconsInPanel} role="menu" aria-label={t(menu.label)}>
          {#if menu.dynamic === 'circuits'}
            <button
              type="button"
              class="gallery-trigger"
              onclick={() => {
                close();
                ondemos();
              }}
            >
              {t('Browse Gallery (Grid & Previews)…')}
            </button>
          {/if}
          {#if loading}
            <div class="note" role="presentation">{t('Loading…')}</div>
          {:else if circuitsNote !== '' && menu.dynamic === 'circuits'}
            <div class="note" role="presentation">{circuitsNote}</div>
          {:else}
            {#each rows as row, j (row.key)}
              {#if row.kind === 'separator'}
                <div class="sep" role="separator"></div>
              {:else if row.kind === 'header'}
                <div class="row header" role="presentation" style:padding-left={row.indentPx}>
                  {t(row.label)}
                </div>
              {:else}
                <button
                  type="button"
                  class="row"
                  role={row.checkable ? 'menuitemcheckbox' : 'menuitem'}
                  aria-checked={row.checkable ? row.checked : undefined}
                  aria-disabled={!row.enabled}
                  disabled={!row.enabled}
                  title={row.title || undefined}
                  style:padding-left={row.indentPx}
                  bind:this={itemEls[j]}
                  onclick={() => run(commandOf(items[j]))}
                >
                  <span class="check">{row.checkable && row.checked ? '✓' : ''}</span>
                  <!-- The element's own symbol, the same one the palette shows. -->
                  <span class="icon">
                    {#if row.icon}
                      <svg
                        viewBox="0 0 24 24"
                        width="15"
                        height="15"
                        aria-hidden="true"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="1.5"
                        stroke-linecap="round"
                        stroke-linejoin="round"
                      >
                        <path d={ICONS[row.icon]} />
                      </svg>
                    {/if}
                  </span>
                  <span class="label">{t(row.label)}</span>
                  {#if row.hint}<span class="hint">{row.hint}</span>{/if}
                  {#if row.shortcut}<span class="shortcut">{row.shortcut}</span>{/if}
                </button>
              {/if}
            {/each}
          {/if}
        </div>
      {/if}
    </div>
  {/each}
    </div>
  {/if}

  <div class="spacer"></div>

  <div class="buttons">
    <button
      class="run"
      class:active={session.running}
      onclick={() => session.setRunning(!session.running)}
    >
      {session.running ? t('Stop') : t('RUN')}
    </button>
    <button onclick={() => session.reset()}>{t('Reset')}</button>
    <button onclick={() => session.zoomToFit()}>{t('Centre Circuit')}</button>
    <button onclick={onpalette}>{t('Elements')}</button>
    <button onclick={ondemos}>{t('Demos')}</button>
  </div>

  <select
    class="lang"
    title={t('Language')}
    aria-label={t('Language')}
    value={lang()}
    onchange={(e) => setLang(e.currentTarget.value as Lang)}
  >
    {#each LANGS as code}
      <option value={code}>{LANG_NAMES[code]}</option>
    {/each}
  </select>
  <div class="mode" title="pointer mode">{session.mouseMode}</div>
  <button class="ghost" onclick={oncommands} title={`${kbdMod}+K`}>{t('Commands')}</button>
  <button class="ghost" onclick={onshortcuts} title={t('Keyboard Shortcuts')}>?</button>
</header>

<style>
  /* The one bar: menus left, controls right. */
  .topbar {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 4px 12px;
    background: var(--bg-panel);
    border-bottom: 1px solid var(--border);
    user-select: none;
  }

  .brand {
    font-size: 12px;
    font-weight: 600;
    letter-spacing: 0.02em;
    white-space: nowrap;
  }

  .spacer {
    flex: 1;
  }

  .buttons {
    display: flex;
    gap: 6px;
  }

  .run {
    min-width: 62px;
  }

  .run.active {
    color: var(--ok);
    border-color: color-mix(in srgb, var(--ok) 45%, var(--border));
  }

  .mode {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-dim);
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 1px 8px;
  }

  .ghost {
    font-size: 11px;
    color: var(--text-dim);
    background: none;
    border-color: transparent;
  }

  .ghost:hover {
    color: var(--text);
    background: var(--bg-hover);
    border-color: var(--border);
  }

  .lang {
    font-size: 11px;
    color: var(--text-dim);
    background: none;
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 2px 4px;
  }

  .lang:hover {
    color: var(--text);
    background: var(--bg-hover);
  }
  .menubar {
    display: flex;
    align-items: stretch;
    user-select: none;
  }

  .menu {
    position: relative;
    display: flex;
  }

  .title {
    padding: 3px 9px;
    color: var(--text-dim);
    background: none;
    border: 0;
    border-radius: 4px;
    cursor: default;
  }

  .title:hover,
  .title.open {
    color: var(--text);
    background: var(--bg-hover);
  }

  .panel {
    position: absolute;
    top: 100%;
    left: 0;
    z-index: 40;
    min-width: 200px;
    /* The Draw and Circuits panels are far taller than the viewport. */
    max-height: calc(100vh - 48px);
    overflow-y: auto;
    padding: 4px;
    background: var(--bg-elevated);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    box-shadow: 0 10px 26px rgb(0 0 0 / 45%);
  }

  /* The last title sits far enough right that a 200px panel would leave the window. */
  .menu:last-child .panel {
    left: auto;
    right: 0;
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

  .row:hover:not(:disabled) {
    background: var(--bg-hover);
  }

  .row:disabled {
    color: var(--text-faint);
  }

  /* A fixed column so labels line up, but only in a panel that has symbols —
     the other menus keep their own width. */
  .icon {
    display: none;
  }

  .panel.with-icons .icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 18px;
    height: 15px;
    color: var(--text-dim);
  }

  .row:hover:not(:disabled) .icon {
    color: var(--text);
  }

  .check {
    flex: none;
    width: 1em;
    color: var(--accent);
  }

  .label {
    flex: 1;
    white-space: nowrap;
  }

  .hint {
    flex: none;
    font-size: 11px;
    color: var(--text-faint);
  }

  .shortcut {
    flex: none;
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-faint);
  }

  .header {
    padding-top: 6px;
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .sep {
    height: 1px;
    margin: 4px 6px;
    background: var(--border);
  }

  .note {
    padding: 4px 8px;
    color: var(--text-dim);
  }

  .gallery-trigger {
    position: sticky;
    top: 0;
    z-index: 1;
    display: block;
    width: 100%;
    padding: 6px 10px;
    margin-bottom: 4px;
    font-size: 11.5px;
    font-weight: 600;
    text-align: left;
    color: var(--accent);
    background: var(--bg-panel);
    border: 0;
    border-bottom: 1px solid var(--border);
    border-radius: 0;
  }

  .gallery-trigger:hover {
    background: var(--accent-dim);
    color: var(--text);
  }
</style>
