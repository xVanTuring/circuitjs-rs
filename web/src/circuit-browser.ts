// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * Visual demo browser modal for the reference `web/` front-end:
 * supports Grid and List view modes, category filtering, search, and lazily
 * rendered circuit preview thumbnails via `previewRenderer`.
 */

import { t } from './i18n';
import { previewRenderer } from './preview';
import type { CircuitEntry } from './ui';

type ViewMode = 'grid' | 'list';
const VIEW_KEY = 'circuitjs-demo-view';
const FEATURED_GROUPS = ['Arduino', 'ESP32', 'Raspberry Pi Pico'];

interface DemoItem {
  file: string;
  label: string;
  topGroup: string;
  group: string;
}

export interface CircuitBrowserHost {
  loadSetupList(): Promise<CircuitEntry[] | null>;
  loadCircuitFile(file: string, label: string): Promise<void>;
  isWhiteBackground(): boolean;
}

export class CircuitBrowser {
  private overlay: HTMLElement | null = null;
  private items: DemoItem[] = [];
  private viewMode: ViewMode;
  private selectedGroup = '__all__';
  private query = '';
  private activeCancels: (() => void)[] = [];
  private observer: IntersectionObserver | null = null;

  constructor(private host: CircuitBrowserHost) {
    this.viewMode = this.loadViewMode();
  }

  private loadViewMode(): ViewMode {
    try {
      const saved = localStorage.getItem(VIEW_KEY);
      if (saved === 'list' || saved === 'grid') return saved;
    } catch {
      /* ignore */
    }
    return 'grid';
  }

  private saveViewMode(mode: ViewMode): void {
    this.viewMode = mode;
    try {
      localStorage.setItem(VIEW_KEY, mode);
    } catch {
      /* ignore */
    }
  }

