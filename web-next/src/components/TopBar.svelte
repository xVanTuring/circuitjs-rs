<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The always-visible controls: run/stop, reset, fit, the element palette, the command
  palette, and what the pointer is doing. Everything set once and forgotten lives in
  the inspector instead.
-->
<script lang="ts">
  import type { Session } from '../lib/session.svelte';
  import { lang, setLang, t } from '../lib/i18n.svelte';

  let {
    session,
    onpalette,
    oncommands,
    onshortcuts,
  }: {
    session: Session;
    onpalette: () => void;
    oncommands: () => void;
    onshortcuts: () => void;
  } = $props();

  const isMac = navigator.platform.toLowerCase().includes('mac');
  const modKey = isMac ? '⌘' : 'Ctrl';
</script>

<header class="topbar">
  <div class="brand">Circuit Simulator</div>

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
    <button class="toggle" onclick={onpalette}>{t('Elements')}</button>
  </div>

  <div class="spacer"></div>

  <button
    class="ghost"
    title={t('Language')}
    aria-label={t('Language')}
    onclick={() => setLang(lang() === 'zh' ? 'en' : 'zh')}
  >
    {lang() === 'zh' ? t('English') : t('中文')}
  </button>
  <div class="mode" title="pointer mode">{session.mouseMode}</div>
  <button class="ghost" onclick={oncommands} title={`${modKey}+K`}>{t('Commands')}</button>
  <button class="ghost" onclick={onshortcuts} title={t('Keyboard Shortcuts')}>?</button>
</header>

<style>
  .topbar {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 6px 12px;
    background: var(--bg-panel);
    border-bottom: 1px solid var(--border);
  }

  .brand {
    font-size: 12px;
    font-weight: 600;
    letter-spacing: 0.02em;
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

  .spacer {
    flex: 1;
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
</style>
