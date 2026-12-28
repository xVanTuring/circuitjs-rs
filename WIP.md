Arduino 仿真（AVR 核 + Uno 元件 + 串口控制台 + I²C 总线与 LCD1602 I2C）已合并进 `main`。
后续扩展的现状、候选方向与配方见 **`docs/ARDUINO.md`**。

## 板间串口与第四批元件（直接在 `main` 上，2026-10-01）

| 提交 | 内容 |
|---|---|
| `79dee03` | 板子之间的串口（`crate::uart`）：Uno 的 D1 上画出逐位的帧，字节按 TX 所在节点传给 RX 在同一节点上的板子，波特率差 5% 以内才收；ESP32-C3 的 UART0/1 经 GPIO 矩阵接入 |
| `c7ba674` | Arduino 示例"两块 Uno 串口通信"；示例生成器支持电路里的第二块 Uno（`COMPANIONS`） |
| `a1936af` | KY-023 双轴摇杆（254），在摇杆上按住推向那一点、松开回中、按中心是按下 |
| `2573f80` | 修 AVR PWM：比较匹配在下一个定时器时钟生效，fast PWM 高 `OCR+1` 个时钟、phase correct 高 `2×OCR` 个时钟（原来都少一个）；16 位定时器按 16 位比较 |
| `6cb0f80` | L298N 双 H 桥电机驱动（255），按整个 PWM 周期量占空比，`analogWrite` 调速每步不跳 |
| `b3e3395` | 合并 `parts2`（HX711、红外、BMP280、BH1750） |
| `220b734` | Arduino 示例"摇杆控制直流电机"（摇杆 → Uno → L298N → 直流电机） |
| `164e919` | 28BYJ-48 减速步进电机连同 ULN2003 驱动板（256），Arduino `Stepper` 库测试 |
| `62576f8` | 合并 `pico` |
| `80012c9` | Pico 的 UART 接入板间串口、I²C 主机把事件登记到总线（Uno ↔ Pico 串口、Pico 读 MPU-6050 两个寄存器的测试） |

之后：DS1307 实时时钟（257，CH 停振位、独立的星期计数、56 字节 RAM）；带 AO/DO 的传感器模块（258，MQ-2、土壤湿度、雨滴、火焰、声音、光敏）；单路继电器模块（259）；MAX7219 八位数码管模块（260）；Grove SH1107 128×128 I²C OLED 模块（261）。

下一个空闲 dump type 是 **262**。

最后一次完整验证（`947bf40`，2026-12-26）：核心 1489 个测试、wasm 78 个、clippy 0 警告、语料库 100% 识别、
两个前端 typecheck 与 smoke、Arduino / ESP32 / Pico 示例用各自的 `--check` 可重新生成。`main` 已推送到 `origin/main`。

## Raspberry Pi Pico 仿真：`pico` 分支（2026-10-01 已合并进 `main`）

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

1. ~~接入板间串口与 I²C 主机的 `bus.note(&ev)`~~：合并后在 `main` 上完成（`80012c9`）。
2. core1（M6）。
3. DMA（PIO/SPI 用到的部分）。

## 常用元件：`arduino-parts` 分支（已快进合并进 `main`）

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

1. ~~**DS18B20**（单总线测温，`PinDevice`）~~：已完成，见下面的 `parts` 分支。
2. ~~**SSD1306 OLED**（I²C 只写器件，照 LCD I2C 的配方）~~：已完成，见下面的 `parts` 分支。
3. ~~**TM1637 四位数码管**~~：已完成，见下面的 `parts` 分支。
4. ~~**MAX7219 点阵**~~：已完成，见下面的 `parts` 分支。
5. ~~**蜂鸣器**~~：已完成（2026-10-01，dump type 238），同时修了 Timer2 的预分频表。
   ~~四位七段数码管（多路扫描）~~ 已完成。~~HX711~~、~~红外接收~~：见下面的 `parts2` 分支。

### 未验证 / 待补

- ~~74HC165 用 `shiftIn` 读~~：已测（2026-10-01）。AVR 核心的 `shiftIn` 先拉高时钟再读，读到的每一位都已被移过一次
  （两片级联读出 `4A78` 而不是 `A53C`），与真机一致；Arduino-ESP32 的 `shiftIn` 先读后拉，读出 `A53C`。
- ~~DHT22 库本身~~：已测（2026-10-01，Adafruit DHT sensor library 1.4.7，Uno 与 ESP32 各一组）。
- ~~`avr/cpu.rs` 里有一个 `ROL 1001 010d dddd 1111` 分支，解码的其实是 CALL 的编码空间（真正的 ROL 是 `ADC Rd,Rd`）。328P 固件用不到，没动。~~ 已移除该误解码分支，测试改为验证 `ADC Rd,Rd` 作为 `ROL` 以及 `k16=1` 时的 `CALL`。

## 常用元件第二批：`parts` 分支（从 `main` 的 `b8c5831` 分出，2026-10-01 已合并进 `main`）

