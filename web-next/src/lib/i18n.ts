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

export type Lang = 'en' | 'zh' | 'fr' | 'ru';

export const LANGS: readonly Lang[] = ['en', 'zh', 'fr', 'ru'];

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
  'Add LCD 16x2 (I2C)': '添加 LCD 16x2（I2C）',
  'Add LCD 20x4 (I2C)': '添加 LCD 20x4（I2C）',
  'Add SSD1306 OLED (I2C)': '添加 SSD1306 OLED 显示屏（I2C）',
  'Add TM1637 4-Digit Display': '添加 TM1637 四位数码管',
  'Add MAX7219 8x8 LED Matrix': '添加 MAX7219 8x8 LED 点阵',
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
  'Add L298N Motor Driver': '添加 L298N 电机驱动模块',
  'Add 28BYJ-48 Stepper with ULN2003': '添加 28BYJ-48 步进电机（ULN2003 驱动板）',
  'Add DS3231 Real-Time Clock': '添加 DS3231 实时时钟',
  'Add MPU-6050 Accelerometer and Gyroscope': '添加 MPU-6050 加速度计与陀螺仪',
  'Add HX711 Load Cell Amplifier': '添加 HX711 称重传感器放大器',
  'Add IR Receiver and Remote': '添加红外接收头与遥控器',
  'Add BMP280 Pressure Sensor': '添加 BMP280 气压传感器',
  'Add BH1750 Light Sensor': '添加 BH1750 光照传感器',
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
  'Serial Console': '串口控制台',
  'no firmware': '无固件',
  'Type and press Enter': '输入后按回车发送',
  Upload: '上传',
  'Upload a sketch (.hex)': '上传 sketch（.hex）',
  'Upload firmware (.bin)': '上传固件（.bin）',
  'sketch uploaded': 'sketch 已上传',
  Clear: '清空',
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
};

