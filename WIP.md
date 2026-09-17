
Arduino 仿真（AVR 核 + Uno 元件 + 串口控制台 + I²C 总线与 LCD1602 I2C）已合并进 `main`。
后续扩展（SSD1306、SH1107、I²C 传感器等）的现状、候选方向与配方见 **`docs/ARDUINO.md`**。

ESP32 仿真（RV32IMC 核 + ESP32-C3 片上系统 + ESP32-C3-DevKitM-1 元件，dump type 226）在 `esp32` 分支进行中。
已能跑 `arduino-cli` 编译的 Arduino-ESP32 3.3.11 固件：串口、GPIO 与中断、NVS、ADC、LEDC PWM、RMT（板载 RGB LED，
即 `LED_BUILTIN`）、`Wire` 驱动 I²C LCD。现状、有意偏离、踩过的坑、扩展配方见 **`docs/ESP32.md`**。
两个前端都能上传 `.bin`；typecheck 与两套 smoke 已通过（web-next 的 smoke 含一条 ESP32-C3 上传与串口回显）。
菜单"电路 → ESP32"里有一个示例（按钮、LED、I²C 液晶屏、板载 RGB LED），不装工具链也能直接打开。
