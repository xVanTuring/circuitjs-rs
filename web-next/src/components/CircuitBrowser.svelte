<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  Visual demo browser for bundled circuits: supports Grid and List view modes,
  category filtering, live search, and lazily rendered offscreen canvas
  thumbnails powered by `previewRenderer`.
-->
<script lang="ts">
  import { circuitDesc, t } from '../lib/i18n.svelte';
  import { previewRenderer } from '../lib/preview';
  import type { CircuitEntry, Session } from '../lib/session.svelte';

  type ViewMode = 'grid' | 'list';
  const VIEW_KEY = 'circuitjs-demo-view';
  const FEATURED_GROUPS = ['Arduino', 'ESP32', 'Raspberry Pi Pico'];

  interface DemoItem {
    id: string;
    file: string;
    label: string;
    topGroup: string;
    group: string;
  }

  let {
    session,
    open,
    onclose,
  }: {
    session: Session;
    open: boolean;
    onclose: () => void;
  } = $props();

  function initialView(): ViewMode {
    try {
      const saved = localStorage.getItem(VIEW_KEY);
      if (saved === 'list' || saved === 'grid') return saved;
    } catch {
      /* ignore storage failures */
    }
    return 'grid';
  }

  let viewMode = $state<ViewMode>(initialView());
  let query = $state('');
  let selectedGroup = $state<string>('__all__');
  let items = $state<DemoItem[]>([]);
  let loading = $state(false);
  let loaded = $state(false);
  let searchEl = $state<HTMLInputElement | null>(null);
  let scrollEl = $state<HTMLDivElement | null>(null);
  /** Version bump when a thumbnail finishes so reactive reads pick it up. */
  let previewTick = $state(0);

  function setView(mode: ViewMode): void {
    viewMode = mode;
    try {
      localStorage.setItem(VIEW_KEY, mode);
    } catch {
      /* ignore */
    }
  }

  function parseEntries(entries: CircuitEntry[]): DemoItem[] {
    const out: DemoItem[] = [];
    const stack: string[] = [];
    for (const entry of entries) {
      const depth = Math.max(1, Math.round(entry.depth ?? 1));
      if (entry.kind === 'menu' || !entry.file) {
        stack.length = depth - 1;
        stack[depth - 1] = entry.label;
      } else {
        const topGroup = stack[0] ?? 'Other';
        const group = stack[stack.length - 1] ?? topGroup;
        out.push({ id: `${out.length}:${entry.file}`, file: entry.file, label: entry.label, topGroup, group });
      }
    }
    return out;
  }

  $effect(() => {
    if (!open) return;
    if (!loaded && !loading) {
      loading = true;
      void session.loadSetupList().then((entries) => {
        items = entries ? parseEntries(entries) : [];
        loaded = true;
        loading = false;
      });
    }
    queueMicrotask(() => searchEl?.focus());
  });

  /** Top-level categories with counts; MCU groups pinned near the top. */
  const categories = $derived.by(() => {
    const counts = new Map<string, number>();
    const order: string[] = [];
    for (const item of items) {
      if (!counts.has(item.topGroup)) order.push(item.topGroup);
      counts.set(item.topGroup, (counts.get(item.topGroup) ?? 0) + 1);
    }
    const featured = FEATURED_GROUPS.filter((g) => counts.has(g));
    const rest = order.filter((g) => !FEATURED_GROUPS.includes(g));
    return [
      { id: '__all__', label: 'All', count: items.length },
      ...featured.map((g) => ({ id: g, label: g, count: counts.get(g) ?? 0 })),
      ...rest.map((g) => ({ id: g, label: g, count: counts.get(g) ?? 0 })),
    ];
  });

  const filtered = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return items.filter((item) => {
      if (selectedGroup !== '__all__' && item.topGroup !== selectedGroup) return false;
      if (q === '') return true;
      const localized = t(item.label).toLowerCase();
      const groupName = t(item.group).toLowerCase();
      const desc = circuitDesc(item.file).toLowerCase();
      return (
        item.label.toLowerCase().includes(q) ||
        localized.includes(q) ||
        item.file.toLowerCase().includes(q) ||
        groupName.includes(q) ||
        desc.includes(q)
      );
    });
  });

  function thumbUrl(file: string): string | undefined {
    void previewTick;
    return previewRenderer.getCached(file, session.whiteBackground);
  }

  /**
   * Svelte action: observes visibility inside the scroll container and
   * schedules an offscreen preview render when the card enters view.
   */
  function lazyPreview(node: HTMLElement, params: { file: string; white: boolean }) {
    let current = params;
    let cancel: (() => void) | null = null;
    let observer: IntersectionObserver | null = null;

    const trigger = () => {
      cancel?.();
      cancel = previewRenderer.request(current.file, current.white, () => {
        previewTick++;
      });
    };

    const startObserve = () => {
      observer?.disconnect();
      cancel?.();
      cancel = null;
      if (previewRenderer.getCached(current.file, current.white) !== undefined) {
        previewTick++;
        return;
      }
      if (typeof IntersectionObserver === 'undefined') {
        trigger();
        return;
      }
      observer = new IntersectionObserver(
        (entries) => {
          const visible = entries.some((e) => e.isIntersecting);
          if (visible) {
            trigger();
            observer?.disconnect();
            observer = null;
          }
        },
        { root: scrollEl, rootMargin: '160px' },
      );
      observer.observe(node);
    };

    startObserve();

    return {
      update(next: { file: string; white: boolean }) {
        if (next.file === current.file && next.white === current.white) return;
        current = next;
        startObserve();
      },
      destroy() {
        observer?.disconnect();
        cancel?.();
      },
    };
  }

  function pick(item: DemoItem): void {
    void session.loadCircuitFile(item.file, item.label);
    onclose();
  }

  function onKeyDown(e: KeyboardEvent): void {
    if (e.key === 'Escape') {
      e.stopPropagation();
      onclose();
    }
  }

  function onBackdrop(e: MouseEvent): void {
    if (e.target === e.currentTarget) onclose();
  }
