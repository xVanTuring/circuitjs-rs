// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * Live read-outs for every measuring element in the circuit (probes, test
 * points, ammeters, data recorders, stop triggers, logic inputs/outputs).
 *
 * Mirrors `web-next`'s `ProbePanel.svelte` over the same `measurementInfo` and
 * `dataRecorderText` core entry points. The panel sits in the sidebar and hides
 * itself when the circuit holds no measuring elements.
 */

import { t } from './i18n';
import type { SimLike } from './sim-api';

export interface MeasurementRow {
  name: string;
  value: number;
  unit: string;
  text?: string;
}

export interface Measurement {
  elm: number;
  kind: string;
  label: string;
  x: number;
  y: number;
  bbox: [number, number, number, number];
  rows: MeasurementRow[];
}

interface Entry {
  index: number;
  data: Measurement;
}

const RESCAN_EVERY = 30;

function parseMeasurement(json: string): Measurement | null {
  try {
    const parsed: unknown = JSON.parse(json);
    if (parsed === null || parsed === undefined) return null;
    const value = parsed as Measurement;
    return Array.isArray(value.rows) ? value : null;
  } catch {
    return null;
  }
}

function formatRow(row: MeasurementRow | undefined): string {
  if (!row) return '';
  if (row.text !== undefined) return row.text;
  return `${row.value.toPrecision(4)}${row.unit ? ' ' + row.unit : ''}`;
}

function recorderFileName(now: Date = new Date()): string {
  const pad = (n: number): string => String(n).padStart(2, '0');
  const stamp =
    `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}` +
    `-${pad(now.getHours())}${pad(now.getMinutes())}`;
  return `data-${stamp}.circuitjs.txt`;
}

function downloadText(filename: string, text: string): void {
  const blob = new Blob([text], { type: 'text/plain;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  URL.revokeObjectURL(url);
}

interface RenderedRow {
  li: HTMLLIElement;
  labelEl: HTMLSpanElement;
  valueEl: HTMLSpanElement;
  detailsEl: HTMLDListElement;
  downloadBtn: HTMLButtonElement | null;
}

export class MeasurementPanel {
  readonly element: HTMLElement | null;
  private readonly list: HTMLUListElement | null;
  private readonly sim: SimLike;
  private readonly onMessage?: (text: string) => void;
  private entries: Entry[] = [];
  private rendered = new Map<number, RenderedRow>();
  private frame = 0;
  private lastCount = -1;
  private dirty = true;

  constructor(sim: SimLike, onMessage?: (text: string) => void) {
    this.sim = sim;
    this.onMessage = onMessage;
    if (typeof sim.measurementInfo !== 'function') {
      this.element = null;
      this.list = null;
      return;
    }
    const root = document.createElement('section');
    root.className = 'probes-panel';
    root.hidden = true;

    const heading = document.createElement('div');
    heading.className = 'side-label top-space probes-heading';
    heading.textContent = t('Measurements');

    const list = document.createElement('ul');
    list.className = 'probes-list';

    root.append(heading, list);
    this.element = root;
    this.list = list;
  }

  /** Force a full element rescan on the next `refresh()`. */
  invalidate(): void {
    this.dirty = true;
  }

  /** Refresh live readings; call once per frame after the solver step. */
  refresh(): void {
    if (!this.element || !this.list || typeof this.sim.measurementInfo !== 'function') return;
    this.frame++;
    const count = this.sim.elementCount();
    if (this.dirty || this.frame % RESCAN_EVERY === 0 || count !== this.lastCount) {
      this.rescan(count);
    } else if (this.entries.length > 0) {
      this.refreshKnown();
    }
    this.render();
  }

  private read(index: number): Measurement | null {
    const fn = this.sim.measurementInfo;
    if (typeof fn !== 'function') return null;
    return parseMeasurement(fn.call(this.sim, index));
  }

  private rescan(count: number): void {
    const found: Entry[] = [];
    for (let i = 0; i < count; i++) {
      const data = this.read(i);
      if (data !== null) found.push({ index: i, data });
    }
    this.entries = found;
    this.lastCount = count;
    this.dirty = false;
  }

  private refreshKnown(): void {
    const next: Entry[] = [];
    for (const entry of this.entries) {
      const data = this.read(entry.index);
      if (data !== null) next.push({ index: entry.index, data });
    }
    if (next.length !== this.entries.length) {
      this.rescan(this.sim.elementCount());
    } else {
      this.entries = next;
    }
  }

  private render(): void {
    if (!this.element || !this.list) return;
    this.element.hidden = this.entries.length === 0;
    if (this.entries.length === 0) {
      if (this.rendered.size > 0) {
        this.list.textContent = '';
        this.rendered.clear();
      }
      return;
    }

    const activeIndices = new Set(this.entries.map((e) => e.index));
    for (const [idx, row] of this.rendered.entries()) {
      if (!activeIndices.has(idx)) {
        row.li.remove();
        this.rendered.delete(idx);
      }
    }

    for (const entry of this.entries) {
      let row = this.rendered.get(entry.index);
      if (!row) {
        row = this.buildRow(entry);
        this.rendered.set(entry.index, row);
        this.list.appendChild(row.li);
      }
      const head = entry.data.rows[0];
      row.labelEl.textContent = entry.data.label || entry.data.kind;
      row.valueEl.textContent = formatRow(head);

      const extras = entry.data.rows.slice(1);
      if (extras.length === 0) {
        row.detailsEl.hidden = true;
      } else {
        row.detailsEl.hidden = false;
        row.detailsEl.textContent = '';
        for (const line of extras) {
          const dt = document.createElement('dt');
          dt.textContent = line.name;
          const dd = document.createElement('dd');
          dd.textContent = formatRow(line);
          row.detailsEl.append(dt, dd);
        }
      }
    }
  }

  private buildRow(entry: Entry): RenderedRow {
    const li = document.createElement('li');
    li.className = 'probe-item';
    li.dataset.elm = String(entry.index);

    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'probe-entry';
    btn.title = t('Select this element');
    btn.addEventListener('click', () => {
      this.sim.selectElement?.(entry.index, false);
      const current = this.entries.find((e) => e.index === entry.index);
      const label = current?.data.label || current?.data.kind || `#${entry.index}`;
      this.onMessage?.(`${label} #${entry.index}`);
    });

    const labelEl = document.createElement('span');
    labelEl.className = 'probe-label';
    const valueEl = document.createElement('span');
    valueEl.className = 'probe-value';
    valueEl.dataset.testid = 'probe-value';
    btn.append(labelEl, valueEl);

    const detailsEl = document.createElement('dl');
    detailsEl.className = 'probe-details';
    detailsEl.hidden = true;

    li.append(btn, detailsEl);

    let downloadBtn: HTMLButtonElement | null = null;
    if (entry.data.kind === 'DataRecorder' && typeof this.sim.dataRecorderText === 'function') {
      downloadBtn = document.createElement('button');
      downloadBtn.type = 'button';
      downloadBtn.className = 'probe-export';
      downloadBtn.textContent = t('Download');
      downloadBtn.addEventListener('click', () => {
        const text = this.sim.dataRecorderText?.(entry.index) ?? '';
        if (text.length === 0) {
          this.onMessage?.(t('No Data Yet'));
          return;
        }
        downloadText(recorderFileName(), text);
      });
      li.appendChild(downloadBtn);
    }

    return { li, labelEl, valueEl, detailsEl, downloadBtn };
  }
}