/** French translations; same key set as `ZH`, missing keys fall back to English. */
const FR: Record<string, string> = {
  // menus
  File: 'Fichier',
  Edit: 'Édition',
  Draw: 'Dessin',
  Scopes: 'Oscilloscopes',
  Options: 'Options',
  Circuits: 'Circuits',
  'New Blank Circuit': 'Nouveau circuit vierge',
  'Open File…': 'Ouvrir un fichier…',
  'Import From Text…': 'Importer depuis un texte…',
  'Export As Text…': 'Exporter en texte…',
  'Export As Link…': 'Exporter en lien…',
  Undo: 'Annuler',
  Redo: 'Rétablir',
  Cut: 'Couper',
  Copy: 'Copier',
  Paste: 'Coller',
  Duplicate: 'Dupliquer',
  'Select All': 'Tout sélectionner',
  'Centre Circuit': 'Centrer le circuit',
  'Zoom In': 'Zoom avant',
  'Zoom Out': 'Zoom arrière',
  'Zoom 100%': 'Zoom 100 %',
  'Stack All': 'Tout empiler',
  'Unstack All': 'Tout désempiler',
  'Combine All': 'Tout combiner',
  'Separate All': 'Tout séparer',
  'Show Current': 'Afficher le courant',
  'Show Voltage': 'Afficher la tension',
  'Show Power': 'Afficher la puissance',
  'Show Values': 'Afficher les valeurs',
  'Small Grid': 'Grille fine',
  'White Background': 'Fond blanc',
  'Conventional Current Motion': 'Sens conventionnel du courant',
  'European Resistors': 'Résistances européennes',
  'IEC Gates': 'Portes CEI',
  'Show Cursor Cross Hairs': 'Afficher le réticule',
  'Disable Editing': 'Désactiver l’édition',
  'Add Wire': 'Ajouter un fil',
  'Add Resistor': 'Ajouter une résistance',
  'Add Push Switch': 'Ajouter un bouton-poussoir',
  'Passive Components': 'Composants passifs',
  'Inputs and Sources': 'Entrées et sources',
  'Outputs and Labels': 'Sorties et étiquettes',
  'Active Components': 'Composants actifs',
  'Active Building Blocks': 'Blocs fonctionnels actifs',
  Microcontrollers: 'Microcontrôleurs',
  'Add Arduino Uno': 'Ajouter un Arduino Uno',
  'Add Arduino Nano': 'Ajouter un Arduino Nano',
  'Add ESP32-C3 DevKitM-1': 'Ajouter une ESP32-C3 DevKitM-1',
  'Add ESP32-C3 Super Mini': 'Ajouter une ESP32-C3 Super Mini',
  'Add LCD 16x2 (I2C)': 'Ajouter un LCD 16x2 (I2C)',
  'Add LCD 20x4 (I2C)': 'Ajouter un LCD 20x4 (I2C)',
  'Add SSD1306 OLED (I2C)': 'Ajouter un écran OLED SSD1306 (I2C)',
  'Add TM1637 4-Digit Display': 'Ajouter un afficheur 4 chiffres TM1637',
  'Add MAX7219 8x8 LED Matrix': 'Ajouter une matrice de LED 8x8 MAX7219',
  'Add 4-Digit 7-Segment Display': 'Ajouter un afficheur 7 segments à 4 chiffres',
  'Add RGB LED': 'Ajouter une LED RVB',
  'Add LED Bar Graph': 'Ajouter un bargraphe à LED',
  'Add WS2812 LED Strip': 'Ajouter un ruban de LED WS2812',
  'Add 74HC595 Shift Register': 'Ajouter un registre à décalage 74HC595',
  'Add 74HC165 Shift Register': 'Ajouter un registre à décalage 74HC165',
  'Add Servo': 'Ajouter un servomoteur',
  'Add Stepper Motor': 'Ajouter un moteur pas à pas',
  'Add A4988 Stepper Driver': 'Ajouter un pilote de moteur pas à pas A4988',
  'Add HC-SR04 Ultrasonic Sensor': 'Ajouter un capteur à ultrasons HC-SR04',
  'Add DHT22 Temperature and Humidity Sensor': 'Ajouter un capteur de température et d’humidité DHT22',
  'Add 4x4 Keypad': 'Ajouter un clavier matriciel 4×4',
  'Add Rotary Encoder': 'Ajouter un encodeur rotatif',
  'Add PIR Motion Sensor': 'Ajouter un détecteur de mouvement PIR',
  'Add Joystick': 'Ajouter un joystick',
  'Add L298N Motor Driver': 'Ajouter un pilote de moteur L298N',
  'Add 28BYJ-48 Stepper with ULN2003': 'Ajouter un moteur pas à pas 28BYJ-48 (carte ULN2003)',
  'Add DS3231 Real-Time Clock': 'Ajouter une horloge temps réel DS3231',
  'Add MPU-6050 Accelerometer and Gyroscope': 'Ajouter un accéléromètre et gyroscope MPU-6050',
  'Add HX711 Load Cell Amplifier': 'Ajouter un amplificateur de cellule de charge HX711',
  'Add IR Receiver and Remote': 'Ajouter un récepteur infrarouge et sa télécommande',
  'Add BMP280 Pressure Sensor': 'Ajouter un capteur de pression BMP280',
  'Add BH1750 Light Sensor': 'Ajouter un capteur de luminosité BH1750',
  'Add DS18B20 Temperature Sensor': 'Ajouter un capteur de température DS18B20',
  'Add Buzzer': 'Ajouter un buzzer',
  'Add LCD 16x2': 'Ajouter un LCD 16x2 (parallèle)',
  'Add LCD 20x4': 'Ajouter un LCD 20x4 (parallèle)',
  'Logic Gates, Input and Output': 'Portes logiques, entrées et sorties',
  'Digital Chips': 'Circuits intégrés numériques',
  'Analog and Hybrid Chips': 'Circuits intégrés analogiques et hybrides',
  'Misc Devices': 'Divers composants',

  // sidebar / status
  Reset: 'Réinitialiser',
  RUN: 'EXÉCUTER',
  Stop: 'Arrêter',
  'Simulation Speed': 'Vitesse de simulation',
  'Current Speed': 'Vitesse du courant',
  'Power Brightness': 'Luminosité de la puissance',
  'Current Circuit:': 'Circuit actuel :',
  'Edit…': 'Modifier…',
  Apply: 'Appliquer',
  OK: 'OK',
  Cancel: 'Annuler',
  Close: 'Fermer',
  'Import From Text': 'Importer depuis un texte',
  'Export As Text': 'Exporter en texte',
  'Export As Link': 'Exporter en lien',
  'Paste the circuit text here:': 'Collez ici le texte du circuit :',
  'Copy this text to save the circuit:': 'Copiez ce texte pour enregistrer le circuit :',
  'Copy this link to share the circuit:': 'Copiez ce lien pour partager le circuit :',
  'Circuit Editor': 'Éditeur de circuits',
  'Element Editor': 'Éditeur de composant',
  'scope data unavailable': "données d'oscilloscope indisponibles",
  'back-end': 'moteur',
  'no circuit loaded': 'aucun circuit chargé',
  "Can't open file": 'Impossible d’ouvrir le fichier',
  'Clipboard is empty.': 'Le presse-papiers est vide.',
  'Select an element first.': 'Sélectionnez d’abord un composant.',
  'Could not create': 'Impossible de créer',
  'Loading…': 'Chargement…',
  'Section not available:': 'Section indisponible :',
  Download: 'Télécharger',
  'Serial Console': 'Console série',
  'no firmware': 'aucun micrologiciel',
  'Type and press Enter': 'Saisir puis Entrée',
  Upload: 'Téléverser',
  'Upload a sketch (.hex)': 'Téléverser un croquis (.hex)',
  'Upload firmware (.bin)': 'Téléverser un micrologiciel (.bin)',
  'sketch uploaded': 'croquis téléversé',
  Clear: 'Effacer',
  'This element has no editable values.': 'Ce composant n’a aucune valeur modifiable.',
  'read-only: setEditValue() carries a number, so this back-end cannot write text back':
    'lecture seule : setEditValue() ne transmet qu’un nombre, le moteur ne peut donc pas réécrire de texte',
  'nothing to undo': 'rien à annuler',
  'nothing to redo': 'rien à rétablir',
  'new blank circuit': 'nouveau circuit vierge créé',
  'editing enabled': 'édition autorisée',
  'editing disabled': 'édition interdite',
  'shared circuit': 'circuit partagé',
  'smoke divider': 'smoke divider',
  'Uploaded Circuit': 'Circuit téléversé',
  'setuplist.txt unavailable': 'setuplist.txt indisponible',
  'the ?ctz= payload could not be decompressed': 'impossible de décompresser le paramètre ?ctz=',
  'the simulator core crashed': 'le moteur de simulation a planté',
  'editing is disabled': 'l’édition est désactivée',
  'made with': 'conçu avec',
  'original project': 'projet d’origine',
};

