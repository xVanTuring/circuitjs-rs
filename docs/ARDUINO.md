# Arduino 仿真 — circuitjs-rs

Arduino 这条线（AVR 核、Uno 元件、串口控制台、I²C 总线与挂在上面的显示模块）的专题文档：
**现状、有意偏离、踩过的坑、往后怎么扩展**。要加外设、加总线器件、加示例，从这里开始。

与其他文档的分工：`docs/TECHNICAL.md` 是状态与保真取舍摘要，`ARCHITECTURE.md` 讲为什么这样分层，
`docs/ARDUINO_EXAMPLES.md` 专讲 `assets/arduino/` 示例电路的维护流程。本文是实现向的细节，
加了东西之后三处都要同步。

`../circuitjs1/`（Java 原版，只读）**没有任何 Arduino/AVR 代码**——这块是纯新增，
规范来源是 AVR 指令集手册 + ATmega328P 数据手册 + Arduino core 源码 + `avr-libc` 头文件 +
所用器件的数据手册，不是 Java 移植。

---

## 0. 验证命令

```bash
cd /Users/xvan/agents-home/circuitjs/circuitjs-rs

cargo test -p circuit-core          # 期望：全绿（`947bf40`：1489 个测试）
cargo test -p circuit-wasm          # 期望：78 passed
cargo clippy --workspace --all-targets   # 期望：0 warning

# 语料库（330 个示例电路）必须保持 100% 识别
cargo run --release -p circuit-core --example corpus_report
# 期望：element lines 8897 (0 skipped, 100.0% recognised)；unported dump types 为空

# 示例电路与草图是否同步（需要 arduino-cli 与 LiquidCrystal_I2C 库）
node scripts/build-arduino-examples.mjs --check
```

改了 `crates/` 之后**必须重建 wasm**，否则两个前端跑的还是旧核心：

```bash
wasm-pack build crates/circuit-wasm --target web --out-dir ../../web/pkg
```

前端验收（改核心或改前端后**两个都要绿**）：

```bash
cd web && npm run smoke          # 参考前端，行为契约
cd web-next && npm run smoke     # 新前端，新能力验收
```

debug 模式下 CPU 模拟很慢（固件跑 1 秒约要 13 秒），所以固件时间长的测试（`tests/display.rs`、
`tests/arduino_examples.rs`）各要 20–35 秒，属正常。

---

## 1. 现状

| 层 | 文件 | 内容 |
|---|---|---|
| AVR 核 | `crates/circuit-core/src/avr/`（13 文件） | 指令集、数据空间、HEX/base64、中断、定时器、ADC、外部中断、EEPROM、USART、SPI、TWI、输入捕获、带周期戳的引脚变化日志 |
| Uno 元件 | `crates/circuit-core/src/elm/arduino.rs` | 排针、GPIO 桥、固件载体、dump/undump、A4/A5 的 I²C 接入、发布引脚跳变 |
| I²C 总线 | `crates/circuit-core/src/i2c.rs` | 元件之间的事务级总线：登记、快照、路由；挂在 `State` 上 |
| 引脚跳变 | `crates/circuit-core/src/pin_trace.rs` | 板子把一个时间步内每个引脚的跳变（带 CPU 周期戳）交给接在同一节点上的元件；挂在 `State` 上 |
| 当场应答 | `crates/circuit-core/src/pin_device.rs` | 反方向：板子运行固件时把引脚变化当场交给接在同一节点上的器件模型（`PinDevice`），器件在同一时间步内把电平送回输入寄存器 |
| 传感器 | `crates/circuit-core/src/elm/sensors.rs` | HC-SR04 超声波测距（**228**）：TRIG 触发后按距离回送 ECHO 脉冲，`pulseIn` 当场量到；DHT22 温湿度（**230**）：起始信号之后按数据手册时序回送 40 位；DS18B20 单总线测温（**234**）：复位/存在脉冲、ROM 命令含搜索、按分辨率计时的转换、带 CRC 的暂存器 |
| 称重 | `crates/circuit-core/src/elm/hx711.rs` | HX711 称重传感器放大器连同称重传感器（**248**）：按板子的时钟每 100 ms 转换一次，DOUT 拉低表示就绪，PD_SCK 上升沿移出 24 位，多出的 1–3 个脉冲选下一次的通道与增益，PD_SCK 持续高电平超过 60 µs 掉电 |
| 红外 | `crates/circuit-core/src/elm/infrared.rs` | 红外接收头连同 21 键遥控器（**249**）：在画布上按遥控器的键，接收头的 OUT 按 NEC 协议输出（按住时每 108 ms 一个重复码），边沿按板子的时钟排 |
| 红外测试 | `crates/circuit-core/tests/infrared.rs` | 4 个：手写的 NEC 解码草图（INT0 + `micros()`）读出三次按键与两个重复码（每步 65536 / 8000 周期、两种元件顺序）、编辑框里的地址与连点两键、不接板子时按仿真时间输出、无电源 |
| 显示元件 | `crates/circuit-core/src/elm/display.rs` | HD44780 控制器 + PCF8574 转接板 + A00 字库 + LCD 16x2 / 20x4 I2C 元件（dump type **218** / **219**） |
| OLED | `crates/circuit-core/src/elm/oled.rs` | SSD1306 控制器 + 128×64 / 128×32 I2C 模块（**235**），以及 Grove SH1107 128×128 I2C 模块（**261**），均支持地址 0x3C / 0x3D |
| LED 显示模块 | `crates/circuit-core/src/elm/ledmodules.rs` | 带驱动芯片的 LED 显示模块：TM1637 四位数码管（**236**），当场应答第 9 个时钟的 ACK；MAX7219 8×8 点阵（**237**）与 MAX7219 八位数码管（**260**），按跳变记录回放输入，发布 DOUT 供级联 |
| LED 封装 | `crates/circuit-core/src/elm/leds.rs` | RGB LED（**220**）、10 段 LED 条形图（**221**）、四位七段数码管（**239**，多路扫描，共阴/共阳）；每个通道一个 `Diode`，亮度按帧平均 |
| 移位寄存器 | `crates/circuit-core/src/elm/shift.rs` | 74HC595（**222**）：按跳变记录回放输入，发布自己的输出供级联；74HC165（**229**）：当场应答，时钟沿后固件立刻读到下一位，级联经"只有器件的网络"传递 |
| 舵机 | `crates/circuit-core/src/elm/servo.rs` | 舵机（**223**）：按跳变记录测脉宽，按 `Servo` 库默认范围换算角度 |
| 并口 LCD | `crates/circuit-core/src/elm/display.rs` | LCD 16x2 / 20x4 并口版（**224** / **225**）：E 下降沿锁存，四位/八位接口 |
| 步进电机 | `crates/circuit-core/src/elm/stepper.rs` | 双极步进电机（**226**）：按线圈通电顺序半步转动；A4988 驱动器（**227**）：数 STEP 上升沿，发布自己的输出记录供电机回放 |
| e2e 测试 | `crates/circuit-core/tests/arduino.rs` | 16 个：10 组 `arduino-cli` 固件（含引脚跳变记录、浮点运算）+ 3 段手写汇编 + 空板/上传等 |
| 显示测试 | `crates/circuit-core/tests/display.rs` | 14 个：I2C 模块的接线/供电/地址/往返 + 三段固件全链路（手写汇编字节表，每步 80 周期；`LiquidCrystal_I2C` 真实库驱动 16x2 与 20x4，每步 65536 周期）；并口模块的 E 下降沿锁存、无电源、手写 4 位协议的固件（1 µs 的 E 脉冲，两种元件顺序），以及 `LiquidCrystal` 真实库驱动 16x2 与 20x4 |
| OLED 测试 | `crates/circuit-core/tests/oled.rs` | 5 个：Adafruit SSD1306 2.5.17 + GFX 1.12.6 + BusIO 1.17.4 真实库画边框、单点、实心矩形和 5×7 字体的 "Hi"，GDDRAM 与手算的 1024 字节逐字节比对（每步 65536 周期两种元件顺序、每步 8000 周期），屏上方向正确；反显、`dim`、关显示；地址不对或没电时什么也不显示；SH1107 128×128 I2C 页寻址与纵向寻址写屏、反显、DC-DC 关断、关显示、地址切换（0x3C↔0x3D）、无电源复位与存盘往返 |
| LED 显示模块测试 | `crates/circuit-core/tests/ledmodules.rs` | 6 个：TM1637 1.2.0（`TM1637Display`）真实库依次显示 1234（亮度 7）、15:30（带冒号、亮度 2）、−12、关显示及无电源；LedControl 1.0.6 真实库驱动两片级联的 MAX7219 点阵以及 MAX7219 八位数码管级联点阵（比对两片寄存器与 DOUT 传递）；逻辑输入驱动八位数码管的 Code B 译码、小数点、显示测试、关断、无电源与存盘往返 |
| LED 测试 | `crates/circuit-core/tests/leds.rs` | 8 个：共阴/共阳接法、按帧平均亮度、条形图分段，以及 Uno 上 `analogWrite` 调光的固件全链路；四位七段数码管共阴、共阳各点亮一位的 "1"（约 13 mA 一段），以及 Uno 上手写多路扫描显示 "12.34"（每步 8000 周期） |
| 移位寄存器测试 | `crates/circuit-core/tests/shift.rs` | 7 个：595 手动拨时钟（移位、锁存、OE、MR、无电源）、两时钟并联、Uno `shiftOut` 驱动两片级联（四种元件顺序）；165 手动装入与移出、无电源、Uno 读两片级联（四种元件顺序，读出 `A53C`） |
| 舵机测试 | `crates/circuit-core/tests/servo.rs` | 4 个：方波源、无电源、Uno 手写脉冲（按跳变记录计时）、`Servo` 真实库的 `write(0/90/180)` |
| 步进电机测试 | `crates/circuit-core/tests/stepper.rs` | 10 个（含 `Stepper` 与 `AccelStepper` 真实库，后者对加减速的到达时间下断言）：逻辑输入逐根拨线圈（半步、整步、断电保持、转满一圈）、线圈电流；逻辑输入拨 A4988（整步/半步/1/4 步、ENABLE 高时继续计数、无 VMOT、RESET 悬空）；Uno 经 A4988 转一圈再退 50 步（每步 65536 周期、四种元件顺序，以及每步 8000 周期）；Uno 直接按 `Stepper` 库的四线顺序驱动（两种元件顺序）。每一步都断言电机与驱动器的计数完全相等 |
| 传感器测试 | `crates/circuit-core/tests/sensors.rs` | 11 个：Uno 用 `pulseIn` 测 HC-SR04 回波（每步 65536 / 8000 周期、两种元件顺序，读数 5769–5770 µs）、运行中改距离、逻辑输入触发（按仿真时间回送）、无电源；Uno 照 Adafruit DHT 库的算法读 DHT22（同样排列步长与顺序，读出 `24.0 40.0`）、改成 −12.3 °C / 65.5%、无电源时读取失败；OneWire 2.3.8 + DallasTemperature 4.0.6 真实库读 DS18B20（每步 65536 / 8000 周期、两种元件顺序：找到 1 个、外部供电、12 位，ROM 与 CRC，上电读数 −127，12 位转换约 627 ms 后读出 23.5625，改成 9 位后约 80 ms 读出 23.5）、同一总线上两个 DS18B20 按搜索顺序编号、运行中改温度、无电源时找不到 |
| 称重测试 | `crates/circuit-core/tests/hx711.rs` | 4 个：照 bogde HX711 库的 `read()` 手写的草图（库没有安装）：上电约 400 ms 后第一次读数、A128 / A64 / B32 三种增益（428000 / 214000 / 0）、掉电后 DOUT 为高、恢复后约 400 ms 读到 A128（芯片复位，不管草图上次要的是 B32）、之后又按上次的脉冲数回到 B32（每步 65536 / 8000 周期、两种元件顺序）；运行中改成 −25 g 读出 −2500（24 位补码的符号扩展）；无电源时一直不就绪；不接板子时 DOUT 为高。`tests/esp32c3_parts.rs` 里另有一个 ESP32-C3 的测试（库在 ESP32 上用的 `shiftInSlow`） |
| fixture | `crates/circuit-core/tests/fixtures/` | 35 组 `arduino-cli` 固件（blink / adc / interrupts / eeprom / serial / spi / capture / twi / liquidcrystal_i2c / liquidcrystal_i2c_2004 / rgb_led / pin_trace / shift595 / servo_pulse / lcd4bit / liquidcrystal_1602 / liquidcrystal_2004 / servo_lib / a4988 / stepper_coils / stepper_lib / accelstepper / float / hcsr04 / hc165 / dht22 / ds18b20 / ssd1306 / tm1637 / max7219 / sevseg4 / hx711 / ir_nec / bmp280 / bh1750）+ 1 段手写汇编（lcd_i2c） |
| 宿主 API | `crates/circuit-wasm/src/{session,lib}.rs` | 上传/固件信息/串口收发/EEPROM |
| 示例电路 | `assets/arduino/` | 5 个能直接从菜单打开的例子（流水灯 / 按钮点灯 / 串口回显 / I2C 液晶屏 / 串口显示到液晶屏）+ 生成器 + 行为测试 |
| 串口控制台 | `web-next/…/SerialConsole.svelte`、`web/src/serial-console.ts` | 两个前端各一套，同一对核心接口 |

### 已实现

**指令集（`step()`）**：AVR 全部常用指令，含 `LDD/STD`（6 位位移）、`LPM/ELPM`、`MUL` 族、
跳过类（`CPSE/SBRC/SBRS/SBIC/SBIS`）、`IJMP/ICALL`、`JMP/CALL`、`XCH/LAS/LAC/LAT`。
`SLEEP`/`WDR` 只消耗周期（无电源状态与看门狗）；`DES` 等 328P 未定义的编码当 nop
（擦除后的 flash `0xFFFF` 也走这条，所以未写的 flash 无害）。

**时间与中断模型**：`run(budget)` 循环，取向量前每指令检查；向量字地址 `= 2 * _VECTOR(n)`
（`TIMER0_OVF` = `_VECTOR(16)` → 字 0x20，已用 `avr-gcc` 链接产物核对）。中断是**电平式**：
外设给 `flag && enable`，核心取最小向量号，进入向量时清掉"提出请求的那个标志"。
响应中断的 4 个周期和普通指令一样计入 `cycles`，外设也照常推进（数据手册 §6.7.1）。

**引脚变化日志（`avr/pins.rs`）**：写 `DDRx`/`PORTx`/`TCCRnA` 之后，以及定时器比较输出翻转之后，
核心检查三个端口对外呈现的状态（方向字节 + 电平字节，电平取 `pin_level`，即 PORT 位或接管了引脚的比较输出），
有变化就记一条 `PortChange`，带周期戳 `cycle_stamp()`（从构造起累计，复位不回零）。只在这两处检查，
引脚不动时没有开销。宿主用 `take_pin_changes()` 取走；没人取时最多保留 65536 条，满了丢掉较旧的一半。

