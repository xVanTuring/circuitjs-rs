Arduino 仿真（AVR 核 + Uno 元件 + 串口控制台 + I²C 总线与 LCD1602 I2C）已合并进 `main`。
后续扩展的现状、候选方向与配方见 **`docs/ARDUINO.md`**。

## Raspberry Pi Pico 仿真：`pico` 分支（worktree `../circuitjs-rs-pico`，未合并）

ARMv6-M 核 + RP2040 片上系统（bootrom 用 Rust 实现）+ Raspberry Pi Pico 元件（dump type 240，241/242 也留给 Pico）。
`arduino-cli` 编译的 arduino-pico 6.1.0 固件（.uf2 或 .bin）不用改就能跑，M0–M5 已完成：
- GPIO 与引脚中断、`millis`/`delay`、ADC、硬件 PWM、UART（`Serial1`/`Serial2`）；
- `Wire`（I²C LCD）、`SPI`（回环、74HC595）、`EEPROM.commit()`；
- PIO：`Servo`、`tone`、Adafruit NeoPixel；
- USB CDC：默认的 `Serial`（模拟主机枚举并打开串口，控制台跟过去）。

两个前端都能上传 `.uf2`/`.bin`。菜单"电路 → Raspberry Pi Pico"里有一个示例（按钮、LED、电位器、I²C 液晶屏），
`node scripts/build-pico-examples.mjs --check` 可逐字节重新生成。速度：本机约每秒 7500 万条指令（200 MHz 下约 0.74 倍实时），
wasm 约 4500 万条（约 0.44 倍）；`delay` 里的草图靠 `WFE` 快进。
不支持：core1（M6，可选）、DMA、RTC、I²C/SPI 从机、Pico W、RP2350。
现状、有意偏离、踩过的坑、扩展配方见 **`docs/PICO.md`**。

最后一次完整验证（`7ccdba3` 之后）：核心 1284 个测试、wasm 77 个、clippy 0 警告、两个前端 typecheck 与 smoke。

### Pico 下一步

1. **合并 `main` 后接入板间串口**（`State::uart` 的 `UartBus`：UART0/UART1 在功能选择路由到的引脚上收发）与 I²C 主机的
   `bus.note(&ev)`，并加一个 Pico 与 Uno 串口对话的测试（`tests/serial_link.rs` 的帮手）。
2. core1（M6）。
3. DMA（PIO/SPI 用到的部分）。

## 常用元件：`arduino-parts` 分支（已快进合并进 `main`，未推送）

照 Wokwi 元件清单补常用元件。提交（从旧到新）：

| 提交 | 内容 |
|---|---|
| `850ee0c` | LCD 20x4 I2C、RGB LED、LED 条形图、按钮开关菜单项 |
| `1244be3` | 引脚跳变记录（带 CPU 周期戳）；修 AND/OR/EOR 的进位标志 |
| `9f489b6` | 74HC595、舵机、并口 LCD 16x2 / 20x4 |
| `5a94242` | `LiquidCrystal` / `Servo` 真实库测试 |
| `10d8bde` | 双极步进电机、A4988；修跳变记录的两个时序错误 |
| `3257a15` | `Stepper` / `AccelStepper` 库测试；修 SBC/SBCI 的 Z 标志（浮点运算全错）与移位/INC/DEC 的 H 标志 |
| `3e8dc55` | 器件在同一时间步内回应固件（`pin_device.rs`，固件改到所有元件之后运行）；HC-SR04 |
| `1c90a28` | 74HC165（含级联）；修 web-next smoke 两处偶发失败 |
| `466a193` | DHT22 |

最后一次完整验证（`466a193`）：核心 893 个测试、wasm 69 个、clippy 0 警告、两个前端 smoke、语料库 100% 识别。

### 下一步候选（按常用程度）

1. **DS18B20**（单总线测温，`PinDevice`）：按"模块板自带 4.7 kΩ 上拉"来做——放开时 `pin_output` 返回 `PullUp`，电路里也真的接 4.7 kΩ 到 VCC。
   原因见 `docs/ARDUINO.md` §4 候选表里"外部上拉电阻"那一条。
