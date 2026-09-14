// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * The menu bar as data.
 *
 * The original builds its menus with imperative `addItem` calls against a Swing
 * menu; the reference front-end rebuilds the same tree as DOM every time the
 * language changes. Here the tree is a plain table that `MenuBar.svelte` renders,
 * so the structure can be read (and tested) without a browser.
 *
 * Labels are the English text and double as the i18n keys — `t()` is applied when
 * a row is rendered, never here, so a language switch redraws without rebuilding
 * the table. Everything that depends on live state is a function of `MenuState`
 * rather than a snapshot, for the same reason.
 *
 * Nothing in this file touches the simulator: a row says *what* was chosen, and
 * the App owns the dispatch (see `MenuCommand`).
 */

import { DRAW_MENU, MODE_ENTRIES, isGroup, type ElementEntry } from './elements';
import { iconFor } from './icons';
import { OPTION_CANDIDATES } from './sim-api';
import type { CircuitEntry } from './session.svelte';

/**
 * Everything the menu bar can ask for, as intent rather than as a call.
 *
 * The App is the single dispatcher: it turns these into `Session` calls (and, for
 * the file and text commands, into its own dialogs), which is why the menu never
 * holds the session and never calls it. Only two things cross that line — the
 * Circuits list (`loadSetupList`, read-only, and slow enough that waiting for a
 * round trip through the App would be pointless) and the state the ticks read.
 */
export type MenuCommand =
  | { id: 'new-blank' }
  | { id: 'open-file' }
  | { id: 'import-text' }
  | { id: 'export-text' }
  | { id: 'export-link' }
  | { id: 'undo' }
  | { id: 'redo' }
  | { id: 'cut' }
  | { id: 'copy' }
  | { id: 'paste' }
  | { id: 'duplicate' }
  | { id: 'select-all' }
  | { id: 'delete-selection' }
  | { id: 'zoom-fit' }
  | { id: 'zoom-100' }
  | { id: 'zoom-in' }
  | { id: 'zoom-out' }
  | { id: 'add'; className: string }
  | { id: 'mode'; mode: string }
  /**
   * Flip a core option. `on`/`off` carry the values to write (defaults 1 and 0),
   * because not every option is a flag — `grid_size` is the pitch itself, 8 or 16,
   * so flipping it needs the current value to decide which of the two to write.
   */
  | { id: 'option'; candidates: readonly string[]; on?: number; off?: number }
  | { id: 'edit-enabled'; enabled: boolean }
  | { id: 'scopes'; action: 'stack' | 'unstack' | 'combine' | 'separate' }
  | { id: 'load-circuit'; file: string; label: string }
  /** Open the generated editor for one element (the context menu's "Edit…"). */
  | { id: 'edit-element'; index: number }
  /**
   * Cut/copy/duplicate/delete acting on one element *and* the selection.
   *
   * The original's element popup set `menuElm` and then ran the ordinary command,
   * whose test was `isSelected() || isMouseElm()` — so the element the menu was
   * opened on is part of what gets cut, copied or deleted.
   */
  | { id: 'element-command'; index: number; action: 'cut' | 'copy' | 'duplicate' | 'delete' }
  /**
   * Place an element at a canvas point rather than where the user clicks next —
   * the context menu's "add here" entries. `x`/`y` are canvas CSS pixels.
   */
  | { id: 'add-at'; className: string; x: number; y: number };

export type MenuId = 'file' | 'edit' | 'draw' | 'scopes' | 'options' | 'circuits';

/** The live state the table needs to resolve ticks and disabled rows. */
export interface MenuState {
  /** False when the user turned editing off. */
  readonly editable: boolean;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  /** The core's pointer mode, for the ticks in the Draw menu. */
  readonly mouseMode: string;
  /** A core option's value, and whether this build reports the option at all. */
  option(candidates: readonly string[]): { value: number; available: boolean };
}