**引脚跳变分发（`pin_trace.rs`）**：写法照 I²C 总线，按节点进行。
- **关注 / 声明 / 发布 / 读取**：接收方每步在 `start_iteration` 里 `watch(node)`；发布方在 `start_iteration` 里
  `announce(node)`（表示"我每步都会发布这个节点的记录"），跑完之后（板子在 `run_firmware` 里，其他发布方在 `step_finished` 里）给被关注的节点 `publish` 一份
  `PinTrace`：本步开始时的状态（`PinDrive`：Low / High / PullUp / Released）、之后每次跳变与周期戳、`hz`。
  接收方用 `read(node, &mut cursor)` 读取——**不删除**，每个接收方自己记游标，所以一个网络上可以有多个接收者
  （两片 595 共用时钟线）。记录保留到发布后第二步开始时。
- **节点分组**：标签节点（207）在 `stamp` 里 `join` 端点和标签节点，两者按一组处理——原版的标签节点不合并节点号，
  而是用 0 V 电压源相连，不分组的话跳变记录过不了标签。重新分析电路时全部清空（节点号会重排）。
- **接收端帮手 `LogicInputs`**：把一个元件的若干逻辑输入合并成按周期排序的变化序列。有记录的输入按记录回放，
  其余输入读节点电压（本步解出的电压在整步内成立，排在本步最前）。不同发布方的记录覆盖的时间段可能不同
  （元件顺序导致晚一两步），所以只放行**所有有记录的输入都已覆盖到**的部分，其余留到下一步；被声明但还没收到
  记录的输入同样压住其他输入。一个输入连续 `TRACE_GRACE_STEPS`（2）步没收到记录且未被声明，就退回读电压。
- **发布端帮手 `OutputTraces`**：元件把自己输出的变化连同周期记下来，按回放到的时间段发布，下游器件可以接着回放（595 级联、A4988 → 电机）。
  因电压而起的变化（例如电源接通）没有周期戳，记在"回放已经推进到的周期"，这一步还没有跳变时就是时间段开头；
  输入全部读电压、没有时间段可发布时用 `discard` 丢掉，不让变化越攒越多。
- **晚一步读到的记录**：记录开头引脚不驱动节点（`PullUp`/`Released`）时，按"记录开始那一步"的电压读，不按本步的电压
  （本步的解已经是板子改完引脚之后的样子）。`read_with_step` 给出记录发布时的步号，`LogicInputs` 保留最近两步的读数。
- Uno 声明全部 20 个 I/O 引脚；`PullUp`/`Released` 表示引脚不决定节点电平，接收方这段时间读节点电压。

**定时器 0/1/2**：预分频（CS=6/7 视为停）、normal/CTC/fast PWM/phase correct、TOP = 0xFF / OCRnA / ICR1、
比较输出脚 D5/D6/D9/D10/D11/D3、16 位寄存器高字节暂存、`TIFR` 写 1 清零、写 CS 重置预分频相位。
PWM 引脚电平由**计数位置推导**（`pwm_pin`），所以中途改 `TCNT`/`OCR` 不会翻转反。比较匹配在计数等于 `OCR` 的下一个
定时器时钟才改引脚（数据手册 15.7.3/15.7.4）：fast PWM 一个周期高 `OCR + 1` 个时钟（`OCR = 0` 仍有一个时钟宽的尖脉冲），
phase correct 高 `2 × OCR` 个时钟、占空比正好 `OCR / 255`（phase correct 要看计数方向）。Arduino 的 `analogWrite()`
在 D3/D9/D10/D11 用 phase correct，在 D5/D6 用 fast PWM。16 位定时器按完整 16 位比较，不再截成 8 位。

**输入捕获（Timer1）**：ICP1 = PB0 = **D8**，`ICES1` 选边沿，捕获把 `TCNT1` 抄进 `ICR1` 并置
`TIFR1` 的 bit 5（`ICF1`），向量 10 由此上线。边沿检测复用 `sync_pins` 的"新旧整字节异或"（同 PCINT）。
噪声消除器 `ICNC1` 不建模——本核一个时间步只采一次引脚，比它滤的四次采样粗得多，没有东西可滤。

**ADC**：`ADMUX/ADCSRA/ADCSRB/ADCL/ADCH/DIDR0`（0x7C/0x7A/0x7B/0x78/0x79/0x7E），向量 21。
转换在**开始时**锁存（起始周期、采样保持电压、参考源、`ADLAR`），13 个 ADC 时钟后完成，
`ADSC` 清零、结果入 `ADCL/ADCH`、`ADIF` 置位。参考源：AREF 引脚 / AVcc / 内部 1.1 V；
通道 0..7、8（片内温度，固定 25 ℃ 标称值）、14（bandgap 自测）、15（GND）。`ADIF` 写 1 清零；
转换中写 `ADSC` 被忽略；`ADLAR` 左对齐；结果饱和到 1023；参考源 <0.05 V 不转换。

**外部/引脚变化中断**：`EICRA` 0x69、`EIMSK` 0x3D、`EIFR` 0x3C、`PCICR` 0x68、`PCIFR` 0x3B、
`PCMSK[3]` = 0x6B/0x6C/0x6D；向量 1/2（INT0/INT1）、3/4/5（PCINT0-2）。
边沿在 `sync_pins` 里检测（新旧字节异或）。`PCMSK` 门控标志、`PCIE` 门控中断；
INT 的 `ISCn` 四模式，其中 **`ISCn=0`（低电平）没有标志位**，请求就是引脚电平，
清 `EIFR` 无效，只有 ISR 改变引脚才解除。`EIFR`/`PCIFR` 写 1 清零。

**EEPROM**：`EECR` 0x3F、`EEDR` 0x40、`EEARL/H` 0x41/0x42，1024 字节（`Avr::eeprom()`）。
读：写 `EERE` → 立即装载 `EEDR`（硬件清 `EERE`）。写：`EEMPE` 开 4 周期窗口，窗口内 `EEPE`
才启动，否则什么也不做；写入耗时 3.4 ms（EPM=00 原子擦写）/ 1.8 ms（其余），`EEPE` 全程置位
（`while (EECR & (1<<EEPE))` 会真的等）。`EE_READY`（向量 22）是**电平**：空闲且 `EERIE` 就一直请求。
内容跨 `reset_cpu()` 保留（只中止在途写入）；`EEARH` 只保留 2 位地址。

**USART0**：`UCSR0A/B/C` 0xC0/0xC1/0xC2、`UBRR0L/H` 0xC4/0xC5、`UDR0` 0xC6；
向量 18/19/20（RX / UDRE / TX）。发送器**两级深**：写 `UDR0` 立刻交给移位寄存器并置 `UDRE0`，
所以第三个字节会被丢（这就是 `HardwareSerial` 第一字节走快路径、其余靠 UDRE 中断的原因）。
一帧 10 位、每位 `16*(UBRR0+1)` 周期（`U2X0` 则 8），位数由 `UCSR0C`/`UCSR0B` 解出（5..9 数据位、
奇偶、1/2 停止位）。`UCSR0A` 基本只读（`U2X0`/`MPCM0` 可写，`TXC0` 写 1 清零，
内核那句 `*_ucsra = (*_ucsra & (U2X0|MPCM0)) | TXC0` 不会破坏 `UDRE0`/`RXC0`）。
`TXEN0` 关不发、`RXEN0` 关不收；`RXC0` 由程序读 `UDR0` 清除。
宿主侧：`Avr::take_serial()` 排空打印、`serial_write_in()` 喂输入。
**引脚上的串口**：发送器打开时接管 TxD（D1，数据手册 20.6：输出、空闲为高），每一帧的起始位、数据位（低位在前）、
奇偶位、停止位按位周期写进引脚变化日志，所以 D1 的电压和跳变记录就是真实的串口波形；接收器打开时 RxD（D0）
变成输入（`Avr::pin_ddr` 给出这两个覆盖后的方向）。字节本身走 `crate::uart` 的字节级总线：板子每发完一个字节，
就按 D1 所在的节点（经标签的 `join` 规范化）贴到 `State::uart`；运行前按 D0 所在的节点取回别人发来的字节，
波特率相差 5% 以内才收下（否则计为帧错误，信息面板显示），喂进接收队列。控制台照旧看到全部打印。
测试 `tests/serial_link.rs`：两块 Uno 互发（两种元件顺序）、波特率不一致、没接线、D1 上的波形逐位对得上。

**SPI（主模式）**：`SPCR` 0x4C、`SPSR` 0x4D、`SPDR` 0x4E，向量 17。
写 `SPDR` 启动一次 8 位传输（`SPE` 且 `MSTR`），divider 表 4/16/64/128 再按 `SPI2X` 减半，
一次传输 8 个 SCK 周期；忙时写 `SPDR` 撞车 → `WCOL`，字节丢弃；写 `SPDR` 清 `SPIF`；
**读 `SPSR` 再读 `SPDR`** 也清 `SPIF`（`SPI.transfer()` 的忙等就靠这条）。
**移位寄存器的输入就是它自己的输出**（台面 MOSI-MISO 短接）：模型没有从设备，引脚电平在可用时间步长
下又是过期的（默认分频下一次传输 32 周期 vs 5 µs 一步），回环是唯一能让"主设备发出的字节"被观察到的接法。
`SS` 拉低清 `MSTR` 这条不建模。

**TWI（主模式）**：`TWBR` 0xB8、`TWSR` 0xB9、`TWAR` 0xBA、`TWDR` 0xBB、`TWCR` 0xBC、`TWAMR` 0xBD，向量 24。
写 `TWCR` 的 `TWINT` 既是"清标志"也是"下一条命令"：`TWSTA` 发 START、`TWSTO` 发 STOP、
都没有就把 `TWDR` 移出去（地址则按最低位分读写），SLA+R 之后的下一条命令是收一个字节。
一个 SCL 周期 = `16 + 2*TWBR*4^TWPS` 个 CPU 周期（数据手册的位速率公式反过来读，所以不需要 `F_CPU`），
START/STOP 各 1 个周期、一个字节 9 个。**模型不编造从设备，也不驱动引脚**：谁在总线上由元件每步
交进来的快照决定（`set_twi_bus`），做了什么由 `take_twi_traffic` 交出去，核心不知道节点和元件的存在。
空总线时每个地址字节都被 NACK，`TWSR` 报 `TW_MT_SLA_NACK` 0x20 / `TW_MR_SLA_NACK` 0x48，
于是 `Wire.endTransmission()` 返回 2（"地址发出去收到 NACK"）——这正是芯片不在时固件看到的东西。
有从设备应答时 ACK 那半边状态码才可达（0x18 / 0x28 / 0x40 / 0x50）；应答了地址的从设备一定接受随后的
数据字节，本仿真器里的器件都没有中途拒收的能力。`TWAR`/`TWAMR` 只存不用（没有从角色），
`TWWC` 恒 0，仲裁丢失不建模（只有一个主设备）。**STOP 完成后不置 `TWINT`**（数据手册明说）：置了会让
`Wire` 的中断在它自己的 `twi_stop()` 里反复重入，控制台一个字都出不来。

**I²C 总线（`i2c.rs`）**：把 I²C 抬到**事务级**——SDA/SCL 在本仿真器里载不动这个协议
（Uno 每个时间步才跑一次核心，TWI 不驱动引脚，100 kHz 下一个 SCL 周期 160 周期 = 两步）。
从设备在 `start_iteration` 按自己两个端点的**节点**登记（`attach`，返回稳定句柄 `I2cSeat`），
主设备在 `step_finished` 取快照（`snapshot`，ACK 只看这个），跑完把事件流交回 `deliver` 路由给
被寻址的从设备；"当前在和谁通信"记在总线上，跨 `deliver` 调用保持（一个事务会跨很多个时间步）。
`sim.rs` 每步开头调 `begin_step`，没有再登记的从设备（元件被删了）随即掉线。
接线仍然决定一切；放弃的是电气层（无电容/拉伸/仲裁/位时序）。
读有两种：排队（`set_readable`，PCF8574 这类无寄存器器件）和器件模型（`set_target`，实现 `I2cTarget`）。
主设备每产生一个事件都告诉快照（`I2cSnapshot::note`），快照驱动模型的副本，所以"写寄存器号再读"、
"唤醒或改量程再读"在同一次运行里就正确；跨时间步的事务由总线记下的"正在和谁通信"接上。
寄存器指针的通用规则在 `RegisterPointer`（写地址后第一个字节是指针，之后每读写一个字节指针加一，到末尾回绕），
`RegisterFile` 是只有寄存器的最简模型。新主设备（例如 RP2040 的 I²C）也要在记录每个事件时调用 `note`。

**寄存器型 I²C 器件（`elm/i2c_sensors.rs`）**：
- `Ds3231Elm`：dump type 246，GND / VCC / SDA / SCL 四个端点，地址 0x68。时间 = 编辑框里设的起始时间 + 仿真时间，
  0x00..0x06 按 BCD（24 小时制；写入 12 小时制时按 24 小时读回），星期按日期算（周日为 1），世纪位在月寄存器最高位；
  写时间寄存器即改时钟，写秒会让秒从头计（数据手册："倒计数链复位"）。0x11/0x12 是温度（编辑框里可改，1/4 °C 分辨率）；
  控制与状态寄存器可读写，闹钟寄存器只存不用，不输出方波与中断。
- `Mpu6050Elm`：dump type 247，GND / VCC / SDA / SCL / AD0 五个端点，AD0 低为 0x68、高为 0x69（按本步解出的电压定，
  第一步就生效）。上电睡眠（`PWR_MGMT_1` = 0x40），`WHO_AM_I` = 0x68；醒来后 0x3B 起的 14 个字节是加速度、温度、角速度
  （大端，按 `ACCEL_CONFIG`/`GYRO_CONFIG` 的量程换算，温度 = (T − 36.53) × 340），数值来自编辑框；`DEVICE_RESET` 恢复默认。
  不做 DMP、FIFO、中断、自检与采样率。
- `Bmp280Elm`：dump type 251，GND / VCC / SDA / SCL / SDO 五个端点，SDO 低为 0x76、高为 0x77（悬空按低，按本步解出的电压定）。
  末尾两个字段是温度（°C，−40–85，默认 25）与气压（hPa，300–1100，默认 1013.25），编辑框里可改。照 Bosch 数据手册 BST-BMP280-DS001：
  芯片 ID 0xD0 = 0x58；0xE0 写 0xB6 复位（写别的值无效）；ctrl_meas 0xF4（osrs_t、osrs_p、模式：00 睡眠、01/10 强制、11 正常）；
  config 0xF5（t_sb 待机时间，filter 与 spi3w_en 只记下）；status 0xF3（bit 3 measuring；bit 0 im_update 恒为 0）；
  0x88..0x9F 是 12 个修正参数（小端），取数据手册 3.12 节例子里的值（dig_T1 = 27504 … dig_P9 = 6000）；0xF7..0xFC 是气压与温度的 20 位原始值，
  上电为 0x80000，跳过的测量也读 0x80000。写入按"寄存器地址、数据"成对进行，读取时地址自动加 1。
  原始值是**反算**出来的：在当前过采样对应的分辨率（×1 为 16 位，每翻一倍多 1 位，×16 为 20 位）上找一个原始值，使数据手册
  3.11.3 节的 32 位整数补偿公式算出的结果最接近编辑框里的值（温度按 0.01 °C、气压按 1 Pa 四舍五入后比较，相同时取较小的原始值）；
  气压用报告出去的温度原始值的 `t_fine` 反算，草图算出来的正好对得上。温度 ×2、气压 ×16 时两者都能精确命中；×1 时气压误差在 ±2 Pa 以内。
  测量时间按仿真时间计，取数据手册的典型值 1 + 2·温度过采样 + (2·气压过采样 + 0.5) ms（×1/×1 为 5.5 ms，×2/×16 为 37.5 ms）：
  强制模式写入后 measuring 置位，到时更新数据并回到睡眠模式（ctrl_meas 的模式位读回 00）；正常模式每"测量时间 + 待机时间"测一次。
  写入在下一步才到达元件的器件模型，所以强制测量比草图发出命令晚一步开始。不建模 IIR 滤波（读数就是稳态值）、SPI 接口、噪声。
  VCC–GND 低于 2.3 V 不应答，掉电后回到上电状态。