  async open(): Promise<void> {
    this.close();
    const entries = await this.host.loadSetupList();
    this.items = entries ? this.parseEntries(entries) : [];

    const overlay = document.createElement('div');
    overlay.className = 'demo-browser-overlay';
    overlay.addEventListener('mousedown', (e) => {
      if (e.target === overlay) this.close();
    });

    const box = document.createElement('div');
    box.className = 'demo-browser';
    box.setAttribute('role', 'dialog');
    box.setAttribute('aria-modal', 'true');
    box.setAttribute('data-testid', 'demo-browser');

    const head = document.createElement('div');
    head.className = 'demo-browser-head';

    const titleWrap = document.createElement('div');
    titleWrap.className = 'demo-browser-title';
    const title = document.createElement('strong');
    title.textContent = t('Demo Gallery');
    const countBadge = document.createElement('span');
    countBadge.className = 'demo-browser-count';
    titleWrap.append(title, countBadge);

    const search = document.createElement('input');
    search.type = 'search';
    search.className = 'demo-browser-search';
    search.placeholder = t('Search demos…');
    search.value = this.query;

    const viewSwitch = document.createElement('div');
    viewSwitch.className = 'demo-view-switch';
    const gridBtn = this.makeModeBtn('grid', t('Grid'));
    const listBtn = this.makeModeBtn('list', t('List'));
    viewSwitch.append(gridBtn, listBtn);

    const closeBtn = document.createElement('button');
    closeBtn.type = 'button';
    closeBtn.className = 'demo-close-btn';
    closeBtn.textContent = '×';
    closeBtn.setAttribute('aria-label', t('Close'));
    closeBtn.addEventListener('click', () => this.close());

    head.append(titleWrap, search, viewSwitch, closeBtn);

    const body = document.createElement('div');
    body.className = 'demo-browser-body';

    const cats = document.createElement('div');
    cats.className = 'demo-cats';

    const results = document.createElement('div');
    results.className = 'demo-results';

    body.append(cats, results);
    box.append(head, body);
    overlay.appendChild(box);
    document.body.appendChild(overlay);
    this.overlay = overlay;

    const syncButtons = () => {
      gridBtn.classList.toggle('active', this.viewMode === 'grid');
      listBtn.classList.toggle('active', this.viewMode === 'list');
      gridBtn.setAttribute('aria-pressed', String(this.viewMode === 'grid'));
      listBtn.setAttribute('aria-pressed', String(this.viewMode === 'list'));
      results.setAttribute('data-view', this.viewMode);
    };

    const renderCats = () => {
      cats.textContent = '';
      for (const cat of this.categories()) {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = 'demo-cat';
        if (this.selectedGroup === cat.id) btn.classList.add('active');
        const nameSpan = document.createElement('span');
        nameSpan.className = 'demo-cat-name';
        nameSpan.textContent = t(cat.label);
        const cntSpan = document.createElement('span');
        cntSpan.className = 'demo-cat-count';
        cntSpan.textContent = String(cat.count);
        btn.append(nameSpan, cntSpan);
        btn.addEventListener('click', () => {
          this.selectedGroup = cat.id;
          renderCats();
          renderResults();
          results.scrollTop = 0;
        });
        cats.appendChild(btn);
      }
    };

    const renderResults = () => {
      this.cleanupObservers();
      results.textContent = '';
      syncButtons();

      const list = this.filtered();
      countBadge.textContent = String(list.length);
      if (list.length === 0) {
        const empty = document.createElement('div');
        empty.className = 'demo-empty';
        empty.textContent = t('No matching demos');
        results.appendChild(empty);
        return;
      }

      const white = this.host.isWhiteBackground();
      const container = document.createElement('div');
      container.className = this.viewMode === 'grid' ? 'demo-grid' : 'demo-list';
      const pendingTargets = new Map<Element, { file: string; box: HTMLElement; label: string }>();

      const attachThumb = (target: HTMLElement, boxEl: HTMLElement, item: DemoItem) => {
        const cached = previewRenderer.getCached(item.file, white);
        if (cached) {
          this.setPreviewImg(boxEl, cached, item.label);
          return;
        }
        pendingTargets.set(target, { file: item.file, box: boxEl, label: item.label });
      };

      for (const item of list) {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = this.viewMode === 'grid' ? 'demo-card' : 'demo-list-row';
        btn.setAttribute('data-file', item.file);

        const thumb = document.createElement('div');
        thumb.className = this.viewMode === 'grid' ? 'demo-thumb' : 'demo-mini-thumb';
        if (white) thumb.classList.add('light');
        const placeholder = document.createElement('div');
        placeholder.className = 'demo-skeleton';
        if (this.viewMode === 'grid') placeholder.textContent = t('Rendering preview…');
        thumb.appendChild(placeholder);

        if (this.viewMode === 'grid') {
          const meta = document.createElement('div');
          meta.className = 'demo-meta';
          const name = document.createElement('div');
          name.className = 'demo-name';
          name.textContent = t(item.label);
          const tag = document.createElement('div');
          tag.className = 'demo-tag';
          tag.textContent = t(item.group);
          meta.append(name, tag);
          btn.append(thumb, meta);
        } else {
          const main = document.createElement('div');
          main.className = 'demo-list-main';
          const name = document.createElement('div');
          name.className = 'demo-name';
          name.textContent = t(item.label);
          main.appendChild(name);
          const right = document.createElement('div');
          right.className = 'demo-list-right';
          const tag = document.createElement('span');
          tag.className = 'demo-tag';
          tag.textContent = t(item.group);
          const fileSpan = document.createElement('span');
          fileSpan.className = 'demo-file';
          fileSpan.textContent = item.file;
          right.append(tag, fileSpan);
          btn.append(thumb, main, right);
        }

        btn.addEventListener('click', () => {
          void this.host.loadCircuitFile(item.file, item.label);
          this.close();
        });
        container.appendChild(btn);
        attachThumb(btn, thumb, item);
      }

      results.appendChild(container);

      if (pendingTargets.size > 0) {
        if (typeof IntersectionObserver !== 'undefined') {
          this.observer = new IntersectionObserver(
            (entries) => {
              for (const entry of entries) {
                if (!entry.isIntersecting) continue;
                const info = pendingTargets.get(entry.target);
                if (!info) continue;
                pendingTargets.delete(entry.target);
                this.observer?.unobserve(entry.target);
                const cancel = previewRenderer.request(info.file, white, (url) => {
                  this.setPreviewImg(info.box, url, info.label);
                });
                this.activeCancels.push(cancel);
              }
            },
            { root: results, rootMargin: '160px' },
          );
          for (const el of pendingTargets.keys()) this.observer.observe(el);
        } else {
          for (const info of pendingTargets.values()) {
            const cancel = previewRenderer.request(info.file, white, (url) => {
              this.setPreviewImg(info.box, url, info.label);
            });
            this.activeCancels.push(cancel);
          }
        }
      }
    };

    gridBtn.addEventListener('click', () => {
      if (this.viewMode === 'grid') return;
      this.saveViewMode('grid');
      renderResults();
    });
    listBtn.addEventListener('click', () => {
      if (this.viewMode === 'list') return;
      this.saveViewMode('list');
      renderResults();
    });
    search.addEventListener('input', () => {
      this.query = search.value;
      renderResults();
    });

    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        this.close();
      }
    };
    overlay.addEventListener('keydown', onKey);

    renderCats();
    renderResults();
    search.focus();
  }

  close(): void {
    this.cleanupObservers();
    if (this.overlay) {
      this.overlay.remove();
      this.overlay = null;
    }
  }

  private cleanupObservers(): void {
    this.observer?.disconnect();
    this.observer = null;
    for (const cancel of this.activeCancels) cancel();
    this.activeCancels = [];
  }

  private setPreviewImg(box: HTMLElement, url: string, label: string): void {
    box.textContent = '';
    const img = document.createElement('img');
    img.src = url;
    img.alt = t(label);
    img.loading = 'lazy';
    box.appendChild(img);
  }

  private makeModeBtn(mode: ViewMode, label: string): HTMLButtonElement {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'demo-mode-btn';
    btn.setAttribute('data-mode', mode);
    btn.textContent = label;
    return btn;
  }

  private parseEntries(entries: CircuitEntry[]): DemoItem[] {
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
        out.push({ file: entry.file, label: entry.label, topGroup, group });
      }
    }
    return out;
  }

  private categories(): { id: string; label: string; count: number }[] {
    const counts = new Map<string, number>();
    const order: string[] = [];
    for (const item of this.items) {
      if (!counts.has(item.topGroup)) order.push(item.topGroup);
      counts.set(item.topGroup, (counts.get(item.topGroup) ?? 0) + 1);
    }
    const featured = FEATURED_GROUPS.filter((g) => counts.has(g));
    const rest = order.filter((g) => !FEATURED_GROUPS.includes(g));
    return [
      { id: '__all__', label: 'All', count: this.items.length },
      ...featured.map((g) => ({ id: g, label: g, count: counts.get(g) ?? 0 })),
      ...rest.map((g) => ({ id: g, label: g, count: counts.get(g) ?? 0 })),
    ];
  }

  private filtered(): DemoItem[] {
    const q = this.query.trim().toLowerCase();
    return this.items.filter((item) => {
      if (this.selectedGroup !== '__all__' && item.topGroup !== this.selectedGroup) return false;
      if (q === '') return true;
      return (
        item.label.toLowerCase().includes(q) ||
        t(item.label).toLowerCase().includes(q) ||
        item.file.toLowerCase().includes(q) ||
        item.group.toLowerCase().includes(q)
      );
    });
  }
}
