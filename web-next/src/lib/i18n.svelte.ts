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
 *
 * The example circuits ride the same mechanism: `setuplist.txt` labels are English
 * and double as i18n keys, and `circuit-zh.ts` supplies the Chinese names (the
 * only language that has them for now; the rest fall back to English).
 */

import { initLang, setLang as setLangRaw, t as translate, type Lang } from './i18n';
import { CIRCUITS_ZH, GROUPS_ZH } from './circuit-zh';

let current = $state<Lang>('en');

/** Where the language chosen in the UI survives a reload. */
export const LANG_STORAGE_KEY = 'circuitjs-lang';

function storedLang(): string | null {
  try {
    return localStorage.getItem(LANG_STORAGE_KEY);
  } catch {
    return null; // private mode with storage disabled
  }
}

/** Pick the language (`?lang=` > stored preference > browser), once, at boot. */
export function initLangFrom(search: string = location.search): Lang {
  current = initLang(search, storedLang());
  setLangRaw(current);
  return current;
}

export function lang(): Lang {
  return current;
}

export function setLang(next: Lang): void {
  current = next;
  setLangRaw(next);
  try {
    localStorage.setItem(LANG_STORAGE_KEY, next);
  } catch {
    /* the switch still works for this session without persistence */
  }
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
    'Demos': '示例画廊',
    'Demo Gallery': '示例电路画廊',
    'Browse Gallery (Grid & Previews)…': '打开示例画廊（网格 / 预览图）…',
    'Grid': '网格',
    'List': '列表',
    'All': '全部',
    'Categories': '分类',
    'View Mode': '视图模式',
    'Search demos…': '搜索示例电路…',
    'No matching demos': '没有匹配的示例电路',
    'Rendering preview…': '生成预览…',
    'Close': '关闭',
    'Commands': '命令',
    'Keyboard Shortcuts': '快捷键',
    'Search elements…': '搜索元件…',
    'Search commands…': '搜索命令…',
    'No match': '无匹配',
    Language: '语言',
    English: 'English',
    中文: '中文',
    'About this circuit': '电路说明',
    'Type a command or a circuit name': '输入命令或电路名称',
  },
  fr: {
    Readout: 'Lecture',
    elements: 'éléments',
    'double-click': 'double-clic',
    'Add Wire Here': 'Ajouter un fil ici',
    'Add Resistor Here': 'Ajouter une résistance ici',
    'Add Probe Here': 'Ajouter une sonde ici',
    'Elements': 'Composants',
    'Demos': 'Exemples',
    'Demo Gallery': 'Galerie d’exemples',
    'Browse Gallery (Grid & Previews)…': 'Ouvrir la galerie (grille et aperçus)…',
    'Grid': 'Grille',
    'List': 'Liste',
    'All': 'Tous',
    'Categories': 'Catégories',
    'View Mode': 'Mode d’affichage',
    'Search demos…': 'Rechercher des exemples…',
    'No matching demos': 'Aucun exemple correspondant',
    'Rendering preview…': 'Aperçu…',
    'Close': 'Fermer',
    'Commands': 'Commandes',
    'Keyboard Shortcuts': 'Raccourcis clavier',
    'Search elements…': 'Rechercher des composants…',
    'Search commands…': 'Rechercher des commandes…',
    'No match': 'Aucun résultat',
    Language: 'Langue',
    'About this circuit': 'À propos de ce circuit',
    'Type a command or a circuit name': 'Tapez une commande ou un nom de circuit',
  },
  ru: {
    Readout: 'Показания',
    elements: 'элементов',
    'double-click': 'двойной щелчок',
    'Add Wire Here': 'Добавить провод здесь',
    'Add Resistor Here': 'Добавить резистор здесь',
    'Add Probe Here': 'Добавить пробник здесь',
    'Elements': 'Элементы',
    'Demos': 'Примеры',
    'Demo Gallery': 'Галерея примеров',
    'Browse Gallery (Grid & Previews)…': 'Открыть галерею (сетка и превью)…',
    'Grid': 'Сетка',
    'List': 'Список',
    'All': 'Все',
    'Categories': 'Категории',
    'View Mode': 'Режим просмотра',
    'Search demos…': 'Поиск примеров…',
    'No matching demos': 'Подходящие примеры не найдены',
    'Rendering preview…': 'Рендеринг…',
    'Close': 'Закрыть',
    'Commands': 'Команды',
    'Keyboard Shortcuts': 'Горячие клавиши',
    'Search elements…': 'Поиск элементов…',
    'Search commands…': 'Поиск команд…',
    'No match': 'Нет совпадений',
    Language: 'Язык',
    'About this circuit': 'Об этой схеме',
    'Type a command or a circuit name': 'Введите команду или название схемы',
  },
};

/** English `setuplist.txt` label -> Chinese menu name, built once from `CIRCUITS_ZH`. */
const CIRCUIT_NAMES_ZH: Record<string, string> = {};
for (const circuit of Object.values(CIRCUITS_ZH)) {
  CIRCUIT_NAMES_ZH[circuit.en] = circuit.name;
}

/**
 * The example-circuit display names, by language. Only Chinese has them;
 * everything else renders the English label from `setuplist.txt`.
 */
const CIRCUIT_TABLES: Partial<Record<Lang, Record<string, string>>> = {
  zh: { ...GROUPS_ZH, ...CIRCUIT_NAMES_ZH },
};

export function t(key: string, ...args: (string | number)[]): string {
  void current; // the reactive read: templates re-render when the language changes
  const extra = EXTRA[current][key];
  if (extra !== undefined) return extra;
  const circuit = CIRCUIT_TABLES[current]?.[key];
  if (circuit !== undefined) return circuit;
  return translate(key, ...args);
}

/**
 * The one-line description of an example circuit, shown after it loads.
 *
 * Keyed by the circuit's file name, so circuits whose English menu labels
 * collide (`Capacitor`, `I/V Curve`, …) still get descriptions specific to the
 * file that was actually loaded. Empty for languages without descriptions.
 */
export function circuitDesc(file: string): string {
  void current;
  return current === 'zh' ? (CIRCUITS_ZH[file]?.desc ?? '') : '';
}
