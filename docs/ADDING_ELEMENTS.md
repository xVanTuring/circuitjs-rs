# 新增元件配方 — circuitjs-rs

从 `AGENTS.md` 拆出来的操作指南，只在真要新增/修改元件时查。先读 `AGENTS.md` 的硬性约束和
`ARCHITECTURE.md` 的设计理解。

## 配方

1. **读 Java 源**，确认 dump type、`getPostCount`、`getVoltageSourceCount`、`getInternalNodeCount`、`stamp`、`doStep`、`calculateCurrent`、`stepFinished`、`reset`、`connection`、`hasGroundConnection`、`getCurrentIntoNode`、`dump`/undump、`getEditInfo`、`draw`。
2. **在所属族文件里实现**（见下表），内嵌 `Base`，实现 `Elm` trait。
3. **接进 registry**：`create_ce` 加分支、`OWNED_TYPES` 加类型码、`kind_for_type` 加映射、`construct_element` 加类名（网页端的 Draw 菜单靠它列出元件）。
4. **如果新建族文件**，在 `registry.rs` 顶部的族分发链里加一行。
5. **决定它怎么被放置和调整尺寸**（`tests/editing.rs` 会兜住漏项）：
   - Java 里设了 `noDiagonal = true`（含祖先类）的，`new` 和 `undump` **两处都要设** `base.no_diagonal = true`。`undump` 常写成先调 `new()` 再整体替换 `e.base = Base::at_points(...)`，这样 `new()` 里设的标记会被一起丢掉——晶体管、变压器、继电器就这样漏过。
   - Java 覆写了 `drag` 的，移植 `Elm::drag`；它的规则也约束调整尺寸时，再覆写 `Elm::resize`（例：`TriStateElm` 要求半长是整格，`TransformerElm` 的 y2−y 就是线圈间距、不能拉直）。
   - 按固定尺寸从 `(x, y)` 画、不看 `(x2, y2)` 的元件（芯片、板子、显示屏），覆写 `Elm::resizable` 返回 `false`，这样不会出现拖了没反应的尺寸手柄。
   - `set_points` 里会把自己缩成零长度的元件（`SCRElm` 太短时 `x2 = x`），不需要额外处理：`Elm::move_point` 在重算之后检查 `creation_failed` 并撤回。
6. **决定它测不测东西**：元件要显示读数就实现 `Elm::measurement()`（面板的 header 行是 `rows[0]`；只报元件真正算出来的量——原版里从未赋值的字段不要报），数据记录类元件另外实现 `Elm::export_text()`。这一步不是可选的：`tests/measure.rs` 的 `MEASURING` / `NOT_MEASURING` 两张表必须与 `ALL_KINDS` 完全覆盖，新增一个 `ElmKind` 变体就会让 `every_kind_is_classified` 失败，直到在这里做出决定。

