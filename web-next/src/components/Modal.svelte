<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The overlay every dialog shares: backdrop, title bar, Escape, and the focus
  hand-over. The buttons are described here rather than in the dialogs so the
  `dialog-button primary` marking and its look have one home.
-->
<script lang="ts">
  import type { Snippet } from 'svelte';

  let {
    title,
    onclose,
    children,
    actions = [],
  }: {
    title: string;
    onclose: () => void;
    children: Snippet;
    actions?: { label: string; primary?: boolean; action: () => void }[];
  } = $props();

  const titleId = $props.id();

  let overlay = $state<HTMLDivElement | null>(null);
  let box = $state<HTMLDivElement | null>(null);

  // Focusing the first control is also what lets the keydown below see the
  // event: it bubbles from there through the overlay.
  $effect(() => {
    const node = overlay;
    if (node === null) return;
    const previous = document.activeElement;
    if (!node.contains(document.activeElement)) {
      const first = node.querySelector<HTMLElement>('input, select, textarea, button');
      (first ?? box ?? node).focus();
    }
    return () => {
      if (previous instanceof HTMLElement) previous.focus();
    };
  });

  function keydown(e: KeyboardEvent): void {
    if (e.key !== 'Escape') return;
    // The app's own Escape (clear the selection) is not what the user meant here.
    e.stopPropagation();
    onclose();
  }

  function backdropDown(e: MouseEvent): void {
    if (e.target === e.currentTarget) onclose();
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="modal-overlay" bind:this={overlay} onmousedown={backdropDown} onkeydown={keydown}>
  <div
    class="modal"
    role="dialog"
    aria-modal="true"
    aria-labelledby={titleId}
    tabindex="-1"
    bind:this={box}
  >
    <h2 class="modal-title" id={titleId}>{title}</h2>
    <div class="modal-body">{@render children()}</div>
    {#if actions.length > 0}
      <div class="modal-buttons">
        {#each actions as item}
          <button class="dialog-button" class:primary={item.primary} onclick={item.action}>
            {item.label}
          </button>
        {/each}
      </div>
    {/if}
  </div>
</div>

<style>
  .modal-overlay {
    position: fixed;
    inset: 0;
    z-index: 40;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: rgb(4 8 12 / 62%);
  }

  .modal {
    display: flex;
    flex-direction: column;
    width: min(560px, 100%);
    /* Never taller than the viewport: the body scrolls instead. */
    max-height: 100%;
    background: var(--bg-elevated);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: 0 16px 40px rgb(0 0 0 / 55%);
  }

  .modal-title {
    flex: none;
    margin: 0;
    padding: 10px 14px;
    font-size: 13px;
    font-weight: 600;
    border-bottom: 1px solid var(--border);
  }

  .modal-body {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    padding: 12px 14px;
  }

  .modal-buttons {
    flex: none;
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 10px 14px;
    border-top: 1px solid var(--border);
  }

  .dialog-button {
    min-width: 76px;
    background: var(--bg-panel);
  }

  .dialog-button.primary {
    background: var(--accent-dim);
    border-color: var(--accent);
  }

  .dialog-button.primary:hover:not(:disabled) {
    color: var(--bg);
    background: var(--accent);
    border-color: var(--accent);
  }
</style>
