// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * Dialogs.
 *
 * `showEditDialog` is the interesting one: it is generated from the core's
 * `editRows(i)` JSON, exactly as the original built its `EditDialog` from
 * `CircuitElm.getEditInfo`. Adding an editable property to an element in Rust
 * therefore needs no work here at all.
 *
 * The other dialogs are plain text in/out (import, export, share link).
 */

import { t } from './i18n';
import type { SimLike } from './sim-api';
import { fmt, parseUnits } from './units';

/** One row of `editRows(i)`, as documented by the frozen API. */
export interface EditRow {
  name: string;
  value: number;
  widget: 'text' | 'checkbox' | 'choice' | 'button' | 'textarea';
  choices?: string[];
  selected?: number;
  text?: string;
  dimensionless?: boolean;
  /** Present on checkbox rows by the wasm binding; `value` carries the flag. */
  checked?: boolean;
  /** Extra hint shown beside the input, e.g. "5 V". */
  hint?: string;
}

/**
 * Optional extras the frozen API does not (yet) have.
 *
 * `setEditValue` carries a number, so a `textarea` row — the text of a
 * `TextElm`, or a custom-logic program — cannot be written back through it.
 * If the wasm module grows a string setter we use it; otherwise the dialog
 * says so instead of silently doing nothing.
 */
interface SimWithTextSetter extends SimLike {
  setEditText?: (i: number, row: number, text: string) => boolean;
}

function parseRows(sim: SimLike, index: number): EditRow[] {
  try {
    const parsed: unknown = JSON.parse(sim.editRows(index));
    return Array.isArray(parsed) ? (parsed as EditRow[]) : [];
  } catch {
    return [];
  }
}

function modal(title: string, body: HTMLElement, buttons: HTMLElement[]): HTMLElement {
  const overlay = document.createElement('div');
  overlay.className = 'modal-overlay';
  const box = document.createElement('div');
  box.className = 'modal';
  const head = document.createElement('div');
  head.className = 'modal-title';
  head.textContent = title;
  const foot = document.createElement('div');
  foot.className = 'modal-buttons';
  for (const b of buttons) foot.appendChild(b);
  box.append(head, body, foot);
  overlay.appendChild(box);
  document.body.appendChild(overlay);
  overlay.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') close();
  });
  const close = (): void => overlay.remove();
  overlay.addEventListener('mousedown', (e) => {
    if (e.target === overlay) close();
  });
  (overlay as HTMLElement & { closeDialog?: () => void }).closeDialog = close;
  return overlay;
}

function button(label: string, className: string, onClick: () => void): HTMLButtonElement {
  const b = document.createElement('button');
  b.textContent = label;
  b.className = className;
  b.addEventListener('click', onClick);
  return b;
}

function closeOf(el: HTMLElement): () => void {
  return (el as HTMLElement & { closeDialog?: () => void }).closeDialog ?? (() => el.remove());
}

/**
 * The generic element editor.
 *
 * Rows are read fresh from the core every time the dialog opens, and again
 * after an apply when the core asks for it (`new_dialog`, e.g. when a model
 * picker changes which fields exist).
 */
