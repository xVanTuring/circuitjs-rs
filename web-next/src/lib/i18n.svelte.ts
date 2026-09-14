// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * Reactive wrapper around the ported `i18n.ts`.
 *
 * The ported module keeps the language in a plain variable, which is right for the
 * old front-end (the language only changes when the page reloads). This front-end
 * has an in-application switch, so the language has to be reactive. Reading the
 * rune *inside* `t` is what makes that work: a template that calls `t('File')`
 * depends on the language without the component having to say so.
 */

import { initLang, setLang as setLangRaw, t as translate, type Lang } from './i18n';

let current = $state<Lang>('en');

/** Pick the language from the URL or the browser, once, at boot. */
export function initLangFrom(search: string = location.search): Lang {
  current = initLang(search);
  setLangRaw(current);
  return current;
}

export function lang(): Lang {
  return current;
}

export function setLang(next: Lang): void {
  current = next;
  setLangRaw(next);
}

/**
 * Strings this front-end introduces that the ported table has no key for.
 *
 * They live here rather than in the ported `i18n.ts` so that re-syncing that file
 * with the old front-end cannot silently drop them.
 */
const EXTRA: Record<Lang, Record<string, string>> = {
  en: {},
  zh: {
    Readout: '读数',
    elements: '个元件',
    'double-click': '双击',
    'Add Wire Here': '在此处添加导线',
    'Add Resistor Here': '在此处添加电阻',
    'Add Probe Here': '在此处添加探头',
    'Elements': '元件面板',
    'Commands': '命令',
    'Keyboard Shortcuts': '快捷键',
    'Search elements…': '搜索元件…',
    'Search commands…': '搜索命令…',
    'No match': '无匹配',
    Language: '语言',
    English: 'English',
    中文: '中文',
  },
};

export function t(key: string, ...args: (string | number)[]): string {
  void current; // the reactive read: templates re-render when the language changes
  const extra = EXTRA[current][key];
  if (extra !== undefined) return extra;
  return translate(key, ...args);
}
