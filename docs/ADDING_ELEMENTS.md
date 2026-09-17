# 新增元件配方 — circuitjs-rs

从 `AGENTS.md` 拆出来的操作指南，只在真要新增/修改元件时查。先读 `AGENTS.md` 的硬性约束和
`ARCHITECTURE.md` 的设计理解。

## 配方

1. **读 Java 源**，确认 dump type、`getPostCount`、`getVoltageSourceCount`、`getInternalNodeCount`、`stamp`、`doStep`、`calculateCurrent`、`stepFinished`、`reset`、`connection`、`hasGroundConnection`、`getCurrentIntoNode`、`dump`/undump、`getEditInfo`、`draw`。
2. **在所属族文件里实现**（见下表），内嵌 `Base`，实现 `Elm` trait。
3. **接进 registry**：`create_ce` 加分支、`OWNED_TYPES` 加类型码、`kind_for_type` 加映射、`construct_element` 加类名（网页端的 Draw 菜单靠它列出元件）。
4. **如果新建族文件**，在 `registry.rs` 顶部的族分发链里加一行。
5. **决定它测不测东西**：元件要显示读数就实现 `Elm::measurement()`（面板的 header 行是 `rows[0]`；只报元件真正算出来的量——原版里从未赋值的字段不要报），数据记录类元件另外实现 `Elm::export_text()`。这一步不是可选的：`tests/measure.rs` 的 `MEASURING` / `NOT_MEASURING` 两张表必须与 `ALL_KINDS` 完全覆盖，新增一个 `ElmKind` 变体就会让 `every_kind_is_classified` 失败，直到在这里做出决定。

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
| `elm/display.rs` | I²C 字符液晶屏 16x2 / 20x4（本仓库新增） |
| `elm/leds.rs` | 多颗 LED 封装在一起的元件：RGB LED、LED 条形图（本仓库新增） |
| `elm/shift.rs` | 74HC595 移位寄存器（本仓库新增，读引脚跳变记录） |
| `elm/servo.rs` | 舵机（本仓库新增，读引脚跳变记录） |
| `elm/stepper.rs` | 双极步进电机、A4988 驱动器（本仓库新增，读引脚跳变记录，驱动器发布自己的输出记录） |
| `elm/sensors.rs` | HC-SR04 超声波测距、DHT22 温湿度（本仓库新增，实现 `PinDevice`，在板子运行固件时当场应答） |

`elm/shift.rs` 里还有 74HC165（同样实现 `PinDevice`）：同一族的两种芯片听板子的方式不同，一个读跳变记录，一个当场应答。

### 族分发契约（重要）

`registry::create_ce` 按 `analog → digital → arduino → display → leds → shift → servo → stepper → sensors → magnetics → discrete → 基础 match` 的顺序调用各族。**族模块只有在确认类型码属于自己之后才能从 `toks` 里取 token**；不属于自己就返回 `None` 且不能消费任何 token，否则后面所有行的解析都会错位。