</script>

{#if open}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="browser-overlay" onmousedown={onBackdrop} onkeydown={onKeyDown}>
    <div
      class="browser"
      role="dialog"
      aria-modal="true"
      aria-label={t('Demo Gallery')}
      data-testid="demo-browser"
    >
      <header class="browser-head">
        <div class="title-wrap">
          <h2>{t('Demo Gallery')}</h2>
          <span class="count">{filtered.length}</span>
        </div>

        <input
          type="search"
          class="search"
          placeholder={t('Search demos…')}
          bind:value={query}
          bind:this={searchEl}
        />

        <div class="view-switch" role="group" aria-label={t('View Mode')}>
          <button
            type="button"
            class="mode-btn"
            class:active={viewMode === 'grid'}
            aria-pressed={viewMode === 'grid'}
            data-mode="grid"
            title={t('Grid')}
            onclick={() => setView('grid')}
          >
            <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" fill="currentColor">
              <rect x="1" y="1" width="6" height="6" rx="1" />
              <rect x="9" y="1" width="6" height="6" rx="1" />
              <rect x="1" y="9" width="6" height="6" rx="1" />
              <rect x="9" y="9" width="6" height="6" rx="1" />
            </svg>
            <span>{t('Grid')}</span>
          </button>
          <button
            type="button"
            class="mode-btn"
            class:active={viewMode === 'list'}
            aria-pressed={viewMode === 'list'}
            data-mode="list"
            title={t('List')}
            onclick={() => setView('list')}
          >
            <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" fill="currentColor">
              <rect x="1" y="2" width="14" height="2.4" rx="1" />
              <rect x="1" y="6.8" width="14" height="2.4" rx="1" />
              <rect x="1" y="11.6" width="14" height="2.4" rx="1" />
            </svg>
            <span>{t('List')}</span>
          </button>
        </div>

        <button type="button" class="close-btn" aria-label={t('Close')} onclick={onclose}>×</button>
      </header>

      <div class="browser-body">
        <aside class="cats" aria-label={t('Categories')}>
          {#each categories as cat (cat.id)}
            <button
              type="button"
              class="cat"
              class:active={selectedGroup === cat.id}
              onclick={() => {
                selectedGroup = cat.id;
                if (scrollEl) scrollEl.scrollTop = 0;
              }}
            >
              <span class="cat-name">{t(cat.label)}</span>
              <span class="cat-count">{cat.count}</span>
            </button>
          {/each}
        </aside>

        <div class="results" bind:this={scrollEl} data-view={viewMode}>
          {#if loading}
            <div class="empty">{t('Loading…')}</div>
          {:else if filtered.length === 0}
            <div class="empty">{t('No matching demos')}</div>
          {:else if viewMode === 'grid'}
            <div class="grid">
              {#each filtered as item (item.id)}
                {@const url = thumbUrl(item.file)}
                {@const desc = circuitDesc(item.file)}
                <button
                  type="button"
                  class="card"
                  class:current={session.circuitFile === item.file}
                  data-file={item.file}
                  onclick={() => pick(item)}
                  use:lazyPreview={{ file: item.file, white: session.whiteBackground }}
                >
                  <div class="thumb" class:light={session.whiteBackground}>
                    {#if url}
                      <img src={url} alt={t(item.label)} loading="lazy" />
                    {:else}
                      <div class="skeleton"><span>{t('Rendering preview…')}</span></div>
                    {/if}
                  </div>
                  <div class="meta">
                    <div class="name">{t(item.label)}</div>
                    <div class="tag">{t(item.group)}</div>
                    {#if desc}
                      <div class="desc">{desc}</div>
                    {/if}
                  </div>
                </button>
              {/each}
            </div>
          {:else}
            <div class="list">
              {#each filtered as item (item.id)}
                {@const url = thumbUrl(item.file)}
                {@const desc = circuitDesc(item.file)}
                <button
                  type="button"
                  class="list-row"
                  class:current={session.circuitFile === item.file}
                  data-file={item.file}
                  onclick={() => pick(item)}
                  use:lazyPreview={{ file: item.file, white: session.whiteBackground }}
                >
                  <div class="mini-thumb" class:light={session.whiteBackground}>
                    {#if url}
                      <img src={url} alt={t(item.label)} loading="lazy" />
                    {:else}
                      <div class="skeleton"></div>
                    {/if}
                  </div>
                  <div class="list-main">
                    <div class="name">{t(item.label)}</div>
                    {#if desc}
                      <div class="desc single">{desc}</div>
                    {/if}
                  </div>
                  <div class="list-right">
                    <span class="tag">{t(item.group)}</span>
                    <span class="file">{item.file}</span>
                  </div>
                </button>
              {/each}
            </div>
          {/if}
        </div>
      </div>
    </div>
  </div>
{/if}

<style>
  .browser-overlay {
    position: fixed;
    inset: 0;
    z-index: 45;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 18px;
    background: rgb(4 8 12 / 68%);
  }

  .browser {
    display: flex;
    flex-direction: column;
    width: min(1080px, 95vw);
    height: min(760px, 90vh);
    background: var(--bg-elevated);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: 0 20px 48px rgb(0 0 0 / 60%);
    overflow: hidden;
  }

  .browser-head {
    flex: none;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 14px;
    background: var(--bg-panel);
    border-bottom: 1px solid var(--border);
  }

  .title-wrap {
    display: flex;
    align-items: center;
    gap: 8px;
    white-space: nowrap;
  }

  .title-wrap h2 {
    margin: 0;
    font-size: 13.5px;
    font-weight: 600;
  }

  .count {
    padding: 1px 6px;
    font-size: 11px;
    font-family: var(--font-mono);
    color: var(--text-dim);
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 999px;
  }

  .search {
    flex: 1 1 220px;
    min-width: 140px;
    padding: 5px 10px;
    font-size: 12px;
    color: var(--text);
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }

  .search:focus {
    outline: none;
    border-color: var(--accent);
  }

  .view-switch {
    display: inline-flex;
    padding: 2px;
    gap: 2px;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }

  .mode-btn {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 4px 8px;
    font-size: 11.5px;
    color: var(--text-dim);
    background: transparent;
    border: 1px solid transparent;
    border-radius: calc(var(--radius) - 1px);
  }

  .mode-btn:hover {
    color: var(--text);
  }

  .mode-btn.active {
    color: var(--text);
    background: var(--accent-dim);
    border-color: color-mix(in srgb, var(--accent) 55%, var(--border));
  }

  .close-btn {
    width: 28px;
    height: 28px;
    padding: 0;
    font-size: 18px;
    line-height: 1;
    color: var(--text-dim);
    background: transparent;
    border: 1px solid transparent;
  }

  .close-btn:hover {
    color: var(--text);
    border-color: var(--border);
  }

  .browser-body {
    flex: 1 1 auto;
    display: flex;
    min-height: 0;
  }

  .cats {
    flex: 0 0 196px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 8px;
    overflow-y: auto;
    background: var(--bg-panel);
    border-right: 1px solid var(--border);
  }

  .cat {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    width: 100%;
    padding: 5px 8px;
    font-size: 12px;
    text-align: left;
    color: var(--text-dim);
    background: transparent;
    border: 1px solid transparent;
    border-radius: var(--radius);
  }

  .cat:hover {
    color: var(--text);
    background: color-mix(in srgb, var(--bg-elevated) 70%, transparent);
  }

  .cat.active {
    color: var(--text);
    background: var(--accent-dim);
    border-color: color-mix(in srgb, var(--accent) 50%, var(--border));
  }

  .cat-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .cat-count {
    flex: none;
    font-size: 10.5px;
    font-family: var(--font-mono);
    opacity: 0.75;
  }

  .results {
    flex: 1 1 auto;
    min-width: 0;
    overflow-y: auto;
    padding: 12px;
    background: var(--bg);
  }

  .empty {
    padding: 40px 16px;
    text-align: center;
    font-size: 12.5px;
    color: var(--text-dim);
  }

  /* ---- Grid mode ---- */
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(215px, 1fr));
    gap: 12px;
  }

  .card {
    display: flex;
    flex-direction: column;
    padding: 0;
    text-align: left;
    color: var(--text);
    background: var(--bg-panel);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    overflow: hidden;
    transition: border-color 120ms ease, transform 120ms ease;
  }

  .card:hover {
    border-color: var(--accent);
    transform: translateY(-1px);
  }

  .card.current {
    border-color: var(--ok);
    box-shadow: 0 0 0 1px color-mix(in srgb, var(--ok) 45%, transparent);
  }

  .thumb {
    position: relative;
    width: 100%;
    aspect-ratio: 16 / 10;
    background: #000;
    border-bottom: 1px solid var(--border);
    overflow: hidden;
  }

  .thumb.light,
  .mini-thumb.light {
    background: #fff;
  }

  .thumb img,
  .mini-thumb img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: contain;
  }

  .skeleton {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    height: 100%;
    font-size: 10.5px;
    color: var(--text-dim);
    background: linear-gradient(
      110deg,
      rgb(255 255 255 / 3%) 25%,
      rgb(255 255 255 / 8%) 50%,
      rgb(255 255 255 / 3%) 75%
    );
  }

  .meta {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 8px 10px 10px;
  }

  .name {
    font-size: 12.5px;
    font-weight: 600;
    line-height: 1.3;
    color: var(--text);
  }

  .tag {
    display: inline-block;
    align-self: flex-start;
    padding: 1px 5px;
    font-size: 10.5px;
    color: var(--text-dim);
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 4px;
  }

  .desc {
    margin-top: 2px;
    font-size: 11px;
    line-height: 1.4;
    color: var(--text-dim);
    display: -webkit-box;
    line-clamp: 2;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }

  .desc.single {
    line-clamp: 1;
    -webkit-line-clamp: 1;
  }

  /* ---- List mode ---- */
  .list {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .list-row {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    padding: 6px 10px 6px 6px;
    text-align: left;
    color: var(--text);
    background: var(--bg-panel);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }

  .list-row:hover {
    border-color: var(--accent);
  }

  .list-row.current {
    border-color: var(--ok);
  }

  .mini-thumb {
    flex: 0 0 96px;
    height: 60px;
    background: #000;
    border: 1px solid var(--border);
    border-radius: 4px;
    overflow: hidden;
  }

  .list-main {
    flex: 1 1 auto;
    min-width: 0;
  }

  .list-right {
    flex: 0 0 auto;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 4px;
  }

  .file {
    font-size: 10.5px;
    font-family: var(--font-mono);
    color: var(--text-dim);
  }

  @media (max-width: 720px) {
    .cats {
      flex: 0 0 130px;
    }
    .list-right .file {
      display: none;
    }
  }
</style>
