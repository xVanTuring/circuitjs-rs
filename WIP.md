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