/** Russian translations; same key set as `ZH`, missing keys fall back to English. */
const RU: Record<string, string> = {
  // menus
  File: 'Файл',
  Edit: 'Правка',
  Draw: 'Рисование',
  Scopes: 'Осциллографы',
  Options: 'Настройки',
  Circuits: 'Схемы',
  'New Blank Circuit': 'Новая пустая схема',
  'Open File…': 'Открыть файл…',
  'Import From Text…': 'Импорт из текста…',
  'Export As Text…': 'Экспорт в текст…',
  'Export As Link…': 'Экспорт в ссылку…',
  Undo: 'Отменить',
  Redo: 'Повторить',
  Cut: 'Вырезать',
  Copy: 'Копировать',
  Paste: 'Вставить',
  Duplicate: 'Дублировать',
  'Select All': 'Выделить всё',
  'Centre Circuit': 'Центрировать схему',
  'Zoom In': 'Увеличить',
  'Zoom Out': 'Уменьшить',
  'Zoom 100%': 'Масштаб 100%',
  'Stack All': 'Сложить всё',
  'Unstack All': 'Разложить всё',
  'Combine All': 'Объединить всё',
  'Separate All': 'Разделить всё',
  'Show Current': 'Показывать ток',
  'Show Voltage': 'Показывать напряжение',
  'Show Power': 'Показывать мощность',
  'Show Values': 'Показывать значения',
  'Small Grid': 'Мелкая сетка',
  'White Background': 'Белый фон',
  'Conventional Current Motion': 'Традиционное направление тока',
  'European Resistors': 'Европейские резисторы',
  'IEC Gates': 'Вентили по МЭК',
  'Show Cursor Cross Hairs': 'Показывать перекрестие курсора',
  'Disable Editing': 'Запретить редактирование',
  'Add Wire': 'Добавить провод',
  'Add Resistor': 'Добавить резистор',
  'Add Push Switch': 'Добавить кнопку',
  'Passive Components': 'Пассивные компоненты',
  'Inputs and Sources': 'Входы и источники',
  'Outputs and Labels': 'Выходы и метки',
  'Active Components': 'Активные компоненты',
  'Active Building Blocks': 'Активные функциональные блоки',
  Microcontrollers: 'Микроконтроллеры',
  'Add Arduino Uno': 'Добавить Arduino Uno',
  'Add Arduino Nano': 'Добавить Arduino Nano',
  'Add ESP32-C3 DevKitM-1': 'Добавить ESP32-C3 DevKitM-1',
  'Add ESP32-C3 Super Mini': 'Добавить ESP32-C3 Super Mini',
  'Add LCD 16x2 (I2C)': 'Добавить ЖК-дисплей 16x2 (I2C)',
  'Add LCD 20x4 (I2C)': 'Добавить ЖК-дисплей 20x4 (I2C)',
  'Add SSD1306 OLED (I2C)': 'Добавить OLED-дисплей SSD1306 (I2C)',
  'Add TM1637 4-Digit Display': 'Добавить 4-разрядный индикатор TM1637',
  'Add MAX7219 8x8 LED Matrix': 'Добавить светодиодную матрицу 8x8 MAX7219',
  'Add 4-Digit 7-Segment Display': 'Добавить 4-разрядный семисегментный индикатор',
  'Add RGB LED': 'Добавить RGB-светодиод',
  'Add LED Bar Graph': 'Добавить светодиодную шкалу',
  'Add WS2812 LED Strip': 'Добавить светодиодную ленту WS2812',
  'Add 74HC595 Shift Register': 'Добавить сдвиговый регистр 74HC595',
  'Add 74HC165 Shift Register': 'Добавить сдвиговый регистр 74HC165',
  'Add Servo': 'Добавить сервопривод',
  'Add Stepper Motor': 'Добавить шаговый двигатель',
  'Add A4988 Stepper Driver': 'Добавить драйвер шагового двигателя A4988',
  'Add HC-SR04 Ultrasonic Sensor': 'Добавить ультразвуковой датчик HC-SR04',
  'Add DHT22 Temperature and Humidity Sensor': 'Добавить датчик температуры и влажности DHT22',
  'Add 4x4 Keypad': 'Добавить матричную клавиатуру 4×4',
  'Add Rotary Encoder': 'Добавить поворотный энкодер',
  'Add PIR Motion Sensor': 'Добавить ИК-датчик движения',
  'Add Joystick': 'Добавить джойстик',
  'Add L298N Motor Driver': 'Добавить драйвер двигателя L298N',
  'Add 28BYJ-48 Stepper with ULN2003': 'Добавить шаговый двигатель 28BYJ-48 (плата ULN2003)',
  'Add DS3231 Real-Time Clock': 'Добавить часы реального времени DS3231',
  'Add MPU-6050 Accelerometer and Gyroscope': 'Добавить акселерометр и гироскоп MPU-6050',
  'Add HX711 Load Cell Amplifier': 'Добавить усилитель тензодатчика HX711',
  'Add IR Receiver and Remote': 'Добавить ИК-приёмник и пульт',
  'Add BMP280 Pressure Sensor': 'Добавить датчик давления BMP280',
  'Add BH1750 Light Sensor': 'Добавить датчик освещённости BH1750',
  'Add DS18B20 Temperature Sensor': 'Добавить датчик температуры DS18B20',
  'Add Buzzer': 'Добавить зуммер',
  'Add LCD 16x2': 'Добавить ЖК-дисплей 16x2 (параллельный)',
  'Add LCD 20x4': 'Добавить ЖК-дисплей 20x4 (параллельный)',
  'Logic Gates, Input and Output': 'Логические вентили, входы и выходы',
  'Digital Chips': 'Цифровые микросхемы',
  'Analog and Hybrid Chips': 'Аналоговые и гибридные микросхемы',
  'Misc Devices': 'Прочие устройства',

  // sidebar / status
  Reset: 'Сброс',
  RUN: 'ЗАПУСК',
  Stop: 'Стоп',
  'Simulation Speed': 'Скорость моделирования',
  'Current Speed': 'Скорость тока',
  'Power Brightness': 'Яркость мощности',
  'Current Circuit:': 'Текущая схема:',
  'Edit…': 'Изменить…',
  Apply: 'Применить',
  OK: 'ОК',
  Cancel: 'Отмена',
  Close: 'Закрыть',
  'Import From Text': 'Импорт из текста',
  'Export As Text': 'Экспорт в текст',
  'Export As Link': 'Экспорт в ссылку',
  'Paste the circuit text here:': 'Вставьте текст схемы сюда:',
  'Copy this text to save the circuit:': 'Скопируйте этот текст, чтобы сохранить схему:',
  'Copy this link to share the circuit:': 'Скопируйте эту ссылку, чтобы поделиться схемой:',
  'Circuit Editor': 'Редактор схем',
  'Element Editor': 'Редактор элемента',
  'scope data unavailable': 'данные осциллографа недоступны',
  'back-end': 'ядро',
  'no circuit loaded': 'схема не загружена',
  "Can't open file": 'Не удалось открыть файл',
  'Clipboard is empty.': 'Буфер обмена пуст.',
  'Select an element first.': 'Сначала выберите элемент.',
  'Could not create': 'Не удалось создать',
  'Loading…': 'Загрузка…',
  'Section not available:': 'Раздел недоступен:',
  Download: 'Скачать',
  'Serial Console': 'Последовательный порт',
  'no firmware': 'прошивка не загружена',
  'Type and press Enter': 'Введите и нажмите Enter',
  Upload: 'Загрузить',
  'Upload a sketch (.hex)': 'Загрузить скетч (.hex)',
  'Upload firmware (.bin)': 'Загрузить прошивку (.bin)',
  'sketch uploaded': 'скетч загружен',
  Clear: 'Очистить',
  'This element has no editable values.': 'У этого элемента нет редактируемых значений.',
  'read-only: setEditValue() carries a number, so this back-end cannot write text back':
    'только чтение: setEditValue() передаёт только число, поэтому ядро не может записать текст',
  'nothing to undo': 'нечего отменять',
  'nothing to redo': 'нечего повторять',
  'new blank circuit': 'создана пустая схема',
  'editing enabled': 'редактирование разрешено',
  'editing disabled': 'редактирование запрещено',
  'shared circuit': 'общая схема',
  'smoke divider': 'smoke divider',
  'Uploaded Circuit': 'Загруженная схема',
  'setuplist.txt unavailable': 'setuplist.txt недоступен',
  'the ?ctz= payload could not be decompressed': 'не удалось распаковать параметр ?ctz=',
  'the simulator core crashed': 'ядро моделирования аварийно завершилось',
  'editing is disabled': 'редактирование отключено',
  'made with': 'сделано с помощью',
  'original project': 'исходный проект',
};

