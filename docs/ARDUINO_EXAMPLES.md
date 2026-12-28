# Arduino 示例电路资产 — circuitjs-rs

从 `AGENTS.md` 拆出来的 `assets/arduino/` 维护流程，改示例草图/电路板或新增示例时查。

菜单里那十六个 Arduino 例子（流水灯 / 按钮点灯 / 串口回显 / I2C 液晶屏 / 串口显示到液晶屏 / WS2812 彩虹灯带 / 矩阵键盘 / 旋转编码器 / 两块 Uno 串口通信 / 摇杆控制直流电机 / MAX7219 八位数码管计数器 / SH1107 128×128 方形 OLED / SSD1306 OLED 图形演示 / TM1637 四位数码管时钟 / 电位器控制舵机 / DHT22 温湿度计）是**本仓库自己的资产**，不在原版 330 个电路里：

```
assets/arduino/<name>.ino               草图（手写，唯一的事实来源）
assets/arduino/board.txt                它运行的电路板：Uno 元件（固件处留 "-"）+ 六个 LED + 一个按钮
assets/arduino/board-lcd.txt            LCD 例子自己的电路板：Uno + A4/A5 上的 LCD1602 I2C + 5 V 电源
assets/arduino/board-serial-lcd.txt     serial-lcd 的电路板：board-lcd.txt 再加 A0 到地的一个按钮开关（松手弹起）
assets/arduino/board-neopixel.txt       neopixel-rainbow 的电路板：Uno（每步 32000 周期）+ D6 上的 8 颗 WS2812 灯带 + 5 V 电源
assets/arduino/board-keypad.txt         keypad-serial 的电路板：Uno + 4×4 键盘，R1..R4 经标签接 D9..D6、C1..C4 接 D5..D2
assets/arduino/board-encoder.txt        encoder-serial 的电路板：Uno + KY-040 编码器，CLK/DT/SW 经标签接 D2/D3/D4，+ 接 5 V 电源
assets/arduino/board-serial-link.txt    serial-link 的电路板：两块 Uno（固件处都留 "-"），左边的 D1 经标签 LINK 接右边的 D0，右边带 board.txt 那六个 LED
assets/arduino/board-joystick-motor.txt joystick-motor 的电路板：Uno + 双轴摇杆（VRy 经标签接 A1，5 V 电源）+ L298N（ENA/IN1/IN2 经标签接 D9/D8/D7，12 V 电源）+ OUT1–OUT2 上的直流电机
assets/arduino/serial-link-rx.ino       serial-link 右边那块 Uno 的草图（COMPANIONS 里登记，不单独成例子）
assets/arduino/<name>.txt               生成物：board.txt 把固件塞进 Uno 那一行 —— 提交进仓库
```

**改了 `.ino` 或 `board.txt` 之后必须重新生成**（`--check` 只比对不写，用来发现过期）：

```bash
arduino-cli lib install "LiquidCrystal_I2C@2.0.0"  # lcd-hello、serial-lcd 需要，只装一次
node scripts/build-arduino-examples.mjs            # 需要 arduino-cli
node scripts/build-arduino-examples.mjs --check
```

生成物**故意提交**（同 `tests/fixtures/*.hex`）：没有工具链的人也要能打开例子，两个前端是直接从 `public/circuits/` 里取这些文件的。新增一个例子要动三处：`EXAMPLES`（`scripts/sync-assets.mjs`，菜单名与复制名都在那儿）、`SKETCHES`（生成器；不用 `board.txt` 的话再在 `BOARDS` 里写上它的电路板；电路板里有第二块 Uno 的话，在 `COMPANIONS` 里写上它的草图，固件按 Uno 行出现的顺序填进去）、以及 `web-next/src/lib/circuit-zh.ts` 里的中文名（漏了 web-next 的 smoke 会报"每一行电路名都必须含非 ASCII 字符"）。

`sync-assets.mjs` 现在把原版的 330 个电路和本仓库的例子一起复制进每个前端的 `public/`，并把 `+Arduino`、`+ESP32` 两个分组追加到生成的 `setuplist.txt` 末尾；原版检查缺失时例子照样复制，菜单里就只剩它们。例子集合在 `sync-assets.mjs` 的 `EXAMPLE_SETS` 里，每组有自己的目录、文件名前缀、菜单分组名和生成脚本。ESP32-C3 的例子（`assets/esp32/`，`scripts/build-esp32-examples.mjs`）的维护见 `docs/ESP32.md` §5。

行为由 `crates/circuit-core/tests/arduino_examples.rs` 钉住（LED 依次点亮、按钮跟随、串口回显、LCD 问候并数秒、串口文字上屏并换行上卷且按钮清屏、另一块板经串口发来的数字点亮对应 LED 且去掉标签就不亮、摇杆推上全速正转推下一半反转 58% 松开停止驱动，外加"没有坏连接"），所以例子不是文档，是交付物的一部分。

**每步周期数**：`board.txt` 是每步 8000 周期；`board-lcd.txt` 与 `board-serial-lcd.txt` 是 65536，因为 `LiquidCrystal_I2C` 的 `init()` 先等 1.05 秒——按 8000 算要 2100 步黑屏。浏览器里实测 65536 时约每秒 130 步，固件跑到真机速度的一半左右，上电约 2 秒后出字。它在 debug 下测试也更慢（固件 1 秒约要 13 秒），所以 LCD 例子的测试检查点要少而稳：先逐步实测跳变点，再把断言放在远离跳变的位置。

**`serial-lcd` 的按钮**：电路里是按钮开关（momentary），鼠标按住时闭合、松开弹起。浏览器里按下和松开可能只隔一帧（每步 65536 周期时约 4 ms 固件时间），所以草图的消抖是"看到变化立即生效、随后 30 ms 内的变化不理"，而不是"要稳定 N 毫秒才生效"；测试里有一条只按住一个时间步的点击。
