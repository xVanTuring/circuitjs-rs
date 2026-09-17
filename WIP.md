
Arduino 仿真（AVR 核 + Uno 元件 + 串口控制台 + I²C 总线与 LCD1602 I2C）已合并进 `main`。
后续扩展（SSD1306、SH1107、I²C 传感器等）的现状、候选方向与配方见 **`docs/ARDUINO.md`**。

## ESP32 仿真：`esp32` 分支（合并进 `main`）

RV32IMC 核 + ESP32-C3 片上系统 + ESP32-C3-DevKitM-1 元件（dump type 231）。`arduino-cli` 编译的 Arduino-ESP32 3.3.11
固件不用改就能跑：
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

### ESP32 下一步候选

1. **SPI 主机（GPSPI2）**：先像 Uno 一样做回环；有 SPI 从设备元件后再接到总线上。
2. **独立的 WS2812 灯带元件**：板子上的解码器（`elm/esp32c3.rs` 的 `Ws2812`）已经按引脚跳变记录工作，挪成独立元件读
   `pin_trace` 即可，Uno 也能用。
3. **ESP32-C3 Super Mini 板子元件**：新 dump type；芯片模型复用，只是排针布局不同；控制台已经能跟着 USB CDC 走。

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
