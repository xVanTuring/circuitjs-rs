<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  A message the app has to say out loud — a file it could not open, a core that
  stopped — as opposed to the status line, which says the routine things.
-->
<script lang="ts">
  import { t } from '../lib/i18n.svelte';
  import Modal from './Modal.svelte';

  let { title, body, onclose }: { title: string; body: string; onclose: () => void } = $props();
</script>

<Modal {title} {onclose} actions={[{ label: t('OK'), primary: true, action: onclose }]}>
  {#snippet children()}
    <p class="message-body">{body}</p>
  {/snippet}
</Modal>

<style>
  .message-body {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
</style>
