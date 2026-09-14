<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).
-->
<script lang="ts">
  import type { Session } from '../lib/session.svelte';
  import { t } from '../lib/i18n.svelte';

  let { session }: { session: Session } = $props();
</script>

<footer class="statusbar">
  <span class="status-text" data-testid="status">{session.status}</span>
  <span class="attribution">
    {t('made with')}
    <a href="https://github.com/pfalstad/circuitjs1" target="_blank" rel="noreferrer">CircuitJS1</a>
    &mdash; {t('original project')} &copy; Paul Falstad and Iain Sharp, GPL-2.0-or-later
  </span>
</footer>

<style>
  .statusbar {
    display: flex;
    justify-content: space-between;
    gap: 16px;
    padding: 5px 12px;
    background: var(--bg-panel);
    border-top: 1px solid var(--border);
    color: var(--text-dim);
    font-size: 12px;
  }

  .status-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .attribution {
    flex: none;
    color: var(--text-faint);
  }

  a {
    color: var(--accent);
  }
</style>