/** A row that does something. */
export interface MenuAction {
  kind: 'action';
  /** English label, and the i18n key. */
  label: string;
  /** Icon key for `ICONS`; the Draw menu shows one per element, as the palette does. */
  icon?: string;
  /** Static, or built from live state (`Disable Editing` flips the current value). */
  command: MenuCommand | ((state: MenuState) => MenuCommand);
  /** Shortcut with `Mod` standing for the platform's command key. */
  shortcut?: string;
  /** Extra text after the label — the original puts the drag modifiers there. */
  hint?: string;
  /** Present on checkable rows; the tick's state. */
  checked?(state: MenuState): boolean;
  /** Absent means always enabled. */
  enabled?(state: MenuState): boolean;
  /** Left padding, used by the flat Circuits list to show grouping. */
  indent?: number;
  /** Set for rows backed by a core option that a build may not offer. */
  optionCandidates?: readonly string[];
}

/** A section label inside a panel. */
export interface MenuHeader {
  kind: 'header';
  label: string;
  indent?: number;
}

export interface MenuSeparator {
  kind: 'separator';
}

export type MenuItem = MenuAction | MenuHeader | MenuSeparator;

export interface MenuDef {
  id: MenuId;
  /** English label of the title; also the i18n key. */
  label: string;
  items: MenuItem[];
  /** The panel's rows come from the core rather than from this table. */
  dynamic?: 'circuits';
}

// ---------------------------------------------------------------------- tables

/**
 * The Options menu's toggles, in the reference front-end's order.
 *
 * `grid_size` is not a flag: the core only accepts 8 or 16, so each toggle carries
 * the values it writes and how to read the tick out of the current value.
 */
export interface OptionToggle {
  label: string;
  candidates: readonly string[];
  /** Values written when the toggle is turned off and on. */
  off?: number;
  on?: number;
  checked?(value: number): boolean;
}

export const OPTION_TOGGLES: OptionToggle[] = [
  { label: 'Show Current', candidates: OPTION_CANDIDATES.showCurrent },
  { label: 'Show Voltage', candidates: OPTION_CANDIDATES.showVoltage },
  { label: 'Show Power', candidates: OPTION_CANDIDATES.showPower },
  { label: 'Show Values', candidates: OPTION_CANDIDATES.showValues },
  { label: 'Small Grid', candidates: OPTION_CANDIDATES.smallGrid, off: 16, on: 8, checked: (v) => v === 8 },
  { label: 'European Resistors', candidates: OPTION_CANDIDATES.euroResistors },
  { label: 'IEC Gates', candidates: OPTION_CANDIDATES.euroGates },
  { label: 'White Background', candidates: OPTION_CANDIDATES.whiteBackground },
  { label: 'Conventional Current Motion', candidates: OPTION_CANDIDATES.conventionalCurrent },
  { label: 'Show Cursor Cross Hairs', candidates: OPTION_CANDIDATES.crossHair },
];

function optionItems(): MenuItem[] {
  const rows: MenuItem[] = OPTION_TOGGLES.map((toggle): MenuAction => {
    const checked = (state: MenuState): boolean => {
      const { value } = state.option(toggle.candidates);
      return toggle.checked !== undefined ? toggle.checked(value) : value !== 0;
    };
    return {
      kind: 'action',
      label: toggle.label,
      command: { id: 'option', candidates: toggle.candidates, on: toggle.on, off: toggle.off },
      checked,
      enabled: (state) => state.option(toggle.candidates).available,
      optionCandidates: toggle.candidates,
    };
  });
  rows.push(
    { kind: 'separator' },
    {
      kind: 'action',
      label: 'Disable Editing',
      command: (state) => ({ id: 'edit-enabled', enabled: !state.editable }),
      // A checkbox labelled "Disable Editing" is ticked while editing is off.
      checked: (state) => !state.editable,
    },
  );
  return rows;
}

function addItem(entry: ElementEntry): MenuAction {
  return {
    kind: 'action',
    label: entry.label,
    icon: iconFor(entry.className),
    command: { id: 'add', className: entry.className },
  };
}

/**
 * The Draw menu, flattened the way the original composes it: a panel with section
 * headers, not nested submenus. A header is not clickable and not a command, so the
 * panel stays one flat scrolling list.
 */