| 族文件 | 内容 |
|---|---|
| `elm/routing.rs` | 导线、地、标签节点、Text、Box |
| `elm/passive.rs` | 电阻、电容、极性电容、电感 |
| `elm/sources.rs` | 各类电压/电流源、时钟、噪声、Sweep、AM/FM、天线 |
| `elm/semiconductor.rs` | 二极管族、三极管、MOSFET |
| `elm/logic.rs` | 反相器、与/与非/或/非/异或门 |
| `elm/switches.rs` | 开关、逻辑输入输出 |
| `elm/measure.rs` | 探针、电流表、测试点、数据记录、停止触发、示波器元件 |
| `elm/analog.rs` | 运放、受控源、比较器/OTA/光耦/达林顿、复合元件（子电路） |
| `elm/digital.rs` | `ChipElm` 及全部数字芯片、自定义逻辑 |
| `elm/magnetics.rs` | 电位器、变压器族、传输线、继电器、直流电机、保险丝、火花隙、忆阻器、晶振 |
| `elm/discrete.rs` | JFET、晶闸管族、电子管、变容管、隧道二极管、热敏/光敏电阻、灯、音频 |
| `elm/arduino.rs` | Arduino Uno（本仓库新增，无 Java 对应） |
| `elm/esp32c3.rs` | ESP32-C3-DevKitM-1（本仓库新增，芯片模型在 `esp32c3/`，见 `docs/ESP32.md`） |
| `elm/pico.rs` | Raspberry Pi Pico（本仓库新增，芯片模型在 `rp2040/`、CPU 在 `armv6m/`，见 `docs/PICO.md`） |
| `elm/display.rs` | I²C 字符液晶屏 16x2 / 20x4（本仓库新增） |
| `elm/leds.rs` | 多颗 LED 封装在一起的元件：RGB LED、LED 条形图、四位七段数码管（本仓库新增） |
| `elm/shift.rs` | 74HC595 移位寄存器（本仓库新增，读引脚跳变记录） |
| `elm/servo.rs` | 舵机（本仓库新增，读引脚跳变记录） |
| `elm/stepper.rs` | 双极步进电机、A4988 驱动器（本仓库新增，读引脚跳变记录，驱动器发布自己的输出记录） |
| `elm/relay_module.rs` | 单路继电器模块（本仓库新增，控制侧与触点是两个电路） |
| `elm/sensor_module.rs` | 带 AO/DO 的模拟传感器模块（MQ-2、土壤湿度、雨滴、火焰、声音、光敏；本仓库新增，在画布上按 `Elm::press_at` 给强刺激） |
| `elm/uln2003.rs` | 28BYJ-48 减速步进电机连同 ULN2003 驱动板（本仓库新增，读引脚跳变记录，沿用 `stepper.rs` 的转子） |
| `elm/motor_driver.rs` | L298N 双 H 桥电机驱动模块（本仓库新增，读引脚跳变记录，按整个 PWM 周期量占空比，输出取平均） |
| `elm/sensors.rs` | HC-SR04 超声波测距、DHT22 温湿度、DS18B20 单总线测温（本仓库新增，实现 `PinDevice`，在板子运行固件时当场应答） |
| `elm/oled.rs` | SSD1306 OLED 模块 128×64 / 128×32 与 Grove SH1107 OLED 模块 128×128（本仓库新增，I²C 器件） |
| `elm/ledmodules.rs` | 带驱动芯片的 LED 显示模块：TM1637 四位数码管（本仓库新增，实现 `PinDevice`）、MAX7219 8×8 点阵与 MAX7219 八位数码管（读引脚跳变记录，发布 DOUT 的记录） |
| `elm/neopixel.rs` | WS2812 灯带与共用的 WS2812 解码器（本仓库新增，读引脚跳变记录；ESP32-C3 板载 RGB LED 也用这个解码器） |
| `elm/inputs.rs` | 手动操作的元件：4×4 矩阵键盘、旋转编码器（本仓库新增，实现 `PinDevice`）、PIR 人体红外感应模块、双轴摇杆，都在画布上按 `Elm::press_at` 操作 |
| `elm/i2c_sensors.rs` | 带器件模型的 I²C 传感器：DS3231 与 DS1307 实时时钟、MPU-6050、BMP280（寄存器型）、BH1750（操作码型）（本仓库新增，器件模型实现 `crate::i2c::I2cTarget`） |
| `elm/buzzer.rs` | 有源/无源蜂鸣器（本仓库新增，按跳变记录量 `tone()` 的频率） |
| `elm/hx711.rs` | HX711 称重传感器放大器连同称重传感器（本仓库新增，实现 `PinDevice`，按板子的时钟转换与移出数据） |
| `elm/infrared.rs` | 红外接收头连同遥控器（本仓库新增，实现 `PinDevice`，在画布上按 `Elm::press_at` 操作，NEC 协议） |

`elm/shift.rs` 里还有 74HC165（同样实现 `PinDevice`）：同一族的两种芯片听板子的方式不同，一个读跳变记录，一个当场应答。

### 族分发契约（重要）

`registry::create_ce` 按 `analog → digital → arduino → esp32c3 → pico → display → leds → shift → servo → stepper → sensors → neopixel → inputs → i2c_sensors → oled → ledmodules → buzzer → motor_driver → uln2003 → hx711 → infrared → magnetics → discrete → 基础 match` 的顺序调用各族。**族模块只有在确认类型码属于自己之后才能从 `toks` 里取 token**；不属于自己就返回 `None` 且不能消费任何 token，否则后面所有行的解析都会错位。