- `Bh1750Elm`：dump type 252，GND / VCC / SDA / SCL / ADDR 五个端点，ADDR 低为 0x23、高为 0x5C。末尾字段是照度（lx，默认 250），编辑框里可改。
  照 ROHM BH1750FVI 数据手册：没有寄存器，写入的每个字节都是操作码——00h 掉电、01h 上电、07h 复位（清数据寄存器，只在上电状态下有效）、
  10h/11h/13h 连续 H / H2 / L 模式、20h/21h/23h 单次 H / H2 / L 模式（测完自动掉电）、40h–47h 与 60h–7Fh 分别写 MTreg 的高 3 位与低 5 位
  （默认 69，使用时限制在 31–254）；测量操作码在掉电状态下也接受。读两个字节就是数据寄存器（高字节在前），再往后读到 FFh。
  计数 = 照度 × 1.2 × MTreg / 69（手册的"(1/1.2) × (69/X) lx 每计数"），H2 模式再乘 2，L 模式把照度按 4 lx 取整后换算，向下取整、最大 65535。
  测量时间按仿真时间取典型值：H/H2 120 ms、L 16 ms，按 MTreg / 69 缩放；连续模式每隔一个测量时间更新一次，改 MTreg 或模式时当前测量从头开始。
  上电或复位后数据寄存器为 0，测完之前读到的是上一次的结果。不建模光谱响应、测量误差与手册里的最大时间（180 ms / 24 ms）。
- `Ds1307Elm`：dump type 257，DS1307 实时时钟模块（Tiny RTC），GND / VCC / SDA / SCL 四个端点，地址 0x68。末尾两个字段是起始时间（1970 年起的秒数）
  与上电时时钟是否在走（1 在走，0 停着，像一块新芯片）。照 Maxim DS1307 数据手册：00h–06h 时间（BCD，读回 24 小时制），秒寄存器的第 7 位 CH 为 1 时振荡器停、
  时间不走，清掉就从停下的地方接着走；03h 星期寄存器不从日期算，从最后写入的值起每到午夜加一（7 之后回到 1）；07h 控制寄存器只保留 OUT、SQWE、RS1/RS0，
  上电为 03h；08h–3Fh 是 56 字节 RAM；寄存器指针过 3Fh 回到 00h。没有温度，不输出方波。
- 固件测试（`tests/i2c_sensors.rs`，手写 `Wire` 读写，未装 RTClib/MPU6050/BMP280/BH1750 库）：读出起始时间、写入 2030-02-28 23:59:58
  后逐秒读到跨月、温度；唤醒 MPU-6050 读 14 字节、改 ±8 g 再读；AD0 接高后 0x68 无应答；SDA 没接时读到 0xFF；
  BMP280 读 ID、复位、读修正参数，强制测量后轮询 status（等 39–40 ms），用数据手册的补偿公式算出 `T=2250 P=101325`，
  编辑框改成 −10 °C / 900 hPa 后算出 `T=-1000 P=90000`，测完回到睡眠模式；SDO 接高后 0x76 无应答；
  BH1750 在 250 lx 下依次读出 `H 300`、`H138 600`（MTreg 138）、`L 595`（单次 L 模式）、掉电时复位无效仍是 `L 595`、`H2 600`；ADDR 接高后 0x23 无应答；
  DS1307 停着时草图看到 CH、写入时间把它启动、RAM 写读 `5A`、逐秒读到跨月；在走时读到起始时间并逐秒前进。

**显示元件（`elm/display.rs`）**：
- `Hd44780`：80 字节 DDRAM 在 0x40 分行、CGRAM 八个自定义字、四位接口与切换序列、entry mode、
  光标/显示移位、A00 字库 5×8。独立于接口，并口版可以直接复用。
- `Backpack`（PCF8574）：每个 I²C 字节就是 8 位端口值，E（bit2）下降沿锁存半字节；
  位映射 Rs=bit0 / Rw=bit1 / En=bit2 / 背光=bit3，已对照 `LiquidCrystal_I2C` 2.0.0 源码核实。
- LCD 16x2 I2C（`LcdI2cElm` + `LCD1602`）：dump type 218、类名 `Lcd1602I2cElm`，4 个端点 GND/VCC/SDA/SCL（左边缘，间距 16）；
  VCC-GND 之间 250 Ω 负载，低于 3 V 不亮；地址 0x27（PCF8574）/ 0x3F（PCF8574A）可在编辑框里选，
  也是唯一存进文件的状态；点阵由 `dot_runs` 按行合并成矩形、不跨字符格。尺寸固定 262×86。
- 20x4 模块是同一个元件（`LcdI2cElm`，由 `LcdPanel` 区分列数、行数、dump type 与 kind）：dump type 219、
  类名 `Lcd2004I2cElm`、尺寸 310×126、端点位置与 16x2 相同。控制器仍只有两条 40 字符的行，面板第 3、4 行
  是第 1、2 行的后半段（`setCursor` 的行偏移 0x14 / 0x54），所以第 1 行写满会接到第 3 行，显示移位时
  第 1、3 行一起移动。这些都在 `Hd44780::visible` / `cursor_at` 里按面板尺寸换算，控制器本身不变。

**OLED 模块（`elm/oled.rs`）**：
- `Ssd1306`：SSD1306 控制器（照 Solomon Systech 数据手册 rev 1.1），128 列 × 8 页的 GDDRAM（每字节一列 8 行，最低位在上）。
  I²C 接口：地址之后是控制字节，Co=0 时后面全是同一种字节（D/C#=1 数据、0 命令），Co=1 时只管下一个字节、之后再来一个控制字节。
  多字节命令可以分在几个事务里送（Adafruit_SSD1306 的 `ssd1306_command1` 就是每个事务一个字节），参数跨 STOP 保留。
  实现的命令：对比度 81h、全亮 A4h/A5h、反显 A6h/A7h、显示开关 AEh/AFh、页模式列地址 00h–1Fh、寻址模式 20h（水平/垂直/页）、
  列窗口 21h、页窗口 22h（页号只取 3 位，库送的 FFh 即第 7 页）、页模式页地址 B0h–B7h、起始行 40h–7Fh、段重映射 A0h/A1h、
  复用率 A8h（小于 15 忽略）、COM 扫描方向 C0h/C8h、显示偏移 D3h、COM 引脚配置 DAh（只记下）、电荷泵 8Dh。
  时钟 D5h、预充电 D9h、VCOMH DBh、NOP E3h 与滚动命令（26h/27h/29h/2Ah/2Eh/2Fh/A3h）按长度吃掉参数，不起作用。
  复位状态照数据手册命令表：显示关、页寻址、对比度 7Fh、复用率 63、电荷泵关。
  屏上的像素：模块按 Adafruit 库的假设安装——A1h + C8h 时 GDDRAM 第 x 列第 y 行就是屏上 (x, y)；
  A0h 时左右镜像，C0h 时上下颠倒；第 y 行显示的 GDDRAM 行是"扫描行 + 起始行 + 偏移"对 64 取模，超过复用率的扫描行不亮。
  只有显示开、电荷泵开并且有电时屏才亮；读操作返回状态字节（D6 = 显示关）。
- `Ssd1306Elm`：dump type 235，类名 `Ssd1306Elm`，4 个端点 GND / VCC / SCL / SDA（左边缘，间距 16，常见模块的排针顺序），
  末尾两个字段是 I²C 地址（0x3C / 0x3D，编辑框里选）与屏高（64 / 32，编辑框里选）；GDDRAM 不存盘。
  VCC–GND 250 Ω 负载，低于 3 V 不工作，掉电后控制器回到复位状态。尺寸 312×160（128×32 时 312×96），每个像素 2×2，
  由 `pixel_runs` 按行合并成矩形，亮度随对比度变化。`Elm::display_memory` 给出 GDDRAM（1024 字节）加上屏上每个像素（亮为 1），测试用它逐位比对。
  总线用导线或标签接到 A4/A5 都可以：标签节点与它的端点是两个节点号，I²C 总线和引脚跳变记录一样按 `join` 表把它们当成同一个信号。

**LED 封装元件（`elm/leds.rs`）**：
- `RgbLedElm`：dump type 220，4 个端点 R / COM / G / B 横排（间距 16，锚点是 R），末尾字段 0 = 共阴、1 = 共阳，
  可在编辑框里选。每个颜色一个 `Diode`（`default-led` 模型）。
- `LedBarGraphElm`：dump type 221，20 个端点：左列 A1..A10、右列 C1..C10（间距 16），末尾字段是颜色序号
  （红 / 绿 / 黄 / 蓝 / 白 / 绿-黄-红）。
- `SevenSeg4Elm`：dump type 239，12 个端点：左列段线 A / B / C / D / E / F / G / DP，右列位公共端 D1..D4（间距 16），尺寸 176×112，
  末尾字段 0 = 共阴、1 = 共阳（编辑框里可选）。每位每段一个 `Channel`，共 32 个：共阴时段线是阳极、位端是阴极，共阳相反。
  每个 LED 都按帧平均电流显示，所以固件自己轮流点亮各位（多路扫描）时四位同时可见；信息面板把平均电流超过 0.5 mA 的段当成亮，
  拼出四位字符（小数点跟在字符后面）。平均只看每个时间步结束时的电流，扫描一位的时间要长于一个时间步才看得准：
  每步 8000 周期（0.5 ms）配每位 2 ms 没问题，每步 65536 周期（4 ms）时每步只看到一位。
- 亮度 = 上一帧以来各时间步的平均电流，在 `draw` 里结算；信息面板显示同一个平均值。所以 PWM 调光在
  每步 8000 周期左右的电路板上显示稳定；每步 65536 周期时一帧只有一两步，仍会闪烁（见 `docs/DEVIATIONS.md`）。

**固件最后运行（`Elm::run_firmware`）**：板子的核心不在自己的 `step_finished` 里跑，而是在所有元件的 `step_finished`
之后由 `Simulator::run_firmware` 统一调用，并把其他每个元件的 `pin_device()` 交给它。这样无论板子排在元件列表哪里，
所有器件都在下一步读到它这一步的跳变记录（以前排在板子后面的读当步、前面的读上一步），I²C 从设备同理。

**当场应答（`pin_device.rs`）**：跳变记录是"板子 → 器件"，晚一步也不要紧；但有些器件固件要**当场**等它的回答——
`pulseIn` 在触发后几百微秒开始量回波，`shiftIn` 在时钟沿之后立刻读下一位，DHT22 在起始信号之后几十微秒回话，
全都在一个时间步之内。这类器件实现 `PinDevice`（`device_nodes` / `pin_driven` / `next_change` / `advance_to` / `pin_output`），
模型仍留在元件里（照常绘图、显示、存档）。板子运行时：
- `pin_device::Wiring::new` 按节点（经 `PinTraces::canonical`，标签节点算直连）建"网络"：有板子 I/O 引脚和至少一个器件引脚的节点，
  以及没有板子引脚、但有至少两个器件引脚的节点（一片 74HC165 的 Q7 接下一片的 DS）；只保留板子能直接或经其他器件间接够到的器件。
  一个网络都没有就照旧 `run`。`Wiring` 每步新建，所以每次运行开始时每个器件引脚都会被告知一次。
- 有网络就用 `Avr::run_attended(budget, watch, wake)`：核心在"被关注的引脚变化"（`set_pin_watch`，`note_pins` 里置标志，
  `run` 在那条指令之后返回）或"器件要求的周期"停下。`wake` 回调里：板子引脚的变化按周期顺序交给该网络上的器件（`Wiring::board_drove`，
  器件先推进到那个周期）；然后 `Wiring::settle` 让所有器件推进到当前周期，并把器件输出的变化沿网络传给其他器件，直到不再变化；
  再用 `Wiring::level` 算出每个相连引脚的电平写进输入寄存器（`sync_pins`，外部中断、PCINT、输入捕获照常触发），返回下一个唤醒周期。
  停在指令边界，所以器件的变化最多晚 1–4 个周期生效。
- **每个器件引脚听到的是"网络上除它自己以外"对这根线做了什么**（`combine`）：板子自己驱动时就是板子的电平；否则任一方拉低就是低，
  有驱动高就是高，有上拉就是上拉，都没有就是 `Released`（器件自己按节点电压读）。板子读到的电平把所有器件输出都算上（`wire_level`），
  都不驱动时用上一步解出的节点电压。
- 器件输出沿"只有器件"的网络传递发生在核心下一次停下时，而核心总是停在造成变化的那条指令之后，所以至少比那个时钟沿晚一个周期：
  共用时钟的级联里，每一片采到的都是邻居**沿之前**的输出，与元件顺序无关。
- 器件自己的输出照常在 `do_step` 里按模型状态驱动进电路，节点电压晚一步跟上，和板子自己的引脚一样。
  器件用"本步有没有被 `pin_driven` 过"区分输入该按板子运行还是按电压读，没被告知的输入在 `step_finished` 里按电压和仿真时间工作。

**WS2812 灯带**：
- `Ws2812StripElm`（`elm/neopixel.rs`）：dump type 232，DIN / 5V / GND 三个端点（左边缘，间距 16），末尾字段是 LED 数（1–64，默认 8，
  编辑框里可改）。只解码板子发布的引脚跳变记录（逻辑电平阈值 1.5 V）：高电平不短于 0.6 µs 是 1（0.4 / 0.8 µs 的中点，都在数据手册 ±150 ns 以内），
  每颗 LED 取自己的 24 位（绿、红、蓝，高位在前），低电平持续 50 µs 锁存显示；超出灯数的位视为从最后一颗的 DOUT 送走，
  不完整的一组 24 位丢弃，这一帧没送到的 LED 保持原色。5V–GND 低于 2.7 V 不工作并清空颜色（WS2812B 标称 3.5–5.3 V，
  实际常接 3.3 V 板子）。静态电流按每颗约 1 mA（5 kΩ / 灯数）。不做 DOUT 端点（多段灯带串接）；不按电压解码（5 µs 的时间步分不出 0.4 µs 的脉冲）。
  Adafruit NeoPixel 1.15.5 在 Uno（周期计数的汇编）与 ESP32-C3（RMT）上都有固件测试（`tests/neopixel.rs`）。
  ESP32-C3 板载的 RGB LED 用同一个解码器（`Ws2812Chain`，一颗）。