const TABLES: Partial<Record<Lang, Record<string, string>>> = { zh: ZH, fr: FR, ru: RU };

let current: Lang = 'en';

/** Accept `en` / `zh` / `fr` / `ru` (and region tags like `zh-CN`); anything else is unknown. */
function normalize(value: string | null | undefined): Lang | null {
  if (!value) return null;
  const v = value.toLowerCase();
  for (const l of LANGS) {
    if (v === l || v.startsWith(l + '-')) return l;
  }
  return null;
}

/**
 * Pick a language: the `?lang=` URL switch wins, then the caller-supplied stored
 * preference, then the browser, defaulting to English.
 */
export function initLang(search: string = location.search, stored?: string | null): Lang {
  const q = new URLSearchParams(search);
  const forced = normalize(q.get('lang')) ?? normalize(stored);
  if (forced !== null) {
    current = forced;
    return current;
  }
  const langs = navigator.languages?.length ? navigator.languages : [navigator.language];
  for (const l of langs) {
    const lower = (l ?? '').toLowerCase();
    const hit = LANGS.find((cand) => cand !== 'en' && lower.startsWith(cand));
    if (hit !== undefined) {
      current = hit;
      return current;
    }
  }
  current = 'en';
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
  const table = TABLES[current];
  let s = table?.[key] ?? key;
  args.forEach((a, i) => {
    s = s.replace(`{${i}}`, String(a));
  });
  return s;
}

/** The translation table, exposed so tests and translators can see the coverage. */
export function table(l: Lang): Record<string, string> {
  return TABLES[l] ?? {};
}