dump type 234–239 留给这一批。每个元件一个提交（从旧到新）：

| 元件 | 内容 |
|---|---|
| DS18B20（234） | 单总线测温模块（自带 4.7 kΩ 上拉），`OneWire` 2.3.8 + `DallasTemperature` 4.0.6 真实库测试，含同一总线上两个 |
| SSD1306（235） | I²C OLED 模块 128×64 / 128×32、地址 0x3C / 0x3D；`Elm::display_memory`；`Adafruit_SSD1306` 2.5.17 真实库测试，GDDRAM 逐字节比对 |
| TM1637（236） | 四位数码管模块（自带上拉），第 9 个时钟当场应答；`TM1637Display` 1.2.0 真实库测试 |
| MAX7219（237） | 8×8 点阵模块，按跳变记录回放，DOUT 可级联；`LedControl` 1.0.6 真实库驱动两片级联 |
| 四位七段数码管（239） | 多路扫描、共阴/共阳，32 个 LED 按帧平均；Uno 上手写扫描显示 "12.34" |

蜂鸣器（238）在分支上停下过：`tone(8, 440)` 量到 55 Hz，原因是 `avr/timers.rs` 对 Timer2 用了 Timer0/1 的预分频表。
合并后在 `main` 上修了预分频表（每个 8 位定时器带自己的表，有单元测试），蜂鸣器随之接上。

## 常用元件第三批：`parts2` 分支（从 `main` 的 `2558b8f` 分出，2026-10-01 已合并进 `main`）

dump type 248–252 留给这一批。没有装对应的库，固件测试都是照库或数据手册手写的草图。每个元件一个提交（从旧到新）：

| 元件 | 内容 |
|---|---|
| HX711（248） | 称重传感器放大器连同称重传感器，`PinDevice`，按板子的时钟转换；照 bogde HX711 库 `read()` 手写的草图在 Uno 与 ESP32-C3 上读三种增益、掉电恢复 |
| 红外接收头与遥控器（249，250 不用） | 一个元件：接收头旁边画着 21 键遥控器，在画布上点键发 NEC 帧、按住发重复码；边沿按板子时钟排，不接板子时按仿真时间；手写的 NEC 解码草图测试 |
| BMP280（251） | I²C 0x76 / 0x77（SDO），`I2cTarget`；原始值从编辑框的温度、气压反算，数据手册的 32 位补偿公式算回原值；强制/正常模式按典型转换时间计时；手写 `Wire` 草图测试 |
| BH1750（252） | I²C 0x23 / 0x5C（ADDR），操作码型 `I2cTarget`（上电、掉电、复位、连续/单次 H/H2/L、MTreg）；计数 = 照度 × 1.2 × MTreg / 69；手写 `Wire` 草图测试 |

说明：任务说明里 BH1750 的换算写成"照度 × 1.2 × (69/MTreg)"，数据手册是照度 = 计数 / 1.2 × (69/MTreg)，即计数 = 照度 × 1.2 × MTreg / 69，按手册实现。

## ESP32 仿真：`esp32` 分支（已合并进 `main`）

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
不支持：Wi-Fi/蓝牙、SPI 的 DMA 与从机模式、RMT 接收、I2S、TWAI、加解密加速器、休眠唤醒。
现状、有意偏离、踩过的坑、扩展配方见 **`docs/ESP32.md`**。

最后一次完整验证（合并 `main` 之后）：核心 1127 个测试、wasm 74 个、clippy 0 警告、两个前端 typecheck 与 smoke、
ESP32 示例用 `node scripts/build-esp32-examples.mjs --check` 可重新生成。

### ESP32 下一步候选

1. ~~SPI 主机（GPSPI2）~~：已完成（2026-10-01，`esp32c3/spi2.rs`），SCK/MOSI/CS 逐沿送到引脚，MISO 当场采样；
   固件测试：MOSI→MISO 跳线回环、MISO 悬空、两片 74HC165 级联、两片 74HC595 级联（`tests/esp32c3_parts.rs`）。
2. ~~独立的 WS2812 灯带元件~~：已完成（2026-10-01，`elm/neopixel.rs`，dump type 232），Uno 与 ESP32 上都有
   Adafruit NeoPixel 库的固件测试（`tests/neopixel.rs`）。
3. ~~ESP32-C3 Super Mini 板子元件~~：已完成（2026-10-01，dump type 233），有固件测试（USB 控制台、低电平点亮的 LED、读引脚、保存重载）。
4. ~~ESP32 板子接上 `run_firmware` 与 `PinDevice`~~：已完成（2026-10-01），HC-SR04、DHT22、74HC165 在 ESP32 上
   有固件测试（`tests/esp32c3_parts.rs`）。

## 已修：速度调高时页面卡死

两个前端的动画循环改调 `runFrame`：一帧算满 100 ms 就丢掉剩下的步数（原版 500 ms，见 `docs/DEVIATIONS.md`）。
核心侧是 `Simulator::run_circuit_until`，只在步与步之间检查宿主给的时钟。