**手动操作的元件**（`elm/inputs.rs`，在画布上点击操作：`Elm::press_at` / `release_press`，经 `Editor::press_part` /
`release_part`，不算编辑、不进撤销栈）：
- `KeypadElm`：dump type 243，R1..R4、C1..C4 八个端点（左边缘，间距 16），常见 4×4 薄膜键盘的键位
  （`123A / 456B / 789C / *0#D`）。按下一个键把它所在的行和列接通：电路里是 10 Ω（松开时是 1 GΩ，让没接线的端点也不悬空），
  对板子是 `PinDevice`：一侧收到什么驱动就原样交给另一侧，所以"把一列拉低、立刻读各行"的扫描在同一次运行里就能读到。
  用鼠标一次只能按住一个键。
- `RotaryEncoderElm`：dump type 244，KY-040 模块的 CLK / DT / SW / + / GND 五个端点。模块自带的 10 kΩ 上拉接在 CLK、DT 到 +；
  SW 按下接地，需要板子的上拉。点旋钮左半边逆时针转一格、右半边顺时针转一格、中间是按下（松开鼠标弹起）。
  每一格是 CLK、DT 的一个完整正交周期（四次触点变化，间隔 2 ms，顺时针 CLK 先闭合），两路静止时都断开。
  接在板子上时这四次变化按板子的周期时间排（`PinDevice` 的 `next_change`），不接板子时按仿真时间排。
  指针每格转 18°（一圈 20 格）。
- `PirElm`：dump type 253，HC-SR501 人体红外感应模块的 VCC / OUT / GND 三个端点。点圆顶表示有人经过：OUT 输出 3.3 V（经 100 Ω）
  并保持编辑框里设的时间（默认 2 s，对应模块上的延时电位器）；"重复触发"（跳线 H）时保持期间再有人经过会重新计时，"单次"（L）时到时就落。
  VCC–GND 低于 4.5 V 不工作。按仿真时间计时（输出是秒级的，不需要当场应答）；不做落下后的封锁时间与上电预热。
- `JoystickElm`：dump type 254，KY-023 双轴摇杆模块的 GND / +5V / VRx / VRy / SW 五个端点。两个电位器（默认 10 kΩ，编辑框可改）
  跨在 +5V–GND 之间，滑动端就是 VRx、VRy；SW 按下时经 10 Ω 接 GND，模块没有上拉，草图要用 `INPUT_PULLUP`。
  在摇杆上按住一点，摇杆就推向那一点（右边 VRx 升高、上边 VRy 升高，离中心 28 像素推到头），松开弹回中间；按住中心是把摇杆按下去，SW 闭合。
  电阻每步重新写入（摇杆在两步之间会动），属于非线性元件。
- `SensorModuleElm`（`elm/sensor_module.rs`）：dump type 258，套件里带 AO/DO 的模拟传感器模块（MQ-2 气体、土壤湿度、雨滴、火焰、声音、光敏电阻），
  VCC / GND / DO / AO 四个端点，末尾字段是种类、读数（0–1）、阈值（0–1）、DO 的方向。这些模块是同一块板：传感器 + LM393 比较器 + 电位器。
  AO = 读数 × 电源电压，内阻 10 kΩ（上下两段电导，和 L298N 一样的写法）；DO 是比较器的集电极开路输出加模块上的 10 kΩ 上拉，
  读数高于阈值时经 100 Ω 拉低（大多数模块如此），编辑框可以改成高于阈值时为高。读数在编辑框里设；在传感器头上按住表示强刺激（火焰、气体、
  手指沾水），读数保持 100% 直到松开。种类只影响名字和画法。不做传感器的响应时间与预热（MQ-2 要几分钟）、比较器的回差与噪声。
- `RelayModuleElm`（`elm/relay_module.rs`）：dump type 259，单路继电器模块。左列 VCC / GND / IN（控制侧），右列 NO / COM / NC（触点，另一个电路）。
  大多数模块低电平触发：IN 是光耦发光管的阴极一端，从 VCC 经约 1 kΩ 过来，VCC–IN 超过 2 V 就吸合；编辑框可改成高电平触发（IN 到 GND 10 kΩ，
  IN–GND 超过 2 V 吸合）。吸合时线圈从 VCC 取 70 Ω、指示灯亮，VCC–GND 低于 3.5 V 不吸合。COM 吸合时接 NO、释放时接 NC，闭合 50 mΩ、断开视为开路。
  每步结束时跟随输入；不做吸合/释放时间（约 10 ms / 5 ms）、触点抖动、线圈电感与触点额定值。
- 固件测试（`tests/inputs.rs`）：手写的键盘扫描草图读出按下的 `5 D 1 *`；PIR 的保持、重复触发、无电源，草图经标签读到 `motion`/`clear`；
  摇杆静止读 511、推到右下读 `1023 0`、按下时 D2 读 0，分压与节点电流平衡；轮询旋转编码器的草图在每步 1 ms 与每步 25 ms
  下都读出 `1 2 3 2 push`；键盘接通时的分压、编码器不接板子时按仿真时间开合。
- `IrReceiverElm`（`elm/infrared.rs`）：dump type 249，VS1838B 式红外接收头的 OUT / GND / VCC 三个端点（左边缘，间距 16），
  右边画着一个 21 键的"Car MP3"遥控器，尺寸 178×192。接收头和遥控器是同一个元件（电路里没有东西能在两个元件之间传光），
  250 因此没有用上。末尾字段是遥控器发的地址（0–255，默认 0，编辑框里可改）；各键的命令码是这种遥控器的常见值
  （CH- 45h、CH 46h、CH+ 47h、|<< 44h、>>| 40h、>|| 43h、- 07h、+ 15h、EQ 09h、0 16h、100+ 19h、200+ 0Dh、1 0Ch、2 18h、3 5Eh、
  4 08h、5 1Ch、6 5Ah、7 42h、8 52h、9 4Ah）。点一下按键发一帧 NEC：9 ms 载波、4.5 ms 间隔，32 位低位先发（地址、地址取反、命令、命令取反），
  每位 562.5 µs 载波后接 562.5 µs（0）或 1687.5 µs（1）间隔，最后 562.5 µs 载波；按住不放时从这一帧开始每 108 ms 发一次重复码
  （9 ms 载波、2.25 ms 间隔、562.5 µs 载波）。发送按 108 ms 的节拍排队：上一次发送开始不到 108 ms 又点了键，就等到下一个节拍，
  所以两次很快的点击仍是两帧。OUT 平时经模块内 30 kΩ 上拉为高，收到载波时拉低（50 Ω）；对板子是 `PinDevice`，
  接在板子上时各个边沿按板子的周期时间排（`next_change`），不接板子时按仿真时间排。VCC–GND 低于 2.7 V 不输出。
- 固件测试（`tests/infrared.rs`，没有装 IRremote 库，手写的 NEC 解码草图：INT0 在每个边沿用 `micros()` 记下前一段电平的宽度，
  安静 20 ms 后按协议检查）：点 CH-、按住 5 键 300 ms、点 EQ，读出 `NEC 00 45`、`NEC 00 1C`、`REPEAT`、`REPEAT`、`NEC 00 09`
  （每步 65536 / 8000 周期、两种元件顺序）；地址设为 04h 后连点 9 和 8 两键读出 `NEC 04 4A`、`NEC 04 52`；不接板子时 OUT 按仿真时间变化；无电源时收不到。

**当场应答的器件**：
- `Hcsr04Elm`（`elm/sensors.rs`）：dump type 228，VCC / TRIG / ECHO / GND 四个端点（左边缘，间距 16，Wokwi 的顺序），尺寸 144×48，
  末尾字段是距离（cm，2–400，编辑框里可改，运行中改了下一次测量生效）。TRIG 高电平至少 10 µs 后的下降沿触发：
  200 µs（8 个 40 kHz 周期的发射）后 ECHO 变高，保持 `距离 × 58 µs`（数据手册"µs / 58 = cm"，也是 Wokwi 的换算），测量进行中的触发忽略。
  ECHO 经 25 Ω 驱动到 VCC/GND；VCC–GND 低于 4 V 不工作，330 Ω 负载（约 15 mA）。
- `Dht22Elm`（`elm/sensors.rs`）：dump type 230，VCC / SDA / NC / GND 四个端点（左边缘，间距 16，Wokwi 的顺序），尺寸 96×48，
  末尾两个字段是温度（°C，−40–80，默认 24）与湿度（%，0–100，默认 40），编辑框里可改。SDA 是开漏：只会拉低或放开，
  上拉靠外面（Adafruit 库用板子的 `INPUT_PULLUP`）。主机把线拉低至少 0.8 ms 再放开（数据手册要求至少 1 ms），30 µs 后应答：
  低 80 µs、放开 80 µs，再发 40 位（每位低 50 µs，高 26 µs 为 0、70 µs 为 1），最后低 50 µs 放开。数据是湿度×10、温度×10（最高位为符号）、
  前四字节之和。它听到的是"除自己以外"对这根线做了什么，所以自己拉低不会被当成新的起始信号。VCC–GND 低于 3 V 不应答。
  不接板子时不工作（单总线协议只对固件有意义）。
- `Ds18b20Elm`（`elm/sensors.rs`）：dump type 234，GND / DQ / VCC 三个端点（左边缘，间距 16，Wokwi 的顺序），本体 80×80。
  按常见的模块板建模：板上有 DQ 到 VCC 的 4.7 kΩ 上拉，`stamp` 里真的接上，放开时 `pin_output` 返回 `PullUp`（原因见 §4"外部上拉电阻"）。
  末尾字段依次是温度（°C，−55–125，默认 22）、序列号（ROM 的 6 个字节，编辑框里可改；新放的元件按放置位置给一个，
  所以放在不同位置的两个元件不会重号）、EEPROM 里的 TH / TL / 配置字节（默认 75 / 70 / 0x7F，即 12 位）。
  1-Wire 时序照数据手册：低电平至少 440 µs（手册要求 480 µs）算复位，放开后 30 µs 拉低 120 µs 作为存在脉冲；
  写时隙在下降沿后 30 µs 采样（主机在此之前放开就是 1）；读时隙要回 0 时从主机的下降沿起拉低 30 µs。
  ROM 命令：READ ROM 33h、SKIP ROM CCh、MATCH ROM 55h、SEARCH ROM F0h、ALARM SEARCH ECh（只有上次转换超出 TL..TH 的才参与）。
  功能命令：CONVERT T 44h（转换中读时隙回 0、完成后回 1）、WRITE SCRATCHPAD 4Eh（TH、TL、配置，配置只有 R1/R0 两位可写）、
  READ SCRATCHPAD BEh（9 字节，末字节是 CRC8）、COPY SCRATCHPAD 48h（2 ms）、RECALL E² B8h、READ POWER SUPPLY B4h（回 1，外部供电）。
  转换时间 12 位 625 ms，每少一位减半（9 位 78.125 ms）。上电时温度寄存器是 0550h（+85 °C），暂存器第 6 字节是 0Ch，
  转换之后第 6 字节变成 `10h − (寄存器低 4 位)`：DallasTemperature 用"0550h 加 0Ch"识别"上电后还没转换过"并报 −127，
  这样真实 85 °C 的转换结果不会被误认。分辨率以下的低位清零（9 位时低 3 位为 0）。
  它听到的是"除自己以外"对这根线做了什么；自己拉低时看不到别人的下降沿，所以同一总线上两个元件同时回存在脉冲、同时回 0 时
  不会把对方当成主机的时隙；读时隙因为别的元件还拉着而晚结束，也不会被当成主机写的 0（`read_slot`）。
  VCC–GND 低于 3 V 不应答，掉电时回到上电状态（EEPROM 保留）。不建模寄生供电。不接板子时不工作。
- `Tm1637Elm`（`elm/ledmodules.rs`）：dump type 236，CLK / DIO / VCC / GND 四个端点（左边缘，间距 16，常见模块的排针顺序），本体 160×64，
  没有额外字段（显示寄存器不存盘）。模块板上 CLK、DIO 各有 10 kΩ 上拉到 VCC：`stamp` 里真的接上，放开时 `pin_output` 返回 `PullUp`
  （`TM1637Display` 用 `pinMode(OUTPUT)` 拉低、`pinMode(INPUT)` 放开，不开内部上拉，道理同 DS18B20）。照 TM1637 数据手册：
  CLK 高时 DIO 下降是起始、上升是停止；字节低位在前，在 CLK 上升沿取 DIO；第 8 个下降沿芯片拉低 DIO 应答，第 9 个下降沿放开
  （库在第 9 个时钟高电平时读应答）。每帧第一个字节是命令：数据命令 40h/44h（自动加 1 / 固定地址）、地址命令 C0h–C5h（同一帧后面的字节写进显示寄存器）、
  显示控制 80h–8Fh（第 3 位开关，低 3 位是 1/16、2/16、4/16、10/16–14/16 八档脉宽）。芯片判断起停时用"别人对线做了什么加上自己的应答"：
  它自己拉着 DIO 时主机也拉低，线上没有变化，不会被当成起始。6 个显示寄存器，画出前 4 位，第 2 位的最高位是时钟冒号，亮度随脉宽变化。
  读按键（42h）不建模。VCC–GND 低于 3 V 不应答，掉电后清空。`Elm::display_memory` 给出 6 个显示寄存器、显示开关与脉宽档位。不接板子时不工作。
- `Hx711Elm`（`elm/hx711.rs`）：dump type 248，VCC / DT / SCK / GND 四个端点（左边缘，间距 16，Wokwi 的顺序），模块板右边画着称重传感器，
  尺寸 224×80。末尾三个字段是重量（g，默认 500）、每克读数（默认 420）与零点偏移（默认 8000），编辑框里可改，运行中改了下一次转换生效。
  照 HX711 数据手册（RATE 接低，每秒 10 次）：板子第一次运行时芯片开始计时，400 ms 建立时间后第一次转换就绪，之后每 100 ms 一次；
  就绪时 DOUT 拉低，PD_SCK 第 n 个上升沿之后 DOUT 给出第 24−n 位（最高位先出），第 25 个上升沿把 DOUT 拉高；读完之后一共 25 / 26 / 27 个脉冲
  分别让下一次转换测通道 A 增益 128、通道 B 增益 32、通道 A 增益 64。PD_SCK 持续高电平超过 60 µs 掉电（DOUT 为高，不再转换），
  回到低电平即复位：回到通道 A 增益 128，再等 400 ms。读数：通道 A 增益 128 是"偏移 + 重量 × 每克读数"，增益 64 取一半，通道 B 为 0，
  四舍五入后限制在 24 位补码范围内。DOUT 是推挽输出（25 Ω 接到 VCC 或 GND）。VCC–GND 低于 2.6 V 不工作，掉电后回到上电状态。
  不接板子时没有时钟，DOUT 为高。

