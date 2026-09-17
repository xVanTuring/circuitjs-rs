Arduino 仿真（AVR 核 + Uno 元件 + 串口控制台 + I²C 总线与 LCD1602 I2C）已合并进 `main`。
后续扩展的现状、候选方向与配方见 **`docs/ARDUINO.md`**。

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
4. **ESP32 板子接上 `run_firmware` 与 `PinDevice`**：`main` 上 Uno 的固件改到所有元件之后运行，HC-SR04、DHT22、74HC165
   在同一时间步内应答固件；ESP32 板子还在自己的 `step_finished` 里跑固件，这几个器件接到 ESP32 上时不会当场应答，
   也没有测试过。合并时只补了 `PinDrive::PullDown`（ESP32 才有的片内下拉）在这些新代码里的处理。

## 待办：速度调高时页面卡死（`main` 就有，暂缓）

**现象**：把"模拟速度"滑块调高（Arduino 电路上遇到过），整个页面卡住，点击和重绘都没有反应。

**原因**：
- 两个前端都在浏览器主线程的 `requestAnimationFrame` 里调用 `sim.run(elapsed)`（`web-next/src/lib/session.svelte.ts`
  的 `advance`、`web/src/ui.ts` 的 `frame`），没有用 Web Worker。一帧没算完，页面就无法响应。
- 每帧的步数由 `crates/circuit-wasm/src/session.rs` 的 `iteration_budget` 提前算好
  （`已过去毫秒数 / 1000 × 160 × iterCount`），跑的过程中不看时钟。前端把已过去时间最多算作 100 ms。
- 滑块最大 260 时 `iterCount ≈ 399`，每秒要求约 64 000 步。一帧算慢后，下一帧的已过去时间到 100 ms 上限，
  每帧都要约 6 400 步；机器跟不上时一帧要几秒，看起来就是卡死。
- 原版在每步之后看时钟，一帧超过 500 ms 就停（`CirSim.java` 的 `runCircuit`：`tm-lastFrameTime > 500`），
  机器跟不上时只是模拟变慢。移植时丢了这个保护，`docs/DEVIATIONS.md` 也没有记录。
- ESP32 固件一直计算时每步更耗时，更容易碰到。

**可选方案**：
1. （推荐）在 `circuit-wasm` 的 `Session::run` 里把这一帧的步数分小段交给 `run_circuit`，段与段之间用浏览器时钟检查，
   超过上限就丢掉这一帧剩下的步数。`circuit-core` 不动、不加依赖。改动小。
2. 把模拟移到 Web Worker：页面永不被挡住，但绘制、编辑、选中、示波器都直接调用同一个 `Session`，
   要全部改成跨线程消息或共享内存（共享内存还要求服务器加 COOP/COEP 响应头）。改动很大。

**还没定的**：上限用原版的 500 ms（页面每秒只刷新约 2 次），还是更短的 50 ms（和原版不同，要记进偏离清单）。
修的时候从 `main` 新开分支。
