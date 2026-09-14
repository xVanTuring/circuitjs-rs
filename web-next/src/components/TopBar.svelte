<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The always-visible controls: run/stop, reset, fit, and what the pointer is doing.
  Everything that is set once and forgotten lives in the inspector instead.
-->
<script lang="ts">
  import type { Session } from '../lib/session.svelte';
  import { t } from '../lib/i18n.svelte';

  let { session }: { session: Session } = $props();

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
  </div>

  <div class="spacer"></div>

  <div class="mode" title="pointer mode">{session.mouseMode}</div>
  <div class="hint">{modKey}+K commands</div>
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

  .hint {
    font-size: 11px;
    color: var(--text-faint);
  }
</style>