**只听不答的显示模块**（`elm/ledmodules.rs`）：
- `Max7219Elm`：dump type 237，左边缘 VCC / GND / DIN / CS / CLK（间距 16，常见点阵模块输入排针的顺序），右边缘与 DIN 同高处是 DOUT，
  尺寸 176×64（本体 144×96），没有额外字段。照 MAX7219 数据手册：CLK 上升沿把 DIN 移进 16 位移位寄存器（先进的位最后成为 D15），
  CS（LOAD）上升沿按 D11..D8 的地址锁存 D7..D0；CLK 下降沿把 D15 送到 DOUT，所以几片级联就是一条长移位寄存器（LedControl 就是这样一次送 2×片数个字节）。
  寄存器：第 0–7 位（点阵的第 0–7 行）、译码模式 09h（Code B：0–9、-、E、H、L、P、空白，D7 是小数点）、亮度 0Ah（0–15，占空比 (2n+1)/32）、
  扫描范围 0Bh、关断 0Ch、显示测试 0Fh；上电时控制寄存器清零并处于关断。点阵第 r 行是第 r 位寄存器，第 c 列是它的第 7−c 位（LedControl `setLed` 的约定）。
  输入用 `LogicInputs` 回放（顺序 DIN、CS、CLK，同一周期里数据先就位），接其他信号源时读电压；输入被声明过时声明并发布 DOUT 的跳变记录，
  变化记在触发它的下降沿 +1 个周期（同 74HC595）。DOUT 经 25 Ω 驱动到 VCC/GND；VCC–GND 低于 4 V 不工作并回到上电状态。
  `Elm::display_memory` 给出 8 个位寄存器、译码模式、亮度、扫描范围、关断（1/0）、显示测试（1/0）。
- `Hc165Elm`（`elm/shift.rs`）：dump type 229，左列 D0..D7，右列 PL / CP / CE / DS / Q7 / Q7N / VCC / GND（间距 16），尺寸 96×112。
  照 NXP 数据手册：PL 低时异步装入 D0..D7（保持低就一直装入）；时钟是 CP 与 CE 的"或"，上升沿且 PL 高时 DS 移入第 0 级；Q7 是第 7 级，Q7N 取反，
  经 25 Ω 驱动到 VCC/GND。VCC–GND 低于 2 V 不工作，上电时寄存器清零，并按当时的电平记下各输入（PL 已经是低就装入）。
  没被板子告知的输入按电压读，同一步里先数据后装入与时钟。

**读快速引脚的器件**（都用 `LogicInputs` 回放输入，接 Uno 时按跳变记录、接其他信号源时读电压）：
- `Hc595Elm`（`elm/shift.rs`）：dump type 222，左列 DS / SHCP / STCP / MR / OE / VCC / GND，右列 Q0..Q7 / Q7S（间距 16），
  尺寸 96×128。回放顺序 DS、MR、OE、STCP、SHCP——同一周期里数据先就位，两时钟并联时存储寄存器取移位前的值
  （数据手册："shift register will always be one clock pulse ahead of the storage register"）。MR 低电平异步清移位寄存器；
  OE 高时 Q0..Q7 释放（Q7S 不受影响）；VCC–GND 低于 2 V 不工作并清零。输出经 25 Ω 驱动到 VCC/GND 的电压。
  输入被声明过时声明自己的 9 个输出，并用 `OutputTraces` 发布：输出变化记在触发它的周期 **+1**（传播延迟），
  级联的下一片在共用时钟沿上才会采到旧的 Q7S。
- `ServoElm`（`elm/servo.rs`）：dump type 223，PWM / V+ / GND 三个端点（左边缘，间距 16），尺寸 112×32。
  测高电平脉宽：跳变记录给出的周期按 `hz` 换算成固件时间，读电压时用仿真时间；两个边沿必须来自同一种时钟。
  角度 = `(脉宽 − 544 µs) / (2400 − 544) µs × 180°`（`Servo` 库默认值，`write(90)` 对应 1472 µs = 90°），
  0.3–3 ms 之外的脉冲忽略；V+–GND 低于 3 V 不动；舵角立即到位，没有转动速度。
- `LcdParallelElm`（`elm/display.rs`）：dump type 224（16x2，类名 `Lcd1602Elm`）/ 225（20x4，`Lcd2004Elm`），
  16 个端点沿顶边按模块排针顺序 VSS VDD V0 RS RW E D0..D7 A K（间距 16），尺寸 256×94 / 282×134。
  回放顺序 RS、RW、D0..D7、E；E 下降沿且 RW 低时 `Hd44780::latch(rs, 数据线)`：四位模式取 D7..D4，八位模式取整字节。
  VDD–VSS 低于 3 V 不工作，上电时控制器复位；A–K 高于 2 V 背光亮。V0（对比度）不建模；RW 高（读）时不往回驱动数据线。
- `StepperMotorElm`（`elm/stepper.rs`）：dump type 226，A- / A+ / B+ / B- 四个端点（左边缘，间距 16，Wokwi 的顺序），尺寸 128×48。
  两个线圈各是 30 Ω 电阻。每根线读成高/低：有记录时按记录，读电压时按"比同一线圈另一端高 1 V 以上"判断；
  每个线圈得到"不通电 / 正向 / 反向"，两个线圈合起来指向半步间隔的 8 个位置之一（`field`），转子走较近的方向（`Rotor::pull`），
  同一周期里变化的几根线一起生效。第一次通电只定位、不计步。信息面板：角度（0–360°）、位置（整步，可为小数与负数）、"coils off"。
- `A4988Elm`（`elm/stepper.rs`）：dump type 227，左列 ENABLE / MS1 / MS2 / MS3 / RESET / SLEEP / STEP / DIR，右列 VMOT / GND / 2B / 2A / 1A / 1B / VDD / GND
  （间距 16，Pololu 转接板的排针顺序），尺寸 112×112。默认上下拉照 Wokwi：ENABLE、MS1–MS3 下拉，SLEEP 上拉，RESET、STEP、DIR 悬空
  （所以 RESET 要接到 SLEEP 上）；两个 GND 板内相连。回放顺序 MS1、MS2、MS3、ENABLE、RESET、SLEEP、DIR、STEP。
  `Translator` 按数据手册的步进表以 1/16 步计位置，从 Home（45°）开始，RESET 低或上电时回到 Home；STEP 上升沿按 MS 引脚走 16/8/4/2/1 个 1/16 步，
  DIR 高时按 Wokwi 文档的接法（2A→A+、2B→A-、1A→B+、1B→B-）电机顺时针转。输出只有高低电平：取最近的半步，线圈 1（1A/1B）为余弦的符号、
  线圈 2（2A/2B）为正弦的符号，经 1 Ω 接到 VMOT 或 GND；ENABLE 高、SLEEP 低、RESET 低、VDD 低于 3 V 或 VMOT 低于 8 V 时输出释放。
  输入被声明过时声明并发布 4 个输出的记录（照 595，变化记在触发它的周期 +1）。
- `L298nElm`（`elm/motor_driver.rs`）：dump type 255，L298N 双 H 桥电机驱动模块。左列 ENA / IN1 / IN2 / IN3 / IN4 / ENB / +12V / GND，
  右列 OUT1–OUT4（与 IN1–IN4 同高），尺寸 160×144。桥 A 是 OUT1/OUT2（ENA、IN1、IN2），桥 B 是 OUT3/OUT4。使能为高时输出跟随输入
  （高接 +12V、低接 GND，开关 1 Ω），使能为低时两端悬空；输入阈值 2.3 V、输入漏电 1 MΩ。输入按引脚跳变记录回放，
  每个输出"被驱动为高"的比例按**最近一个完整 PWM 周期**（上升沿到上升沿）量出，两个周期没有跳变就回到电平本身；下一步每个输出是它的平均：
  到 +12V 的电导 f / 1 Ω、到 GND 的电导 (1 − f) / 1 Ω，等效为 f × 电源电压串 1 Ω，电源电流从 +12V 端点流入。悬空的时间算作低（电机电流经下管或二极管续流，
  即慢衰减）。所以 `analogWrite(9, 191)` 给电机的就是 191/255 的电压，不会因为 490 Hz 的 PWM 与 1 ms 的步长对不齐而每步跳动。
  不做 L298 约 2 V 的饱和压降、板载 5 V 稳压、电流检测和过热保护。信息面板显示每个桥"forward/reverse 百分比"、"brake"或"off"。
- `Uln2003StepperElm`（`elm/uln2003.rs`）：dump type 256，28BYJ-48 减速步进电机连同 ULN2003 驱动板（套件里最常见的那一对）。
  左列 IN1 / IN2 / IN3 / IN4 / + / -，尺寸 192×128。每个 IN 为高（2 V 以上）就接通一相、点亮板上对应的 A–D 指示灯，每相是跨在电源上的 50 Ω；
  输入各 10 kΩ 到 GND。四相按 IN1、IN2、IN3、IN4 的顺序相隔四分之一电周期，所以 IN1 对 IN3、IN2 对 IN4 当作双极电机的两个线圈，
  沿用 `stepper.rs` 的 `field`/`Rotor`：单相一步、相邻两相是中间的半步，输出轴一圈 4096 个半步（2048 整步），和草图里常写的数字一致。
  电源低于 4 V 不转；输入按引脚跳变记录回放，同一周期的变化一起生效。Arduino 自带 `Stepper(2048, 8, 10, 9, 11)` 的四线时序正好一次一整步。

**Uno 元件（`elm/arduino.rs`）**：dump type **217**、类名 `ArduinoUnoElm`、28 排针
（0..13 = D0..D13，14 = AREF，15..20 = A0..A5，21 = IOREF，22 = RST，23 = 3V3，24 = 5V，
25/26 = GND，27 = VIN）。21 个驱动（20 个 I/O + RESET 上拉），各占一个内部节点与一个电压源；
引脚电阻：驱动 1 Ω / 输入上拉 40 kΩ / 释放 1e8 Ω / RESET 20 kΩ 上拉；逻辑阈值 2.5 V。
`cycles_per_step` 默认 80（= 16 MHz × 默认 5 µs）。RESET 低于 1 V 时保持并重新武装 CPU。
**5V/3V3/VIN/IOREF 是被动端点，不输出电压**——外接器件要自己的电源。

**Nano 元件**：同一个元件换一份板型描述（`elm/arduino.rs` 的 `Board`；Uno 是 `UNO`，Nano 是 `NANO`），
dump type **245**、类名 `ArduinoNanoElm`、30 排针，USB 朝上：左列 TX(D1)、RX(D0)、RST、GND、D2..D12，
右列 D13、3V3、AREF、A0..A7、5V、RST、GND、VIN。驱动集合和端口位与 Uno 完全相同（ATmega328P），
只是排针位置不同；A6、A7 是只能做模拟输入的被动端点，接到 ADC 的 6、7 通道；两个 RST 端点在板上相连
（元件里用 1 Ω 接在一起），拉低任何一个都会让芯片保持复位。固件用 `arduino:avr:nano` 编译即可，
测试 `tests/arduino.rs` 的 Nano 一节：读 A6/A7、两个 RST、保存重载。
A4（post 19）/ A5（post 20）的节点对就是这块板的 I²C 总线。
线路格式：`217 x1 y1 x2 y2 flags cycles_per_step image_start base64|-`（固件用 URL-safe base64：
分词器 delim 含 `+`，标准 base64 会被切断）。

**宿主 API**：
- `Elm` trait：`load_firmware_hex` / `firmware_info` / `take_serial` / `serial_input` / `eeprom`
- wasm `Sim`：`uploadArduinoHex` / `arduinoFirmware` / `takeArduinoSerial` / `arduinoSerialInput` / `arduinoEepromHex`
- **两个前端都有串口控制台**：`web-next` 在 Dock 里，`web/` 是画布下方的一条（`SerialConsole` 只认
  `takeArduinoSerial` 这几个可选方法，老 `pkg/` 或 mock 后端下就自动不出现）。两边都按 kind 找板子、
  每帧排空、上传 .hex、输入回车发送；`\r\n` 显示成一次换行，和终端一致。
- 元件菜单：`web-next/src/lib/elements.ts` 的"Microcontrollers"分组（Uno、LCD 16x2 I2C、LCD 20x4 I2C、
  SSD1306 OLED、LCD 16x2、LCD 20x4、RGB LED、LED 条形图、TM1637 四位数码管、MAX7219 点阵、四位七段数码管、74HC595、74HC165、舵机、步进电机、A4988、HC-SR04、DHT22、DS18B20），文案在 `i18n.ts`；原版的按钮开关（`PushSwitchElm`）
  在两个前端的"无源元件"分组里。

**示例电路**：`assets/arduino/<name>.ino` + 电路板（默认 `board.txt`：Uno + 六个 LED + 一个按钮；
LCD 例子用 `board-lcd.txt`，串口显示到液晶屏的例子用 `board-serial-lcd.txt`（再加 A0 上一个按钮开关），
由生成器的 `BOARDS` 指定）→ `scripts/build-arduino-examples.mjs` 编译并拼出
`<name>.txt`（提交进仓库）；`sync-assets.mjs` 把它们以 `arduino-` 前缀放进每个前端、并在 `setuplist.txt`
末尾追加 `+Arduino` 分组。行为由 `tests/arduino_examples.rs` 钉住。维护流程见 `docs/ARDUINO_EXAMPLES.md`。

### 现在能用什么 / 不能用什么