export function showEditDialog(sim: SimLike, index: number, onChanged?: () => void): void {
  if (index < 0 || index >= sim.elementCount()) return;
  const info = safeParse(sim.elementInfo(index));
  const name = (info?.name as string | undefined) ?? `#${index}`;

  interface Entry {
    row: EditRow;
    index: number;
    isText?: boolean;
    read: () => number | string | null;
    mark?: (bad: boolean) => void;
  }

  const body = document.createElement('div');
  body.className = 'edit-rows';
  let entries: Entry[] = [];
  let overlay: HTMLElement;
  const close = (): void => closeOf(overlay)();

  // Rebuilt in place after an apply, for rows the core flags as `new_dialog`
  // (a model picker changes which fields exist).
  const renderRows = (): void => {
    body.textContent = '';
    entries = [];
    const rows = parseRows(sim, index);
    rows.forEach((row, rowIndex) => {
      const line = document.createElement('div');
      line.className = 'edit-row';
      const label = document.createElement('label');
      label.textContent = row.name;
      line.appendChild(label);
      const cell = document.createElement('div');
      cell.className = 'edit-cell';

      switch (row.widget) {
        case 'checkbox': {
          const cb = document.createElement('input');
          cb.type = 'checkbox';
          cb.checked = row.checked ?? row.value !== 0;
          cell.appendChild(cb);
          entries.push({ row, index: rowIndex, read: () => (cb.checked ? 1 : 0) });
          break;
        }
        case 'choice': {
          const sel = document.createElement('select');
          (row.choices ?? []).forEach((choice, i) => {
            const opt = document.createElement('option');
            opt.value = String(i);
            opt.textContent = choice;
            sel.appendChild(opt);
          });
          sel.selectedIndex = row.selected ?? Math.max(0, Math.round(row.value));
          cell.appendChild(sel);
          entries.push({ row, index: rowIndex, read: () => sel.selectedIndex });
          break;
        }
        case 'button': {
          // A button row acts immediately, as the original's EditDialog did.
          cell.appendChild(
            button(row.text ?? row.name, 'dialog-button', () => {
              sim.setEditValue(index, rowIndex, 0);
              onChanged?.();
              renderRows();
            }),
          );
          break;
        }
        case 'textarea': {
          const ta = document.createElement('textarea');
          ta.rows = 4;
          ta.value = row.text ?? '';
          if (!hasTextSetter(sim)) {
            ta.readOnly = true;
          }
          cell.appendChild(ta);
          entries.push({ row, index: rowIndex, isText: true, read: () => ta.value });
          if (!hasTextSetter(sim)) {
            const note = document.createElement('div');
            note.className = 'edit-note';
            note.textContent = t(
              'read-only: setEditValue() carries a number, so this back-end cannot write text back',
            );
            cell.appendChild(note);
          }
          break;
        }
        default: {
          const input = document.createElement('input');
          input.type = 'text';
          if (row.text !== undefined) {
            input.value = row.text;
            if (!hasTextSetter(sim)) input.readOnly = true;
            cell.appendChild(input);
            entries.push({ row, index: rowIndex, isText: true, read: () => input.value });
          } else {
            input.value = fmt(row.value, 6);
            const bad = (isBad: boolean): void => {
              input.classList.toggle('invalid', isBad);
            };
            input.addEventListener('input', () => bad(parseUnits(input.value) === null));
            cell.appendChild(input);
            entries.push({ row, index: rowIndex, read: () => parseUnits(input.value), mark: bad });
          }
          break;
        }
      }
      line.appendChild(cell);
      body.appendChild(line);
    });

    if (rows.length === 0) {
      const p = document.createElement('p');
      p.textContent = t('This element has no editable values.');
      body.appendChild(p);
    }
  };

  const apply = (andClose: boolean): void => {
    let anyBad = false;
    for (const entry of entries) {
      const value = entry.read();
      if (value === null) {
        entry.mark?.(true);
        anyBad = true;
        continue;
      }
      if (entry.isText) {
        const setter = (sim as SimWithTextSetter).setEditText;
        if (typeof setter === 'function') setter.call(sim, index, entry.index, String(value));
        continue;
      }
      sim.setEditValue(index, entry.index, Number(value));
    }
    onChanged?.();
    renderRows();
    if (andClose && !anyBad) close();
  };

  overlay = modal(t('Element Editor') + ': ' + name, body, [
    button(t('Apply'), 'dialog-button', () => apply(false)),
    button(t('OK'), 'dialog-button primary', () => apply(true)),
    button(t('Cancel'), 'dialog-button', close),
  ]);
  renderRows();
  body.querySelector('input')?.focus();
}

function hasTextSetter(sim: SimLike): boolean {
  return typeof (sim as SimWithTextSetter).setEditText === 'function';
}

function safeParse(json: string): Record<string, unknown> | null {
  try {
    const v: unknown = JSON.parse(json);
    return v && typeof v === 'object' ? (v as Record<string, unknown>) : null;
  } catch {
    return null;
  }
}

export interface TextDialogOptions {
  /** Read-only box plus a Copy button (export). */
  readOnly?: boolean;
  /** Called with the text when the user confirms. */
  onAccept?: (text: string) => void;
  acceptLabel?: string;
  /** Hide the accept button entirely (pure display). */
  displayOnly?: boolean;
  /** Extra buttons placed before Close (e.g. "Download"). */
  extraButtons?: { label: string; onClick: () => void }[];
}

/** Import/export/share text box. */
export function showTextDialog(title: string, text: string, options: TextDialogOptions = {}): void {
  const body = document.createElement('div');
  body.className = 'text-dialog';
  const ta = document.createElement('textarea');
  ta.rows = 16;
  ta.value = text;
  ta.readOnly = Boolean(options.readOnly);
  body.appendChild(ta);

  const buttons: HTMLElement[] = [];
  if (!options.displayOnly) {
    if (options.readOnly) {
      buttons.push(
        button(t('Copy'), 'dialog-button primary', () => {
          ta.select();
          void navigator.clipboard?.writeText(ta.value);
        }),
      );
    }
    if (!options.readOnly) {
      buttons.push(
        button(options.acceptLabel ?? t('OK'), 'dialog-button primary', () => {
          closeOf(overlay)();
          options.onAccept?.(ta.value);
        }),
      );
    }
  }
  for (const extra of options.extraButtons ?? []) {
    buttons.push(button(extra.label, 'dialog-button', extra.onClick));
  }
  buttons.push(button(t('Close'), 'dialog-button', () => closeOf(overlay)()));

  const overlay = modal(title, body, buttons);
  ta.focus();
  if (options.readOnly) ta.select();
}

/** A one-line message with an OK button. */
export function showMessage(title: string, message: string): void {
  const body = document.createElement('div');
  const p = document.createElement('p');
  p.textContent = message;
  body.appendChild(p);
  const overlay = modal(title, body, [button(t('OK'), 'dialog-button primary', () => closeOf(overlay)())]);
}

/** Open a file picker and resolve with the file's text. */
export function pickFile(accept = '.txt,.circuit,text/plain'): Promise<{ name: string; text: string } | null> {
  return new Promise((resolve) => {
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = accept;
    input.addEventListener('change', () => {
      const file = input.files?.[0];
      if (!file) {
        resolve(null);
        return;
      }
      void file.text().then((text) => resolve({ name: file.name, text }));
    });
    input.click();
  });
}

/** Ask for a file name and trigger a download of `text`. */
export function downloadText(fileName: string, text: string): void {
  const blob = new Blob([text], { type: 'text/plain' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = fileName;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
