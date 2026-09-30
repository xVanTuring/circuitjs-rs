// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * The smallest i18n helper that still keeps translations separable.
 *
 * CircuitJS1 ships ~15 translated `locale_*.txt` files keyed by the *English*
 * source string. We keep the same idea — the key is the English text — but
 * store the table in TypeScript so a missing translation is a compile-time
 * discoverable fact rather than a runtime lookup failure.
 *
 * Only strings the front-end itself introduces or relays live here; anything
 * the simulator core produces (unit names, element labels) is already localised
 * on the Rust side.
 */

export type Lang = 'en' | 'zh';

/** Extra translations, keyed by language. Missing keys fall back to English. */
const ZH: Record<string, string> = {
  // menus
  File: '文件',
  Edit: '编辑',
  Draw: '绘制',
  Scopes: '示波器',
  Options: '选项',
  Circuits: '电路',
  'New Blank Circuit': '新建空白电路',
  'Open File…': '打开文件…',
  'Import From Text…': '从文本导入…',
  'Export As Text…': '导出为文本…',
  'Export As Link…': '导出为链接…',
  Undo: '撤销',
  Redo: '重做',
  Cut: '剪切',
  Copy: '复制',
  Paste: '粘贴',
  Duplicate: '再制',
  'Select All': '全选',
  'Centre Circuit': '居中显示电路',
  'Zoom In': '放大',
  'Zoom Out': '缩小',
  'Zoom 100%': '缩放 100%',
  'Stack All': '全部堆叠',
  'Unstack All': '全部取消堆叠',
  'Combine All': '全部合并',
  'Separate All': '全部分离',
  'Show Current': '显示电流',
  'Show Voltage': '显示电压',
  'Show Power': '显示功率',
  'Show Values': '显示数值',
  'Small Grid': '小网格',
  'White Background': '白色背景',
  'Conventional Current Motion': '常规电流方向',
  'European Resistors': '欧洲电阻符号',
  'IEC Gates': 'IEC 逻辑门符号',
  'Show Cursor Cross Hairs': '显示十字光标',
  'Disable Editing': '禁止编辑',
  'Add Wire': '添加导线',
  'Add Resistor': '添加电阻',
  'Add Push Switch': '添加按钮开关',
  'Passive Components': '无源元件',
  'Inputs and Sources': '输入与电源',
  'Outputs and Labels': '输出与标签',
  'Active Components': '有源器件',
  'Active Building Blocks': '有源功能块',
  'Logic Gates, Input and Output': '逻辑门、输入与输出',
  'Digital Chips': '数字芯片',
  'Analog and Hybrid Chips': '模拟与混合芯片',
  'Misc Devices': '其他器件',

  // sidebar / status
  Reset: '复位',
  RUN: '运行',
  Stop: '停止',
  'Simulation Speed': '仿真速度',
  'Current Speed': '电流速度',
  'Power Brightness': '功率亮度',
  'Current Circuit:': '当前电路：',
  'Edit…': '编辑…',
  Apply: '应用',
  OK: '确定',
  Cancel: '取消',
  Close: '关闭',
  'Import From Text': '从文本导入',
  'Export As Text': '导出为文本',
  'Export As Link': '导出为链接',
  'Paste the circuit text here:': '在此粘贴电路文本：',
  'Copy this text to save the circuit:': '复制此文本以保存电路：',
  'Copy this link to share the circuit:': '复制此链接以分享电路：',
  'Circuit Editor': '电路编辑器',
  'Element Editor': '元件编辑器',
  'scope data unavailable': '示波器数据不可用',
  'back-end': '后端',
  'no circuit loaded': '未加载电路',
  'Can\'t open file': '无法打开文件',
  'Clipboard is empty.': '剪贴板为空。',
  'Select an element first.': '请先选择一个元件。',
  'Could not create': '无法创建',
  'Loading…': '加载中…',
  'Section not available:': '该功能不可用：',
  Download: '下载',
  'This element has no editable values.': '该元件没有可编辑的属性。',
  'read-only: setEditValue() carries a number, so this back-end cannot write text back':
    '只读：setEditValue() 只能传数字，因此后端无法写回文本',
  'nothing to undo': '没有可撤销的操作',
  'nothing to redo': '没有可重做的操作',
  'new blank circuit': '已新建空白电路',
  'editing enabled': '已允许编辑',
  'editing disabled': '已禁止编辑',
  'shared circuit': '共享电路',
  'smoke divider': 'smoke divider',
  'Uploaded Circuit': '已上传的电路',
  'setuplist.txt unavailable': 'setuplist.txt 不可用',
  'the ?ctz= payload could not be decompressed': '无法解压 ?ctz= 参数',
  'the simulator core crashed': '仿真核心崩溃',
  'editing is disabled': '编辑已禁用',
  'made with': '基于',
  'original project': '原始项目',
  // serial console
  Upload: '上传',
  Clear: '清空',
  'no firmware': '未载入固件',
  'Type and press Enter': '输入后回车',
  'Upload a sketch (.hex)': '上传 sketch（.hex）',
  'Upload firmware (.bin)': '上传固件（.bin）',
  'Upload firmware (.uf2)': '上传固件（.uf2）',
  'Select this element': '选中该元件',
};

let current: Lang = 'en';

/** Pick a language from the URL or the browser, defaulting to English. */
export function initLang(search: string = location.search): Lang {
  const q = new URLSearchParams(search);
  const forced = q.get('lang');
  if (forced === 'zh' || forced === 'en') {
    current = forced;
    return current;
  }
  const langs = navigator.languages?.length ? navigator.languages : [navigator.language];
  current = langs.some((l) => l && l.toLowerCase().startsWith('zh')) ? 'zh' : 'en';
  return current;
}

export function lang(): Lang {
  return current;
}

export function setLang(l: Lang): void {
  current = l;
}

/** Translate `key`. Unknown keys return the key itself, which is the English text. */
export function t(key: string, ...args: (string | number)[]): string {
  const table = current === 'zh' ? ZH : undefined;
  let s = table?.[key] ?? key;
  args.forEach((a, i) => {
    s = s.replace(`{${i}}`, String(a));
  });
  return s;
}

/** The translation table, exposed so tests and translators can see the coverage. */
export function table(l: Lang): Record<string, string> {
  return l === 'zh' ? ZH : {};
}