可用：`millis/micros/delay/delayMicroseconds`、`digitalRead/Write`、`pinMode`、
`analogRead`（A0..A5，另有片内温度通道 = MUX 8，固定返回 25 ℃ 的标称读数）、
`analogWrite`/`tone`（定时器 PWM）、`attachInterrupt`（引脚 2/3 = INT0/INT1，
其他引脚要走 PCINT 的库）、Timer1 输入捕获（D8/ICP1，含 `ISR(TIMER1_CAPT_vect)`）、
`EEPROM.read/write/put/get`、`Serial.begin/print/println/write/available/read/flush`
（含 `begin(baud, config)`）、`SPI.begin/transfer/setClockDivider/end`（回环，见上）、
`Wire.begin/beginTransmission/write/endTransmission/requestFrom`（接了从设备就应答，否则返回 2）、
`LiquidCrystal_I2C`（LCD1602 / LCD2004 I2C 模块，地址 0x27/0x3F）、
`Adafruit_SSD1306` + `Adafruit_GFX`（SSD1306 OLED，128×64 / 128×32，地址 0x3C/0x3D；128×64 的 1 KB 缓冲在 Uno 上放得下）、
`TM1637Display`（TM1637 四位数码管：`showNumberDec`、`showNumberDecEx` 带冒号、`setBrightness`、`setSegments`、`clear`）、
`LedControl`（MAX7219 点阵，含多片级联：`shutdown`、`setIntensity`、`setScanLimit`、`setRow`、`setColumn`、`setLed`、`clearDisplay`）、
`LiquidCrystal`（LCD 16x2 / 20x4 并口模块，四位接线）、
`shiftOut` 到 74HC595（含级联）、从 74HC165 逐位读入（`digitalRead` 加时钟脉冲，含级联）、`Servo`（`attach`/`write`，脉宽落在周期上：0°/90°/180° 实测 0.544/1.472/2.400 ms）、
步进电机（四根线直接接引脚，`Stepper` 库；或经 A4988 用 STEP/DIR 脉冲，`AccelStepper` 的加减速，整步到 1/16 步，电机按半步显示）、
浮点运算（`float` 的加减乘除、整数与浮点互转、`sqrt`，按位与主机的 IEEE 单精度结果一致）、
DHT22 单总线读数（照 Adafruit DHT 库 `read()` 的算法手写的草图，以及 Adafruit DHT sensor library 1.4.7 本身）、
`shiftIn` 读 74HC165（AVR 核心先拉高时钟再读，读到的位比 `digitalRead` 加时钟脉冲的写法晚一位，与真机一致）、
`OneWire` + `DallasTemperature` 读 DS18B20（`begin` 的搜索、`getAddress`、`getResolution`/`setResolution`（含写 EEPROM）、
`isParasitePowerMode`、默认的轮询等待转换、`getTempCByIndex`，一条总线上可以挂多个）、
HX711（照 bogde HX711 库 `read()` 手写的读法：`shiftIn` 三个字节、增益脉冲、符号扩展、掉电与恢复）、
红外遥控（NEC 帧与重复码，手写的边沿中断解码；IRremote 库没有装，未测）、
BMP280（手写 `Wire` 读写加数据手册的 32 位整数补偿公式；Adafruit BMP280 库没有装，未测）、
BH1750（手写 `Wire` 发操作码、读两个字节；BH1750 库没有装，未测）、
`pulseIn`（Arduino 用轮询实现，不依赖输入捕获；HC-SR04 的回波当场量到，100 cm 读 5769–5770 µs，比理论 5800 µs 少约 0.5%，
来自 `pulseIn` 把循环次数换算成微秒的固定系数）。

不可用/未建模：`EEPROM` 自编程（`SPM` 是 no-op，只有 bootloader 或自己写 flash 的 sketch 需要）、
SPI 从模式与 `SS` 拉低清 `MSTR`、TWI 从模式与仲裁、片内温度通道的**真实温度**（没有热模型）。
（"先写寄存器地址再读"的 I²C 传感器已经可以用：器件模型 `I2cTarget`，见上面的寄存器型 I²C 器件。）

---

## 2. 有意偏离（都在代码注释与 TECHNICAL/ARCHITECTURE 里写明）

1. **时间模型**：以仿真时间为基准，`cycles_per_step` 每个被接受的时间步执行一次 → 固件相对墙钟是慢放。
   16 MHz 只在"每步周期数 ÷ 步长"这个意义上存在（默认 80 / 5 µs 正好是 16 MHz）。
2. **引脚边沿按时间步采样**：`sync_pins` 一次一步，比时间步窄的脉冲可能看不见
   （所以 fixture 里的脉冲都做到 1 ms 宽；输入捕获的噪声消除器 `ICNC1` 因此也不建模）。
3. **ADC**：固定 13 个 ADC 时钟（首次 25 未建模）；无噪声、无失调；温度通道固定返回
   25 ℃ 的标称电压 0.314 V（1 mV/℃ 斜率 + 数据手册的 25 ℃ 偏置），没有热模型，也没法猜片间偏置。
4. **EEPROM 写入时长**按数据手册（3.4/1.8 ms），以 CPU 周期计（假设 16 MHz）。
5. **USART**：不建模帧错误/奇偶错误上报（`FE0/DOR0/UPE0` 恒 0）；发送在 TxD 上有逐位波形，接收走字节级的 `crate::uart` 总线
   （按 RxD 所在节点收字节，不从 RxD 的电压解码），字节在发完的那一步交给接收方，接收方最多晚一步收到。
6. **PCINT14**（PC6 = RESET 引脚）不参与：元件只把 PC0-PC5 喂给端口。
7. **SPI 移位寄存器回环**（MOSI 短接到 MISO）：模型没有从设备，也不编一个。`SPI.transfer(x)` 返回 `x`；
   `SS` 拉低清 `MSTR`、从模式不建模。
8. **I²C 是事务级，不是 SDA/SCL 波形**（见 §1 的 I²C 总线段）：空总线时 `endTransmission()` 返回 2；
   `TWAR`/`TWAMR` 只存不用；`TWWC` 恒 0；仲裁丢失/总线错误不可达；读到的数值是从设备本步开始时的状态
   （寄存器型器件在同一次运行里跟着写入走，见 §1）。
   STOP 后不置 `TWINT`（数据手册：`TWSTO` 的注释）。
9. **HD44780 不建模忙标志**（两个 LCD 库都靠 `delay` 而非轮询 BF），指令立即生效；
   A00 字库是照手册字符表重画的 5×8 点阵，片假名与欧洲字母段不建模。
10. **无模拟比较器/看门狗/SPM**：`ANALOG_COMP`(23) 向量存在但无人触发；`SPM`（0x95E8）当 nop，
    `SPMCSR` 不建模，`SPM_READY`(25) 同理。

### 和 Wokwi 的对照（I²C）

Wokwi 的 AVR 核心 avr8js（`src/peripherals/twi.ts`）同样是字节/事务级，不跑 SDA/SCL 波形：
TWI 只向外发 `start`/`stop`/`connectToSlave(addr, write)`/`writeByte`/`readByte(ack)`，没有设备时
`NoopTWIEventHandler` 一律 NACK、读回 0xFF；设备侧（自定义芯片 `i2c_config_t`）用 `connect`/`read`/
`write`/`disconnect` 回调，并声明自己的 `scl`/`sda` 引脚。

差别在"谁、什么时候应答"：Wokwi 的设备在回调里**当场**返回 ACK/NACK 与读到的字节，TWI 以
`addClockEvent(..., 0)` 零延迟发起；本仓库按上一步的在线名单判断 ACK、读取从设备预先排好的队列，
TWI 按 SCL 周期计时。根本原因是运行结构：Wokwi 的 CPU 和设备在同一个 JS 事件循环里，本仓库是矩阵求解器
按时间步推进、Uno 与器件是两个独立元件，核心运行中途调用不到别的元件。对只写器件（LCD、OLED）两者等价。

---

## 3. 踩过的坑（别重踩）

- **SBC/SBCI 的 Z 只会被清零，LSR/ROR/ASR/INC/DEC 不改变 H。** SBC/SBCI 原来和 SUB 一样按本字节结果设置 Z；
  手册写的是"结果为 0 时保持原值，否则清零"（和 CPC 相同），这样多字节减法结束时 Z 才表示整个数为 0。
  avr-gcc 的浮点乘法 `__mulsf3` 用 `subi r25, 0x7f` / `sbci r21, 0` / `breq` 判断指数，于是 4.0 × 2.5 跳过了规格化、算成 13，
  整数乘浮点、`sqrt` 全错。**是 `AccelStepper` 的库测试抓出来的**：电机和驱动器计数一致，但加速比理论慢了一倍多；
  在主机上照库的递推公式算出理论时间，再写草图把中间结果按位打印出来，单步跟踪 `__mulsf3` 找到这条指令。
  顺带逐条核对了所有改标志位的指令，LSR/ROR/ASR/INC/DEC 清掉了 H，一并修正。
  回归测试 `sbc_and_sbci_only_ever_clear_z_like_cpc`、`shifts_inc_and_dec_leave_h_alone`，固件级 `a_real_sketch_gets_the_floating_point_answers_right`，
  以及 `AccelStepper` 测试里对到达时间的断言。**教训：之前的真实固件测试都不做浮点运算；新库要对"时间"而不只是"终点"下断言。**
- **AND/ANDI/OR/ORI/EOR 不改变 C 和 H，并且清零 V。** 第一版清掉了 C、把 V 设成结果的奇偶位、还清掉了 H，
  指令手册写的是 "- - - ⇔ 0 ⇔ ⇔ -"。avr-gcc 7.3 取一个字节的最高位是 `adc r22,r22`（移进 C）→
  `eor r22,r22`（清零寄存器）→ `adc r22,r22`（把 C 加回来），于是 `shiftOut(..., 0xA5)` 发出的每一位都是 0。
  旧单元测试 `eor_sets_parity_overflow` 恰好固化了错误的 V；十几个真实固件测试全绿，因为它们都没走这条路径。
  **是引脚跳变记录的第一个固件测试抓出来的**：数据引脚在 `shiftOut` 期间一个跳变都没有，核心日志里 PORTD
  第 2 位从未置位，反汇编一看就是这三条指令。回归测试 `logic_ops_clear_v_and_leave_c_and_h_alone`、
  `eor_keeps_the_carry_gcc_just_shifted_out`。**教训与 `LDD/STD`、`SBRC/SBRS` 两条同源：新的观测手段本身就是探测器。**
- **中断响应的 4 个周期原来没有计入 `cycles`**（只算进了 `run` 的返回值），定时器在这 4 个周期里也不走。
  对 `millis()` 的影响只有万分之二量级，但引脚跳变的周期戳要以 `cycles` 为准，所以一并修正；
  已有的固件测试断言都放在远离跳变的位置，修正后全部不受影响。
- **做第一批跳变接收元件时踩的四个坑**，都是 74HC595 级联测试一条条暴露的：
  1. **读电压的输入要排在本步最前。** MR 接在 VCC 上只能读电压，第一版把"读电压得到的变化"排在本步最后，
     于是第一步里 MR 在内部还是初始低电平，时钟沿回放时移位全被复位挡掉。本步解出的电压在整步内成立。
  2. **标签节点两端是两个节点号。** 原版的标签节点不合并节点号，而是用 0 V 电压源接到共享节点；电压一致，
     跳变记录却过不去。现在标签节点在 `stamp` 里 `join` 两端，`PinTraces` 按组处理。
  3. **一个网络可以有多个接收者。** 第一版 `take` 取走即删，两片 595 共用时钟线时第二片永远拿不到。
     改成不删除、各自游标的 `read`。
  4. **元件顺序会让级联错位。** 顺序为 `[第二片, 第一片, Uno]` 时，第二片读到时钟跳变的那一步，第一片还没发布过 Q7S，
     第二片不知道 DS 以后会有记录，就按电压回放了时钟。改成发布方在 `start_iteration` 里先 `announce`，
     接收方对被声明的输入一律等记录，并且只放行所有输入都已覆盖到的时间段。
  测试 `a_sketch_fills_a_chain_of_two_whatever_order_the_parts_are_in` 用四种元件顺序钉住。
  **教训：跨元件的机制，测试要把元件顺序、多接收者、标签连线都排列一遍。**
- **做 A4988 → 电机时又踩了两个"没有周期戳的值放在哪个时刻"的坑**（74HC595 的代码里也有，只是它的测试恰好没触发）：
  1. `OutputTraces` 把因电压而起的变化（驱动器上电）记在时间段**末尾**，同一段里随后回放的 STEP 跳变周期更早，发布出去的记录乱序，
     电机少走 1.5 步。改成记在回放已经推进到的周期。
  2. 排在板子前面的驱动器读到的是上一步的记录，记录开头 STEP 还是输入（`pinMode` 之前），按**本步**电压读成了高（板子此时正在发脉冲），
     凭空多出一个上升沿，驱动器多走一步；直接驱动线圈时电机同理少走半步。改成按记录开始那一步的电压读。
  回归测试见 `docs/PITFALLS.md` 同名条目。两处都是"最终角度差一两步、画面看着正常"，
  是 `tests/stepper.rs` 每一步都断言"电机计数 = 驱动器计数"并排列元件顺序才抓到的。

- **`LDD/STD` 位移解码（`ld_disp`）**：6 位位移的低 3 位在 op[2:0]、中 2 位在 op[11:10]、最高位在 op[13]。
  旧掩码 `0x30` 丢掉了 op[10]，于是位移 bit3 被清零——`std Z+26` 变 `std Z+18`，
  编译器访问结构体第 8 字节之后的字段全错位（`Serial.begin` 的 C++ 构造函数因此清掉了自己的寄存器指针）。
  **教训：单元测试只用手写小位移，覆盖不到这条路径；加外设时一定要编译真实 sketch 打一遍。**
  真值来自汇编器：`avr-as` 把 `std Z+q, r0` 编成 `0x8200 | (q&0x20)<<8 | (q&0x18)<<7 | (q&7)`。
  回归测试 `ldd_and_std_reach_the_whole_six_bit_displacement` 覆盖 0/1/7/8/15/24/31/56/63 + Y/Z。
- **`SBRC`/`SBRS` 的寄存器在 bit[8:4]（`d`），不是第二寄存器半字节（`r`）。**
  数据手册把它写成 `1111 111r rrrr 0bbb`，那个 `r` 是**寄存器序号**，和别的单寄存器指令一样在 bit[8:4]：
  `avr-as` 把 `sbrs r0, 7` 编成 `0xFE07`、`sbrs r23, 7` 编成 `0xFF77`。原来两个分支都用 `self.reg(r)`，
  于是 `SBRS` 在 r16..r31 上**碰巧**读对（低半字节 + bit9 正好凑出 16+r），在 r0..r15 上读错；
  `SBRC` 反过来。旧测试用 r16，两个字段重合，永远测不出来。
  **是被 SPI 的忙等炸出来的**：`SPI.transfer()` 的 `while (!(SPSR & _BV(SPIF)))` 被 gcc 编译成
  `in r0, 0x2d; sbrs r0, 7`，而那条 `sbrs r0` 永不跳过 → sketch 卡死，串口只吐出半个字节。
  回归测试 `sbrc_and_sbrs_name_the_register_in_bits_eight_to_four` 用 r0 与 r23（并覆盖两个极性）。
  **教训推广：任何"两个字段恰好重合"的编码都可能在 r16..r31 上自洽；新加外设触发的真实固件是唯一的探测器。**
- **调试"固件卡住"时先看 PC，再看它卡在哪条指令上。** 曾经 `pc = 0x398`(= `sbrs` 那条)，
  一条 4 周期死循环立刻指出了元凶；比在模型和电路之间来回猜快得多。注意 `get_info` 里的 PC 是**字地址**，
  对照 `avr-objdump` 的字节地址要乘 2。
- **e2e 断言前先数清固件/电路真的做了几次。** 写输入捕获 fixture 时把 `HIGH; delay; LOW; delay; HIGH`
  数成"三个上升沿"（其实两个）、又把两沿间距算成 1 个 `delay(1)`（其实两个 `delay(1)`）。
  错的期望值看起来和模型 bug 一模一样。
- **时间相关的断言先逐步实测一次再写。** LCD 两段测试都先用临时测试逐步打印面板变化（第几步开显示、第几步出字、
  第几步秒数跳变），再把断言点放在远离跳变的位置，并把实测值写进注释。
- **排空串口的时间预算要盖住整行输出。** 断言"控制台里是 X"时，若 `c.run(N)` 不够把整行发完，
  拿到的就是半截字符串——曾把 `"2 272 32712"` 的第三个数当成了最后一个数。
  一个 9600 波特的字节是 16_720 周期，一个时间步才 80 周期。
