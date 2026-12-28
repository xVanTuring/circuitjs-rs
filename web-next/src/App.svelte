<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The shell: what is on screen, and the one place that turns a menu command or a key
  into a call on the session. Panels do not talk to each other — a command is
  dispatched here, so there is exactly one answer to "what does this menu item do".
-->
<script lang="ts">
  import ChartDock from './components/ChartDock.svelte';
  import CircuitBrowser from './components/CircuitBrowser.svelte';
  import CircuitCanvas, { type ContextPoint } from './components/CircuitCanvas.svelte';
  import CommandPalette from './components/CommandPalette.svelte';
  import ContextMenu from './components/ContextMenu.svelte';
  import EditDialog from './components/EditDialog.svelte';
  import ElementPalette from './components/ElementPalette.svelte';
  import Inspector from './components/Inspector.svelte';
  import MenuBar from './components/MenuBar.svelte';
  import MessageDialog from './components/MessageDialog.svelte';
  import ShortcutsSheet from './components/ShortcutsSheet.svelte';
  import ScopeSettings from './components/ScopeSettings.svelte';
  import StatusBar from './components/StatusBar.svelte';
  import TextDialog from './components/TextDialog.svelte';
  import { t } from './lib/i18n.svelte';
  import type { MenuCommand } from './lib/menu';
  import { urlConfig } from './lib/runtime';
  import type { KeyCommands, Session } from './lib/session.svelte';

  let { session }: { session: Session } = $props();

  interface TextRequest {
    title: string;
    value: string;
    /** Export and share: the text *is* the answer, so there is nothing to accept. */
    readonly: boolean;
    acceptLabel?: string;
    onaccept?: (text: string) => void;
  }

  let editingIndex = $state<number | null>(null);
  let notice = $state<{ title: string; body: string } | null>(null);
  let textRequest = $state<TextRequest | null>(null);
  let contextAt = $state<ContextPoint | null>(null);
  let paletteOpen = $state(false);
  let demosOpen = $state(false);
  let commandsOpen = $state(false);
  let shortcutsOpen = $state(false);
  let chartSettings = $state<number | null>(null);

  const keyCommands: KeyCommands = {
    exportAsText: () => exportAsText(),
    commandPalette: () => (commandsOpen = true),
  };

  function exportAsText(): void {
    textRequest = { title: t('Export As Text'), value: session.exportText(), readonly: true };
  }

  function exportAsLink(): void {
    textRequest = { title: t('Export As Link'), value: session.exportLink(), readonly: true };
  }

  function importFromText(): void {
    textRequest = {
      title: t('Import From Text'),
      value: '',
      readonly: false,
      acceptLabel: t('Import From Text'),
      onaccept: (value) => {
        if (value.trim().length === 0) {
          session.message(t('Clipboard is empty.'));
          return;
        }
        session.loadCircuitText(value, t('Uploaded Circuit'));
      },
    };
  }

  function dispatch(command: MenuCommand): void {
    switch (command.id) {
      case 'new-blank':
        session.newBlank();
        break;
      case 'open-file':
        session.openFile();
        break;
      case 'import-text':
        importFromText();
        break;
      case 'export-text':
        exportAsText();
        break;
      case 'export-link':
        exportAsLink();
        break;
      case 'undo':
        session.undo();
        break;
      case 'redo':
        session.redo();
        break;
      case 'cut':
        session.cut();
        break;
      case 'copy':
        session.copy();
        break;
      case 'paste':
        session.paste();
        break;
      case 'duplicate':
        session.duplicate();
        break;
      case 'select-all':
        session.selectAll();
        break;
      case 'delete-selection':
        session.deleteSelection();
        break;
      case 'zoom-fit':
        session.zoomToFit();
        break;
      case 'zoom-100':
        session.zoom100();
        break;
      case 'zoom-in':
        session.zoomBy(1.2);
        break;
      case 'zoom-out':
        session.zoomBy(1 / 1.2);
        break;
      case 'add':
        session.startAdd(command.className);
        break;
      case 'mode':
        session.setMouseMode(command.mode);
        break;
      case 'option': {
        // The menu ticks a toggle when the current value equals its "on" value:
        // 1 for a flag, 8 for the grid pitch (`grid_size` is 8 or 16, not a flag).
        const on = command.on ?? 1;
        const off = command.off ?? 0;
        const isOn = session.optionValue(command.candidates) === on;
        session.setOption(command.candidates, isOn ? off : on);
        break;
      }
      case 'edit-enabled':
        session.setEditable(command.enabled);
        session.message(command.enabled ? t('editing enabled') : t('editing disabled'));
        break;
      case 'scopes': {
        const sim = session.sim;
        if (sim === null) break;
        const count = sim.scopeCount();
        if (command.action === 'stack') {
          // One column: the scopes share a card and, through the dock, a timebase.
          for (let i = 0; i < count; i++) sim.setScopePosition(i, 0);
          session.message(`${t('Stack All')} (${count})`);
        } else if (command.action === 'unstack') {
          for (let i = 0; i < count; i++) sim.setScopePosition(i, i);
          session.message(`${t('Unstack All')} (${count})`);
        } else if (command.action === 'combine' && typeof sim.combineAllScopes === 'function') {
          const after = sim.combineAllScopes();
          session.message(`${t('Combine All')} (${after})`);
        } else if (command.action === 'separate' && typeof sim.separateAllScopes === 'function') {
          const after = sim.separateAllScopes();
          session.message(`${t('Separate All')} (${after})`);
        } else {
          session.message(`${t('Section not available:')} ${command.action}`);
        }
        break;
      }
      case 'load-circuit':
        void session.loadCircuitFile(command.file, command.label);
        break;
      case 'edit-element':
        contextAt = null;
        if (!session.editable) {
          session.message(t('editing is disabled'));
          break;
        }
        editingIndex = command.index;
        break;
      case 'element-command': {
        // Fold the element the menu was opened on into the selection first, then
        // run the ordinary command: that is the original's `willDelete` /
        // `copyOfSelectedElms` rule, and it needs no per-element command in the core.
        session.selectElement(command.index, true);
        if (command.action === 'delete') session.deleteSelection();
        else if (command.action === 'cut') session.cut();
        else if (command.action === 'copy') session.copy();
        else session.duplicate();
        break;
      }
      case 'add-at':
        session.addAt(command.className, command.x, command.y);
        break;
    }
  }

  function reload(): void {
    location.reload();
  }

  // `?` opens the cheat sheet. It is not a core key, so it is handled here rather
  // than in the session's table, which forwards everything it does not know to the
  // core as an element shortcut.
  $effect(() => {
    const onKey = (event: KeyboardEvent): void => {
      if (event.key !== '?' || event.ctrlKey || event.metaKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (target !== null && /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName)) return;
      event.preventDefault();
      shortcutsOpen = !shortcutsOpen;
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });
</script>

<div class="app">
  <MenuBar
    {session}
    showMenus={urlConfig.showMenu}
    oncommand={dispatch}
    onpalette={() => (paletteOpen = !paletteOpen)}
    ondemos={() => (demosOpen = !demosOpen)}
    oncommands={() => (commandsOpen = true)}
    onshortcuts={() => (shortcutsOpen = true)}
  />

  <div class="body">
    <ElementPalette
      {session}
      open={paletteOpen}
      onpick={(className) => session.startAdd(className)}
      onclose={() => (paletteOpen = false)}
    />
    <CircuitCanvas
      {session}
      commands={keyCommands}
      onEditElement={(index) => (editingIndex = index)}
      onContextMenu={(at) => (contextAt = at)}
    />
    {#if urlConfig.showSidebar}
      <Inspector {session} showInfoBox={urlConfig.showInfoBox} />
    {/if}
  </div>

  <StatusBar {session} />

  {#if urlConfig.showChartDock}
    <ChartDock {session} onsettings={(index) => (chartSettings = index)} />
  {/if}

  {#if chartSettings !== null}
    <ScopeSettings {session} index={chartSettings} onclose={() => (chartSettings = null)} />
  {/if}

  {#if contextAt !== null}
    <ContextMenu
      at={contextAt}
      oncommand={(command) => dispatch(command)}
      onclose={() => (contextAt = null)}
    />
  {/if}

  <CommandPalette
    {session}
    open={commandsOpen}
    oncommand={(command) => dispatch(command)}
    onclose={() => (commandsOpen = false)}
  />

  <CircuitBrowser {session} open={demosOpen} onclose={() => (demosOpen = false)} />

  <ShortcutsSheet open={shortcutsOpen} onclose={() => (shortcutsOpen = false)} />

  {#if editingIndex !== null}
    <EditDialog {session} index={editingIndex} onclose={() => (editingIndex = null)} />
  {/if}

  {#if textRequest !== null}
    <TextDialog
      title={textRequest.title}
      value={textRequest.value}
      readonly={textRequest.readonly}
      acceptLabel={textRequest.acceptLabel}
      onaccept={textRequest.onaccept}
      {session}
      onclose={() => (textRequest = null)}
    />
  {/if}

  {#if notice !== null}
    <MessageDialog title={notice.title} body={notice.body} onclose={() => (notice = null)} />
  {/if}

  {#if session.error !== ''}
    <div class="fatal" role="alert">
      <h2>{t('the simulator core crashed')}</h2>
      <pre>{session.error}</pre>
      <p>{'A Rust panic leaves the wasm instance unusable; the page has to be reloaded.'}</p>
      <button onclick={reload}>{t('Reset')}</button>
    </div>
  {/if}
</div>

<style>
  .app {
    display: flex;
    flex-direction: column;
    height: 100%;
  }

  .body {
    flex: 1;
    display: flex;
    min-height: 0;
  }

  .fatal {
    position: fixed;
    inset: 24px;
    z-index: 60;
    padding: 18px;
    overflow: auto;
    background: var(--bg-panel);
    border: 1px solid var(--bad);
    border-radius: var(--radius-lg);
  }

  .fatal h2 {
    margin-top: 0;
    color: var(--bad);
    font-size: 14px;
  }

  .fatal pre {
    font-family: var(--font-mono);
    font-size: 11.5px;
    white-space: pre-wrap;
    color: var(--text-dim);
  }
</style>