2. **SSD1306 OLED**（I²C 只写器件，照 LCD I2C 的配方）。
3. **TM1637 四位数码管**：可以做成 `PinDevice`，第 9 个时钟拉低 DIO 应答。
4. **MAX7219 点阵**（`LedControl` 用 `shiftOut`，只听不答）。
5. **蜂鸣器**（按跳变记录测频率）、四位七段数码管（多路扫描）、HX711、红外接收（要画布交互）。

### 未验证 / 待补

- 74HC165 用 `shiftIn` 读的方式没测过（只测了"逐位 `digitalRead` 加时钟脉冲"）。
- DHT22 只用照 Adafruit 库算法手写的草图测过，库本身未装：
  `arduino-cli lib install "DHT sensor library" "Adafruit Unified Sensor"`，装好后补一组库 fixture。
- `avr/cpu.rs` 里有一个 `ROL 1001 010d dddd 1111` 分支，解码的其实是 CALL 的编码空间（真正的 ROL 是 `ADC Rd,Rd`）。328P 固件用不到，没动。

## ESP32 仿真：`esp32` 分支（合并进 `main`，未推送）

RV32IMC 核 + ESP32-C3 片上系统 + ESP32-C3-DevKitM-1 元件（dump type 231；原先在分支上用 226，合并时让给了 `main`
上的步进电机）。`arduino-cli` 编译的 Arduino-ESP32 3.3.11 固件不用改就能跑：
- 串口：默认走 UART0；按 "USB CDC On Boot" 打开编译时（XIAO_ESP32C3、ESP32C3 Super Mini 默认如此）走芯片自带的 USB，
  控制台自动跟过去。
- GPIO 与引脚中断、`Preferences`（NVS，重新上电后还在）。
- ADC：`analogRead`、`analogReadMilliVolts`（读回引脚电压，误差 −3.3～+1.5 mV）。
- PWM：`analogWrite`、`ledcFade`。
- 板载 RGB LED（`LED_BUILTIN`、`rgbLedWrite`，经 RMT）。
- `Wire` 驱动 I²C LCD。
- `ESP.restart`、panic 报告与自动重启、中断看门狗与任务看门狗。

两个前端都能上传 `.bin`。菜单"电路 → ESP32"里有一个示例（按钮、LED、I²C 液晶屏、板载 RGB LED），不装工具链也能打开。
不支持：Wi-Fi/蓝牙、SPI 主机、RMT 接收、I2S、TWAI、加解密加速器、休眠唤醒。
现状、有意偏离、踩过的坑、扩展配方见 **`docs/ESP32.md`**。

最后一次完整验证（合并 `main` 之后）：核心 1127 个测试、wasm 74 个、clippy 0 警告、两个前端 typecheck 与 smoke、
ESP32 示例用 `node scripts/build-esp32-examples.mjs --check` 可重新生成。

### ESP32 下一步候选

1. **SPI 主机（GPSPI2）**：先像 Uno 一样做回环；有 SPI 从设备元件后再接到总线上。
2. **独立的 WS2812 灯带元件**：板子上的解码器（`elm/esp32c3.rs` 的 `Ws2812`）已经按引脚跳变记录工作，挪成独立元件读
   `pin_trace` 即可，Uno 也能用。
3. **ESP32-C3 Super Mini 板子元件**：新 dump type；芯片模型复用，只是排针布局不同；控制台已经能跟着 USB CDC 走。
4. ~~ESP32 板子接上 `run_firmware` 与 `PinDevice`~~：已完成（2026-10-01），HC-SR04、DHT22、74HC165 在 ESP32 上
   有固件测试（`tests/esp32c3_parts.rs`）。

## 已修：速度调高时页面卡死

两个前端的动画循环改调 `runFrame`：一帧算满 100 ms 就丢掉剩下的步数（原版 500 ms，见 `docs/DEVIATIONS.md`）。
核心侧是 `Simulator::run_circuit_until`，只在步与步之间检查宿主给的时钟。