- **TWI 的 `TWINT` 不能在 STOP 之后置位。** 数据手册在 `TWSTO` 的注释里明写"不置"；
  `Wire` 的中断里 `twi_stop()` 会自旋等 `TWSTO` 清零，STOP 一完成就置 `TWINT`，
  于是中断在返回前又被重新触发，状态码还是刚才那个 `0x20` → ISR 自激、主程序一条指令都跑不到。
  症状是"控制台完全空白"，不是"某行数字不对"。
- **跨元件的事务不会一次到齐。** 一次 I²C 传输是 1440 周期，一个时间步只跑 80：地址、每个数据字节、STOP
  分散在几十步里，每次 `deliver` 只拿到一条事件。`I2cBus::deliver` 一开始每次调用都从"没有人被寻址"起步，
  地址之后的字节全丢——单元测试一次投递整个事务，测不出来；真实固件跑完、`responds`/`ack` 全为真，屏幕空白。
  **和 `LDD/STD` 那条同源：手写的整齐输入覆盖不到真实器件的时间结构。** 新器件的固件测试要覆盖两种时间结构：
  每步 80 周期（一个事务切成几十步）和每步 65536 周期（一步里塞二十来个事务）。
- **跨步持有的句柄不能是 `Vec` 下标**：`begin_step` 的 `retain` 会整体前移，第一块屏被删后第二块的下标就
  指向别人的收件箱。用单调 id（`I2cSeat`）。
- **HD44780 的移位方向按"显示"命名，和窗口相反**：`scrollDisplayLeft()` = 0x18（R/L 位是 0），
  显示左移 = 窗口在 DDRAM 里右移。光标移动（S/C=0）则是 R/L 直接对应 AC 的加减，两者别共用一个方向变量。
- **新元件的几何要在前端目检一次**：LCD 第一版 `GLASS_X = 24`，"VCC" 标签正压在第一个字符上，而测试全绿
  （没有一条断言画面）。测试电路里把电源线从端点往右拉也会横穿元件本体——端点在左边，线就该往左走。
- **点阵合并矩形不能跨字符格。** `dot_runs` 第一版让一行里的连续亮点跨过字符间隙继续合并，宽度又是按
  "亮点个数 × DOT" 累加而不是按坐标算，于是前一个字符最右列和后一个字符最左列同时亮时，后面的点整体左移——
  "Hello, Arduino!" 里 e/r/d/u/p/m 全部错位，而之前目检用的 "Hi" 恰好没有这种相邻，测试也全绿。
  回归测试 `every_dot_is_drawn_where_its_glyph_puts_it` 把矩形还原成点、和字模逐点比对。
  **教训：目检要用有代表性的内容，两个字母不够；点阵类元件都该有这种逐点比对的测试。**
- **测试电路字符串拼接要带换行。** `format!("{LCD}{SUPPLY}")` 里 `LCD` 常量末尾没有 `\n`，
  SUPPLY 的第一条导线被粘进了元件行，GND 没接上，症状是"供电正常但显示 unpowered/不出字"。
- **`-nostartfiles` 的手写汇编 fixture 必须自己设 SP**（ATmega328P 写 `SPL/SPH = 0x08FF`）：
  没有 crt0，复位后 SP 是 0，第一条 `rcall` 就把返回地址压在 0x00/0x01 上砸掉 r0/r1。
- **改完 `crates/` 必须 `wasm-pack build`**，否则前端 smoke 测的是旧模块（曾让"新接口不存在"被误判成前端 bug）。
- **`sync_pins` 一次只改一位**（元件按位调用），所以边沿检测必须用"新旧整字节异或"。
- **`write_data` 的特例拦截**：`PINx` 写忽略；`TIFR*`/`EIFR`/`PCIFR` 写 1 清零；`EECR`/`ADCSRA`/`UCSR0A`/`UDR0`/
  `SPDR`/`SPSR`/`TWCR`/`TWSR` 是自定义路径；`UBRR0H`/`EEARH` 有掩码；定时器 16 位低字节有高字节暂存。
  新增寄存器前先看这里。
- **程序读要经 `Avr::load()`**（不是 `read_data`）：读 `UDR0` 会消费一个接收字节并清 `RXC0`，
  读 `SPSR` 会为"随后访问 `SPDR` 清 `SPIF`"那一步上膛。`step()` 里所有程序读取都已切到 `load()`；
  `read_data()` 保持纯函数供外设内部使用。
- **fixture 必须有出处**：`.hex` 旁放 `.ino.txt`（或 `.S.txt`）原文，测试注释写清 `arduino-cli`/`avr-gcc`/库的版本。
- **元件几何固定**：`set_points()` 决定尺寸（Uno 176×240、LCD 16x2 262×86、LCD 20x4 310×126），拖拽长度不影响；但放置仍需非零拖拽
  （`creation_failed()` 丢弃零尺寸元件）。
- **`ScopeElm` 故意没实现 `measurement()`**（需要 `max_time_step`），别"顺手补上"。
- **两个前端都要跑 smoke。**
- **`board.txt` 里的开关 position：`0` = 闭合，`1` = 断开**（原版 `SwitchElm` 的注释就是这么写的）。
  一开始按直觉写成 `0`，按钮例子就成了"上电即按下"，是 Rust 测试抓出来的。
- **手写电路别让端点落在别的导线中段**：编辑器画线时会自动把导线切开，手写文件不会，
  于是顶点成了孤立节点、界面还会标"bad connection"。`board.txt` 的接地排是一段一段的，
  `arduino_examples.rs` 里也有一条 `bad_connection_list` 必须为空的断言兜住。
- **做 DS18B20 时踩的三处**：
  1. **同一总线上的另一个器件会让时隙晚结束。** 读时隙里一个器件回 0、另一个回 1 时，回 1 的那个要等对方放开（30 µs）才听到线变高，
     按"低电平宽度"判断就成了主机写的 0；搜索时这正好落在"读主机方向位"那一步，两个器件的搜索全乱。
     改成记住这个时隙是器件自己回答的（`read_slot`），结束时不当成写入。单元测试 `a_search_finds_two_parts_on_one_bus_lowest_branch_first`
     用两个器件和板子同一套 `Wiring` 兜住；只挂一个器件时测不出来。
  2. **暂存器的"保留"字节也有人读。** DallasTemperature 4.0.6 把"温度 0550h 且第 6 字节 0Ch"当成上电后没转换过，报 −127；
     所以上电读数在固件里是 −127 而不是 85，转换之后第 6 字节必须变（否则真实的 85 °C 也会被当成掉线）。
  3. **库本身读不出 −55 °C**：−55 °C 换成库的 1/128 度单位正好是 −7040，等于 `DEVICE_DISCONNECTED_RAW`，`getTempC` 返回 −127。
     这是库的行为，不是仿真的错；测试改用 −40 °C。
- **新增元件会让 `tests/measure.rs` 的 `every_kind_is_classified` 失败**，这是有意的守卫：把新 `ElmKind`
  归到 `MEASURING` 或 `NOT_MEASURING`。

---

## 4. 扩展方向与配方

### 候选方向

| 目标 | 现状与做法 |
|---|---|
| ~~**Grove SH1107**（128×128，I2C 0x3C）~~ | 已完成（261，`elm/oled.rs`）：16 页 × 128 列（2048 B）GDDRAM、单字节 `20h` 页寻址 / `21h` 纵向寻址、两字节 `DCh` 7 位起始行与 `D3h` 7 位显示偏移、`ADh` DC-DC 控制（上电默认开启）、支持 0x3C / 0x3D 地址切换。 |
| ~~**I²C 传感器**（MPU6050、BMP280、DS3231 等）~~ | 已完成：读方向改成了器件模型当场应答（`I2cTarget`），DS3231（246）、MPU-6050（247）、BMP280（251）在用，见 §1 的寄存器型 I²C 器件。 |
| ~~**HX711 / 红外接收**~~ | 已完成：HX711（248）、红外接收头与遥控器（249），见 §1。其他协议（RC5、Sony SIRC）可以照 `NecLink` 另写一个发送器。 |
| **外部上拉电阻（DS18B20 就是这样做的）** | 分段运行时，没有任何一方驱动的线读的是**上一步解出的节点电压**（`wire_level` 的 `settled`），不是"电阻把它拉到哪"。OneWire 库放开总线时用 `INPUT`（不开内部上拉），靠外部 4.7 kΩ；如果上一步结束时线正好被拉低，这一步里放开后仍会读成低。DHT22 没这个问题（Adafruit 库用 `INPUT_PULLUP`，板子的 `PullUp` 参与判定）。做法：把 DS18B20 做成常见的"模块板自带 4.7 kΩ 上拉"——放开时 `pin_output` 返回 `PullUp`，`stamp` 里也真的接 4.7 kΩ 到 VCC。 |
| ~~**TM1637 读按键**~~ | 已完成（`elm/ledmodules.rs`）：支持数据命令 `42h`（/ `46h`）在 DIO 上按 LSB 先出回送 8 位键码（无键 `0xFF`，`K1×SG1..SG8` 为 `0xF7..0xF0`，`K2×SG1..SG8` 为 `0xEF..0xE8`），兼容高电平与低电平两种采样时序，并在 `Tm1637Elm` 编辑框提供 16 键选择。 |
| ~~**MAX7219 八位数码管模块**~~ | 已完成（260，`elm/ledmodules.rs`，与 8×8 点阵共用 `Max7219` 芯片与 DOUT 级联逻辑）：按 MAX7219 位序（DP, A..G）映射到七段与小数点，从左到右绘位 7..0，信息栏显示 `[<text>]`（含 Code B 字母 H/L/P 与小数点）。 |
| ~~**蜂鸣器**~~ | 已完成（`elm/buzzer.rs`，dump type 238）：有源蜂鸣器只看电平，无源蜂鸣器按跳变记录量 `tone()` 的频率。为此修了 Timer2 的预分频表（此前三个定时器共用 Timer0/1 的 1/8/64/256/1024，数据手册 Timer2 是 1/8/32/64/128/256/1024；`tone(pin, 440)` 原先只有 55 Hz，D3/D11 上 `analogWrite` 的 PWM 慢 4 倍）。 |
| ~~**四位七段数码管（多路扫描）**~~ | 已完成（239，`elm/leds.rs`，见 §1）：小步长与静态电路沿用步末真实二极管电流；步内存在引脚跳变时改按 `pin_trace`（经 `series_peer` 穿透单个串联限流电阻）积分每段点亮占空比，大步长（如 65536/128000 周期/步）下也能稳定显示。 |
| ~~**SPM/自编程**（`SPMCSR` 0x57、向量 25）~~ | 已完成（`crates/circuit-core/src/avr/spm.rs`）：实现 128 字节（64 字）临时页缓冲、4 周期窗口保护、`PGERS`/`PGWRT` 经 `tick_peripherals` 4.5 ms 计时（按位与烧写并在页写后清缓冲）、`RWWSRE` 清除 `RWWSB`、`BLBSET` 读写锁位与熔丝位、`SIGRD` 读取 ATmega328P 签名字节（`1E 95 0F`）与振荡器校准字节，以及电平触发的 `SPM_READY`（向量 25）中断。 |
| ~~`web/` 的元件菜单加 LCD 条目~~ | 已完成：`web/src/elements.ts` 已同步完整的 `Microcontrollers` 分组（含开发板与全部 LCD/外设元件）及中文译文。 |

新的 dump type 从 **262** 起（Java 原版在这一段只用到 216，217–261 已被本仓库占用或预留：Uno、LCD 16x2 I2C、LCD 20x4 I2C、RGB LED、LED 条形图、74HC595、舵机、LCD 16x2、LCD 20x4、步进电机、A4988、HC-SR04、74HC165、DHT22、ESP32-C3-DevKitM-1、WS2812 灯带、ESP32-C3 Super Mini；234 DS18B20、235 SSD1306、236 TM1637、237 MAX7219、238 蜂鸣器、239 四位七段数码管；240–242 留给 `pico` 分支；243 矩阵键盘、244 旋转编码器、245 Arduino Nano、246 DS3231、247 MPU-6050、248 HX711、249 红外接收头与遥控器；250 原本留给单独的遥控器元件，没有用上，也不要再分配；251 BMP280、252 BH1750、253 PIR、254 双轴摇杆、255 L298N、256 28BYJ-48 + ULN2003、257 DS1307、258 带 AO/DO 的传感器模块、259 继电器模块、260 MAX7219 八位数码管、261 Grove SH1107 128×128 OLED）；分配前先
`grep` 一遍 `../circuitjs1/.../CirSim.java` 的 `case` 和本仓库 `crates/circuit-core/src/elm/`，确认没被用过。

### 配方 A：加一个 AVR 外设（P0–P3 每一步都是这么做的）

1. 从 `~/Library/Arduino15/packages/arduino/tools/avr-gcc/7.3.0-atmel3.6.1-arduino7/avr/include/avr/iom328p.h`
   取 SFR 数据地址与 `_VECTOR(n)` 号（**不要凭记忆**；I/O 地址 + 0x20 = 数据地址）；状态码之类取
   `avr/include/util/*.h`。
2. 在 `crates/circuit-core/src/avr/` 新建一个外设文件：寄存器常量（`pub`，便于测试与宿主）→ 状态结构 →
   tick → 中断线。在 `mod.rs` 接线：`Avr` 状态字段、`reset_cpu`、`tick_peripherals()`、`write_data`/`load`
   的拦截、`peripheral_irq()` / `clear_irq_source()`（向量字地址 `= 2 * n`）。
3. 单元测试：**手算期望值**（周期、标志、状态码、向量落点），注释写清出处。
4. 用 `arduino-cli` 编译真实 sketch 做 fixture（见 §5），`.hex` + `.ino.txt` 一起进仓库。
5. `tests/arduino.rs` 加 e2e：电路文本 + 手算断言（时序、位型、读数）。
6. 宿主要看得见的话：`Elm` trait 钩子 → `Session::*` → wasm `#[wasm_bindgen(js_name = ...)]` →
   前端面板 + smoke。
7. 全量验证（§0 的命令），同步 `docs/TECHNICAL.md` / ARCHITECTURE / 本文。

### 配方 B：加一个 I²C 从设备元件（LCD1602 I2C 就是这么做的）

1. **协议逻辑独立成纯结构体**（像 `Hd44780`、`Backpack`），不依赖元件与求解器。单元测试按**真实库发出的
   字节序列**驱动（先读库源码，把 `send`/`pulseEnable` 之类照抄成测试帮手），寄存器位映射要对照库源码核实。
2. **元件**（放 `elm/display.rs` 或按器件族新开文件）：
   - 端点至少 GND/VCC/SDA/SCL；`stamp` 里 VCC-GND 放一个负载电阻，SDA/SCL 各一个 1e8 Ω 到地（悬空不奇异）；
   - `start_iteration`：`self.seat = st.i2c.attach(sda 节点, scl 节点, 地址)`；
   - `step_finished`：由端点电压判断是否供电 → `st.i2c.take_inbox(seat)` 重放事件（供电时才生效）→
     `st.i2c.set_readable(seat, …)` 排好可读字节；
   - 地址做成编辑框里的选项，并写进 dump；尺寸在 `set_points` 里固定。
