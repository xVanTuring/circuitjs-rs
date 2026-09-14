<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The shell: what is on screen, and the one place that turns a menu command or a key
  into a call on the session. Panels do not talk to each other — a command is
  dispatched here, so there is exactly one answer to "what does this menu item do".
-->
<script lang="ts">
  import CircuitCanvas from './components/CircuitCanvas.svelte';
  import EditDialog from './components/EditDialog.svelte';
  import Inspector from './components/Inspector.svelte';
  import MenuBar from './components/MenuBar.svelte';
  import MessageDialog from './components/MessageDialog.svelte';
  import StatusBar from './components/StatusBar.svelte';
  import TextDialog from './components/TextDialog.svelte';
  import TopBar from './components/TopBar.svelte';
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

  const keyCommands: KeyCommands = {
    exportAsText: () => exportAsText(),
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
        session.editable = command.enabled;
        session.message(command.enabled ? t('editing enabled') : t('editing disabled'));
        break;
      case 'scopes':
        // Arranging scopes needs core support the port does not have yet.
        session.message(`${t('Section not available:')} ${command.action}`);
        break;
      case 'load-circuit':
        void session.loadCircuitFile(command.file, command.label);
        break;
    }
  }

  function reload(): void {
    location.reload();
  }
</script>

<div class="app">
  {#if urlConfig.showMenu}
    <MenuBar {session} oncommand={dispatch} />
  {/if}

  <TopBar {session} />

  <div class="body">
    <CircuitCanvas
      {session}
      commands={keyCommands}
      onEditElement={(index) => (editingIndex = index)}
    />
    {#if urlConfig.showSidebar}
      <Inspector {session} />
    {/if}
  </div>

  <StatusBar {session} />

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
