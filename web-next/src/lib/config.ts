// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * URL parameters, exactly as `web/src/main.ts` reads them.
 *
 * The front-end is published as static files and the original's share links put
 * circuits in the query string, so the parameter set is part of the interface:
 * `?ctz=`, `?cct=`, `?startCircuit=` and the option toggles all have to keep
 * working when a link built for the old front-end is opened here.
 */

export interface UrlConfig {
  editable: boolean;
  showSidebar: boolean;
  showMenu: boolean;
  showInfoBox: boolean;
  showChartDock: boolean;
  running: boolean;
  /** `true`/`false` when the parameter was present, `undefined` when absent. */
  whiteBackground: boolean | undefined;
  conventionalCurrent: boolean | undefined;
  euroResistors: boolean | undefined;
  /** `usResistors` is the same core option with the sense inverted. */
  usResistors: boolean | undefined;
  ctz: string | undefined;
  cct: string | undefined;
  startCircuit: string | undefined;
}

/** Absent is the default; only an explicit `false`/`0` turns a flag off. */
function bool(q: URLSearchParams, name: string, dflt: boolean): boolean {
  const raw = q.get(name);
  if (raw === null) return dflt;
  return raw !== 'false' && raw !== '0';
}

function flag(q: URLSearchParams, name: string): boolean | undefined {
  return q.has(name) ? bool(q, name, true) : undefined;
}

export function readUrlConfig(search: string = location.search): UrlConfig {
  const q = new URLSearchParams(search);
  return {
    editable: bool(q, 'editable', true),
    showSidebar: !bool(q, 'hideSidebar', false),
    showMenu: !bool(q, 'hideMenu', false),
    showInfoBox: !bool(q, 'hideInfoBox', false),
    showChartDock: !bool(q, 'hideCharts', false),
    running: bool(q, 'running', true),
    whiteBackground: flag(q, 'whiteBackground'),
    conventionalCurrent: flag(q, 'conventionalCurrent'),
    euroResistors: flag(q, 'euroResistors'),
    usResistors: flag(q, 'usResistors'),
    ctz: q.get('ctz') ?? undefined,
    cct: q.get('cct') ?? undefined,
    startCircuit: q.get('startCircuit') ?? undefined,
  };
}