3. **注册**：`ElmKind` 变体 + `parent()`（挂 `CircuitElm`，不是 `ChipElm`）+ `ALL_KINDS`；
   家族文件导出 `create_ce` / `construct_element` / `is_ported` / `kind_for_type` / `OWNED_CLASSES`，
   在 `elm/registry.rs` 的四处分发里接上；`tests/measure.rs` 里分类。
4. **渲染**：点阵按行合并成矩形但不跨像素格/字符格，宽度按坐标算；加一条"矩形还原成点、逐点比对"的测试；
   在前端用**有代表性的内容**目检一次（多字符、相邻笔画、两行）。
5. **测试**：`tests/display.rs` 式的电路级测试（接线决定能否通信、没供电不工作、地址不对没反应、保存重载）+
   两种时间结构的固件全链路（每步 80 周期；每步 65536 周期）。时间相关的断言先逐步实测再写。
6. **前端**：`web-next/src/lib/elements.ts` 菜单条目 + `i18n.ts` 三种语言文案；重建 wasm，两个 smoke。
7. **示例**（可选）：按 `docs/ARDUINO_EXAMPLES.md` 加一个，需要自己电路板的在生成器 `BOARDS` 里登记。
8. 全量验证，同步 `docs/TECHNICAL.md`（状态表、Layout 表、器件说明）、README 的元件清单、ARCHITECTURE、`docs/DEVIATIONS.md`、本文。

---

## 5. 工具链与 fixture 生成

```bash
CLI=/opt/homebrew/bin/arduino-cli                     # arduino:avr@1.8.8 已装
GCC=~/Library/Arduino15/packages/arduino/tools/avr-gcc/7.3.0-atmel3.6.1-arduino7/bin

# 用到的第三方库（安装由用户执行）
$CLI lib install "LiquidCrystal_I2C@2.0.0"            # 装在 ~/Documents/Arduino/libraries/
$CLI lib install "LiquidCrystal@1.0.7" "Servo@1.3.0"  # 并口 LCD 与舵机的库测试 fixture
$CLI lib install "Stepper@1.1.3" "AccelStepper@1.64"  # 步进电机的库测试 fixture

# 编译一个 sketch（--output-dir 里会出 .hex；sketch 必须在同名目录里）
mkdir -p /tmp/unofw/foo && cp foo.ino /tmp/unofw/foo/
$CLI compile --fqbn arduino:avr:uno --output-dir /tmp/unofw/foo /tmp/unofw/foo/foo.ino
cp /tmp/unofw/foo/foo.ino.hex crates/circuit-core/tests/fixtures/foo_uno.hex
cp /tmp/unofw/foo/foo.ino     crates/circuit-core/tests/fixtures/foo_uno.ino.txt

# 手写汇编 fixture（不依赖第三方库；记得自己设 SP，见 §3）
$GCC/avr-gcc -mmcu=atmega328p -nostartfiles -nodefaultlibs -o foo.elf foo.S
$GCC/avr-objcopy -O ihex foo.elf foo.hex

# 反汇编核对指令/向量真值
$GCC/avr-objdump -d /tmp/unofw/foo/foo.ino.elf | less
```

时序换算（16 MHz，Uno）：`delay(ms)` = `16000 * ms` 周期；`Serial.begin(9600)` 走 U2X：
`UBRR = (F_CPU/4/baud - 1)/2 = 207`，每位 `8*208 = 1664` 周期（模式里按 `UBRR+1` 算），一帧 10 位 = 16_640。
`micros()` 依赖 Timer0 溢出中断（`/64`、模式 3）。`SPI.begin()` 后 `SPCR = 0x50`（`SPR1:SPR0 = 00`）
→ 分频 4，一次 `SPI.transfer` 8 个 SCK 周期 = 32 周期。`Wire.begin()` 后 `TWBR = 72`、`TWPS = 00`
→ 一个 SCL 周期 `16 + 2*72 = 160` 周期，一个字节 9 个周期 = 1440；一次"START + 地址 + 1 字节 + STOP"
的 I²C 事务 = 3200 周期。`LiquidCrystal_I2C::init()` 先 `delay(50) + delay(1000)`（1680 万周期），
每写一个字节是 6 个事务。
（单元测试里的 `begin_serial` 帮手故意用 `UBRR = 208`，所以那边的帧长是 16_720——两个数字都对，
别拿一个去核对另一个。）

每步周期数的选择：默认 80（= 16 MHz × 5 µs）；示例板 `board.txt` 用 8000；固件里有长延时的用 65536
（4.096 ms 固件时间/步，`board-lcd.txt` 与真实 blink/LCD 测试都用它）。浏览器里实测 65536 时约每秒 130 步，
固件跑到真机速度的一半左右。

---

## 6. 文件地图

| 路径 | 作用 |
|---|---|
| `crates/circuit-core/src/avr/` | AVR 核，一个外设一个文件（`mod.rs` 芯片骨架：状态、复位、数据空间分派、运行循环与中断调度；`cpu.rs` 指令解码器；`timers.rs` / `usart.rs` / `spi.rs` / `twi.rs` / `eeprom.rs` / `adc.rs` / `interrupts.rs` 各自带着寄存器、状态、tick、中断线和测试；`pins.rs` 带周期戳的引脚变化日志；`hex.rs` Intel HEX 与固件装载；`base64.rs` 电路文件里的固件载体；`testutil.rs` 测试共用的汇编帮手） |
| `crates/circuit-core/src/elm/arduino.rs` | Uno 元件：排针几何、GPIO 桥（`do_step`/`step_finished`）、A4/A5 的 I²C 接入、dump/undump、绘制、`pin_debug` |
| `crates/circuit-core/src/i2c.rs` | 元件之间的事务级 I²C 总线：`attach`（从设备登记）/ `snapshot`（主设备看到谁）/ `deliver`（把事件路由给被寻址的那个）/ `begin_step`（掉线清理，由 `sim.rs` 每步调用） |
| `crates/circuit-core/src/pin_trace.rs` | 引脚跳变分发：`watch` / `announce` / `publish` / `read`（带游标）/ `join`（标签节点分组）/ `begin_step` / `clear`；接收端 `LogicInputs`（按周期对齐回放）、发布端 `OutputTraces` |
| `crates/circuit-core/src/elm/display.rs` | 显示器件家族：`Hd44780` 控制器、`Backpack`（PCF8574）、A00 5×8 字库、`dot_runs` 点阵合并、共用的 `draw_glass`、`LcdI2cElm`（218 / 219）与 `LcdParallelElm`（224 / 225），由 `LcdPanel` 区分尺寸 |
| `crates/circuit-core/src/elm/oled.rs` | OLED 模块：`Ssd1306` 控制器（I²C 控制字节、命令集、GDDRAM、屏上像素映射）、`pixel_runs` 按行合并、`Ssd1306Elm`（235） |
| `crates/circuit-core/src/elm/ledmodules.rs` | 带驱动芯片的 LED 显示模块：共用的七段绘制 `draw_digit` 与 `segment_char`、`Tm1637` / `Tm1637Elm`（236）、`Max7219` / `Max7219Elm`（237） |
| `crates/circuit-core/tests/ledmodules.rs` | LED 显示模块在真实电路里：`TM1637Display` 逐步比对显示寄存器、LedControl 驱动两片级联的 MAX7219（都排列元件顺序与每步周期数）、无电源 |
| `crates/circuit-core/tests/oled.rs` | OLED 在真实电路里：Adafruit 库画图后 GDDRAM 逐字节比对（排列元件顺序与每步周期数）、反显/调暗/关显示、地址不对、无电源 |
| `crates/circuit-core/tests/arduino.rs` | e2e：15 个测试，9 组真实固件 + 手算时序 |
| `crates/circuit-core/tests/display.rs` | 显示元件在真实电路里：I2C 模块的接线/供电/地址/往返/改地址与三段固件全链路（含 20x4）；并口模块的 E 锁存、无电源、手写 4 位协议与 `LiquidCrystal` 真实库 |
| `crates/circuit-core/src/elm/leds.rs` | LED 封装元件：`Channel`（一个管芯 + 按帧平均）、`RgbLedElm`（220）、`LedBarGraphElm`（221）、`SevenSeg4Elm`（239） |
| `crates/circuit-core/tests/leds.rs` | LED 封装元件在真实电路里：共阴/共阳、按帧平均、条形图分段、Uno 的 `analogWrite` 调光、四位七段数码管的多路扫描 |
| `crates/circuit-core/src/elm/shift.rs` | 移位寄存器：`Hc595` / `Hc595Elm`（222），回放输入并发布输出跳变；`Hc165` / `Hc165Elm`（229），实现 `PinDevice` |
| `crates/circuit-core/src/elm/servo.rs` | 舵机：脉宽测量与角度换算、`ServoElm` 元件（223） |
| `crates/circuit-core/tests/shift.rs` | 移位寄存器在真实电路里：595 手动时钟、并联时钟、无电源、Uno 驱动两片级联；165 手动装入移出、无电源、Uno 读两片级联（都排列四种元件顺序） |
| `crates/circuit-core/tests/servo.rs` | 舵机在真实电路里：方波源、无电源、Uno 手写脉冲、`Servo` 真实库 |
| `crates/circuit-core/src/elm/stepper.rs` | 步进电机与 A4988：`field`/`Rotor`（线圈方向 → 半步位置）、`Translator`（步进表、MS 引脚、最近半步的线圈方向）、`StepperMotorElm`（226）、`A4988Elm`（227） |
| `crates/circuit-core/tests/stepper.rs` | 步进电机与 A4988 在真实电路里：逻辑输入拨线圈与驱动器、ENABLE/VMOT/RESET、Uno 经 A4988 与直接驱动（排列元件顺序） |
| `crates/circuit-core/src/elm/motor_driver.rs` | L298N 双 H 桥电机驱动模块：`DutyMeter`（按整个 PWM 周期量占空比）、`L298nElm`（255） |
| `crates/circuit-core/src/elm/uln2003.rs` | 28BYJ-48 步进电机与 ULN2003 驱动板：`phase_field`（四相 → 场的位置）、`Uln2003StepperElm`（256） |
| `crates/circuit-core/tests/uln2003.rs` | ULN2003 在真实电路里：每相电流、无电源不转、Uno 用 `Stepper` 库正转四分之一圈再反转半圈（两种元件顺序） |
| `crates/circuit-core/tests/motor_driver.rs` | L298N 在真实电路里：正转/反转/刹车/关断、电源电流、带直流电机正反转、Uno 用 `analogWrite` 调速（每步读数不跳） |
| `crates/circuit-core/src/pin_device.rs` | 当场应答：`PinDevice` trait、`Wiring`（按节点建网络、告知器件、沿只有器件的网络传递、算板子读到的电平）、`combine` / `wire_level` |
| `crates/circuit-core/src/elm/sensors.rs` | 传感器：`Hcsr04` / `Hcsr04Elm`（228）、`Dht22` / `Dht22Elm`（230）、`Ds18b20` / `Ds18b20Elm`（234，含 1-Wire 的 `crc8`） |
| `crates/circuit-core/src/elm/hx711.rs` | 称重：`Hx711`（按板子时钟的转换、移位与掉电）/ `Hx711Elm`（248） |
| `crates/circuit-core/tests/hx711.rs` | HX711 在真实电路里：手写的 bogde 读法读三种增益、掉电恢复、运行中改重量、无电源、不接板子 |
| `crates/circuit-core/src/elm/infrared.rs` | 红外：`frame_marks` / `repeat_marks`（NEC 的载波段）、`NecLink`（按 108 ms 节拍排队的发送与接收头输出）、`IrReceiverElm`（249） |
| `crates/circuit-core/tests/infrared.rs` | 红外接收头在真实电路里：画布上按遥控器、手写 NEC 解码草图、地址、连点、不接板子、无电源 |
| `crates/circuit-core/src/elm/i2c_sensors.rs` | 寄存器型 I²C 器件：`Ds3231` / `Ds3231Elm`（246）、`Mpu6050` / `Mpu6050Elm`（247）、`Bmp280Calibration`（数据手册的补偿公式）/ `Bmp280`（反算原始值、强制与正常模式计时）/ `Bmp280Elm`（251）、`Bh1750`（操作码型，不是寄存器型）/ `Bh1750Elm`（252） |
| `crates/circuit-core/tests/sensors.rs` | 传感器在真实电路里：Uno 的 `pulseIn` 测回波、照 Adafruit 算法读 DHT22、DallasTemperature 读一个和两个 DS18B20（都排列元件顺序与每步周期数）、运行中改读数、逻辑输入触发、无电源 |
| `crates/circuit-core/tests/arduino_examples.rs` | 5 个随仓库发布的示例电路：LED 依次点亮 / 按钮跟随 / 串口回显 / LCD 问候与秒数 / 串口文字上屏、换行上卷、按钮清屏 + 无坏连接 |
| `crates/circuit-core/tests/fixtures/` | 20 组 `.hex` + `.ino.txt`（清单见 §1 的状态表），外加 `lcd_i2c_uno.{hex,S.txt}`（手写汇编） |
| `crates/circuit-core/tests/harness/mod.rs` | 电路 harness：`Circuit::new` / `c.v(x,y)` / `c.run_until(t)` / `assert_clean` |
| `assets/arduino/` | 示例的草图、电路板（`board.txt`、`board-lcd.txt`）、生成出来的 `<name>.txt` |
| `scripts/build-arduino-examples.mjs` | 编译草图并把固件拼进电路板（`BOARDS` 指定非默认电路板；`--check` 查过期） |
| `crates/circuit-wasm/src/session.rs` | 宿主门面 `Session`（wasm 的 `Sim` 委托到这里）；Arduino 段落含 `upload_firmware_hex` / `take_arduino_serial` 等 + 测试 |
| `crates/circuit-wasm/src/lib.rs` | `#[wasm_bindgen]` 导出（`js_name` 小驼峰） |
| `web-next/src/components/SerialConsole.svelte` | 新前端的串口控制台面板（每帧排空、上传、输入、清空） |
| `web/src/serial-console.ts` | 参考前端的串口控制台：画布下方一条，无板子时整条消失 |
| `web-next/src/lib/elements.ts` / `i18n.ts` | 元件菜单（"Microcontrollers"分组）与三种语言文案 |
| `web-next/src/lib/circuit-zh.ts` | 示例电路的中文名与说明 |
| `web-next/src/lib/sim-api.ts` | `SimLike` 中可选方法的声明（wasm 接口漂移在这里被抓到） |
| `web-next/scripts/smoke.mjs` | 浏览器行为验收，含 Arduino 段落 |
| `web/scripts/smoke.mjs` | 参考前端的验收，含串口段落（例子能打开、打印、回显、无板子时消失） |
| `docs/TECHNICAL.md` / `ARCHITECTURE.md` / `docs/DEVIATIONS.md` / `docs/PITFALLS.md` | 状态表、设计说明、偏离与踩坑的全局清单；加外设或器件后**必须**同步 |
