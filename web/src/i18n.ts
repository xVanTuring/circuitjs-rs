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
  Microcontrollers: '微控制器',
  'Add Arduino Uno': '添加 Arduino Uno',
  'Add Arduino Nano': '添加 Arduino Nano',
  'Add ESP32-C3 DevKitM-1': '添加 ESP32-C3 DevKitM-1',
  'Add ESP32-C3 Super Mini': '添加 ESP32-C3 Super Mini',
  'Add Raspberry Pi Pico': '添加 Raspberry Pi Pico',
  'Add LCD 16x2 (I2C)': '添加 LCD 16x2（I2C）',
  'Add LCD 20x4 (I2C)': '添加 LCD 20x4（I2C）',
  'Add SSD1306 OLED (I2C)': '添加 SSD1306 OLED 显示屏（I2C）',
  'Add SH1107 OLED 128x128 (I2C)': '添加 SH1107 128x128 OLED 显示屏（I2C）',
  'Add TM1637 4-Digit Display': '添加 TM1637 四位数码管',
  'Add MAX7219 8x8 LED Matrix': '添加 MAX7219 8x8 LED 点阵',
  'Add MAX7219 8-Digit 7-Segment Display': '添加 MAX7219 八位数码管',
  'Add 4-Digit 7-Segment Display': '添加四位七段数码管',
  'Add RGB LED': '添加 RGB LED',
  'Add LED Bar Graph': '添加 LED 条形图',
  'Add WS2812 LED Strip': '添加 WS2812 灯带',
  'Add 74HC595 Shift Register': '添加 74HC595 移位寄存器',
  'Add 74HC165 Shift Register': '添加 74HC165 移位寄存器',
  'Add Servo': '添加舵机',
  'Add Stepper Motor': '添加步进电机',
  'Add A4988 Stepper Driver': '添加 A4988 步进电机驱动器',
  'Add HC-SR04 Ultrasonic Sensor': '添加 HC-SR04 超声波测距模块',
  'Add DHT22 Temperature and Humidity Sensor': '添加 DHT22 温湿度传感器',
  'Add 4x4 Keypad': '添加 4×4 矩阵键盘',
  'Add Rotary Encoder': '添加旋转编码器',
  'Add PIR Motion Sensor': '添加人体红外感应模块',
  'Add Joystick': '添加双轴摇杆',
  'Add Sensor Module (AO/DO)': '添加传感器模块（AO/DO）',
  'Add L298N Motor Driver': '添加 L298N 电机驱动模块',
  'Add Relay Module': '添加继电器模块',
  'Add 28BYJ-48 Stepper with ULN2003': '添加 28BYJ-48 步进电机（ULN2003 驱动板）',
  'Add DS3231 Real-Time Clock': '添加 DS3231 实时时钟',
  'Add MPU-6050 Accelerometer and Gyroscope': '添加 MPU-6050 加速度计与陀螺仪',
  'Add HX711 Load Cell Amplifier': '添加 HX711 称重传感器放大器',
  'Add IR Receiver and Remote': '添加红外接收头与遥控器',
  'Add BMP280 Pressure Sensor': '添加 BMP280 气压传感器',
  'Add BH1750 Light Sensor': '添加 BH1750 光照传感器',
  'Add DS1307 Real-Time Clock': '添加 DS1307 实时时钟',
  'Add DS18B20 Temperature Sensor': '添加 DS18B20 温度传感器',
  'Add Buzzer': '添加蜂鸣器',
  'Add LCD 16x2': '添加 LCD 16x2（并口）',
  'Add LCD 20x4': '添加 LCD 20x4（并口）',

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
  // measurements & scopes
  Measurements: '测量读数',
  'No Data Yet': '暂无数据',
  Display: '显示模式',
  Time: '时域',
  Spectrum: '频谱',
  'Log Spectrum': '对数频谱',
  'Scope Properties': '示波器属性',
  'Vertical Scale': '纵轴刻度',
  'Horizontal Scale': '横轴刻度',
  'timesteps/pixel': '步/像素',
  Auto: '自动',
  'Auto (Max Scale)': '自动（最大量程）',
  Manual: '手动',
  Plots: '通道',
  'Show Info': '显示信息',
  'Custom Label': '自定义标签',
  // demo gallery
  Demos: '示例画廊',
  'Demo Gallery': '示例电路画廊',
  'Browse Gallery (Grid & Previews)…': '打开示例画廊（网格 / 预览图）…',
  Grid: '网格',
  List: '列表',
  All: '全部',
  'Search demos…': '搜索示例电路…',
  'No matching demos': '没有匹配的示例电路',
  'Rendering preview…': '生成预览…',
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
