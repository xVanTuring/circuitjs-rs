<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The text box behind import, export and share: the whole circuit travels through
  it as text, so there is nothing to parse here — the app decides what the text
  means.
-->
<script lang="ts">
  import type { Session } from '../lib/session.svelte';
  import { t } from '../lib/i18n.svelte';
  import Modal from './Modal.svelte';

  let {
    title,
    value,
    acceptLabel,
    readonly = false,
    onaccept,
    onclose,
    session,
  }: {
    title: string;
    value: string;
    acceptLabel?: string;
    /** Export and share: the text is the answer, so there is nothing to accept. */
    readonly?: boolean;
    onaccept?: (text: string) => void;
    onclose: () => void;
    /** Only used for the Download button; the text still travels as a prop. */
    session?: Session;
  } = $props();

  let box = $state<HTMLTextAreaElement | null>(null);

  $effect(() => {
    if (readonly) box?.select();
  });

  const text = (): string => box?.value ?? value;

  function accept(): void {
    const accepted = text();
    onclose();
    onaccept?.(accepted);
  }

  function copy(): void {
    box?.select();
    void navigator.clipboard?.writeText(text());
  }

  function download(): void {
    const name = `${session?.circuitName || 'circuit'}.txt`;
    if (session === undefined) {
      const url = URL.createObjectURL(new Blob([text()], { type: 'text/plain' }));
      const anchor = document.createElement('a');
      anchor.href = url;
      anchor.download = name;
      anchor.click();
      URL.revokeObjectURL(url);
      return;
    }
    session.download(name, text());
  }
</script>

<Modal
  {title}
  {onclose}
  actions={readonly
    ? [
        { label: t('Copy'), primary: true, action: copy },
        { label: t('Download'), action: download },
        { label: t('Close'), action: onclose },
      ]
    : [
        { label: acceptLabel ?? t('OK'), primary: true, action: accept },
        { label: t('Close'), action: onclose },
      ]}
>
  {#snippet children()}
    <textarea class="dialog-text" rows="16" {readonly} bind:this={box} value={value}></textarea>
  {/snippet}
</Modal>

<style>
  .dialog-text {
    display: block;
    width: 100%;
    min-height: 220px;
    font-family: var(--font-mono);
    font-size: 11.5px;
    white-space: pre;
    overflow-wrap: normal;
    resize: vertical;
  }
</style>