function drawItems(): MenuItem[] {
  const rows: MenuItem[] = [];
  const add = (entry: (typeof DRAW_MENU)[number]): void => {
    if (isGroup(entry)) {
      rows.push({ kind: 'header', label: entry.label });
      for (const child of entry.entries) rows.push(addItem(child));
      return;
    }
    rows.push(addItem(entry));
  };
  for (const node of DRAW_MENU) add(node);

  rows.push({ kind: 'header', label: 'Drag' });
  for (const mode of MODE_ENTRIES) {
    rows.push({
      kind: 'action',
      label: mode.label,
      hint: mode.hint,
      command: { id: 'mode', mode: mode.mode },
      checked: (state) => state.mouseMode === mode.mode,
    });
  }
  return rows;
}

export const MENUS: MenuDef[] = [
  {
    id: 'file',
    label: 'File',
    items: [
      { kind: 'action', label: 'New Blank Circuit', command: { id: 'new-blank' } },
      { kind: 'action', label: 'Open File…', command: { id: 'open-file' } },
      { kind: 'action', label: 'Import From Text…', command: { id: 'import-text' } },
      { kind: 'action', label: 'Export As Text…', command: { id: 'export-text' }, shortcut: 'Mod-S' },
      { kind: 'action', label: 'Export As Link…', command: { id: 'export-link' } },
    ],
  },
  {
    id: 'edit',
    label: 'Edit',
    items: [
      { kind: 'action', label: 'Undo', command: { id: 'undo' }, shortcut: 'Mod-Z', enabled: (s) => s.canUndo },
      { kind: 'action', label: 'Redo', command: { id: 'redo' }, shortcut: 'Mod-Y', enabled: (s) => s.canRedo },
      { kind: 'separator' },
      { kind: 'action', label: 'Cut', command: { id: 'cut' }, shortcut: 'Mod-X', enabled: (s) => s.editable },
      { kind: 'action', label: 'Copy', command: { id: 'copy' }, shortcut: 'Mod-C' },
      { kind: 'action', label: 'Paste', command: { id: 'paste' }, shortcut: 'Mod-V', enabled: (s) => s.editable },
      { kind: 'action', label: 'Duplicate', command: { id: 'duplicate' }, shortcut: 'Mod-D', enabled: (s) => s.editable },
      { kind: 'separator' },
      { kind: 'action', label: 'Select All', command: { id: 'select-all' }, shortcut: 'Mod-A' },
      { kind: 'separator' },
      { kind: 'action', label: 'Centre Circuit', command: { id: 'zoom-fit' } },
      { kind: 'action', label: 'Zoom 100%', command: { id: 'zoom-100' }, shortcut: '0' },
      { kind: 'action', label: 'Zoom In', command: { id: 'zoom-in' }, shortcut: '+' },
      { kind: 'action', label: 'Zoom Out', command: { id: 'zoom-out' }, shortcut: '-' },
    ],
  },
  { id: 'draw', label: 'Draw', items: drawItems() },
  {
    id: 'scopes',
    label: 'Scopes',
    items: [
      { kind: 'action', label: 'Stack All', command: { id: 'scopes', action: 'stack' } },
      { kind: 'action', label: 'Unstack All', command: { id: 'scopes', action: 'unstack' } },
      { kind: 'action', label: 'Combine All', command: { id: 'scopes', action: 'combine' } },
      { kind: 'action', label: 'Separate All', command: { id: 'scopes', action: 'separate' } },
    ],
  },
  { id: 'options', label: 'Options', items: optionItems() },
  { id: 'circuits', label: 'Circuits', items: [], dynamic: 'circuits' },
];

/**
 * Flatten `setuplist.txt` into rows.
 *
 * The Java original uses nested submenus marked with `+name` lines; with 330
 * entries a single scrolling list with indented group headers is far easier to
 * navigate, so the entry's depth becomes indentation. Same layout as the reference
 * front-end's `renderCircuitTree`.
 */
export function circuitItems(entries: readonly CircuitEntry[]): MenuItem[] {
  const rows: MenuItem[] = [];
  for (const entry of entries) {
    const depth = Math.max(1, Math.round(entry.depth ?? 1));
    const indent = 6 + (depth - 1) * 10;
    if (entry.kind === 'menu') {
      if (entry.label) rows.push({ kind: 'header', label: entry.label, indent });
      continue;
    }
    rows.push({
      kind: 'action',
      label: entry.label,
      indent,
      command: { id: 'load-circuit', file: entry.file, label: entry.label },
    });
  }
  return rows;
}
