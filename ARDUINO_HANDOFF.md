# Arduino Uno 仿真：进度交接（工作文档）

> **这不是长期设计文档。** 事实来源是 `README.md`（构建/状态/保真取舍）与 `ARCHITECTURE.md`
> （为什么这样分层）。本文只回答三件事：**现在到哪了、下一步怎么做、别再踩哪些坑**。
> Arduino 这条线收尾（或转交他人）后请删除本文，把结论并进 README / ARCHITECTURE。

分支 `arduino-uno`（基线 `main` = `5c0c501`）；全部提交见 `git log --oneline main..HEAD`，本文件是其中最后一个（或倒数第二个）提交。

---

## 0. 一分钟接手

```bash
cd /Users/xvan/agent-home/circuitjs/circuitjs-rs

cargo test -p circuit-core          # 期望：全绿（lib 448 + arduino e2e 11 + 语料库等 15 个桶）
cargo test -p circuit-wasm          # 期望：68 passed
cargo clippy --workspace --all-targets   # 期望：0 warning

# 语料库（330 个示例电路）必须保持 100% 识别
cargo run --release -p circuit-core --example corpus_report
# 期望：element lines 8897 (0 skipped, 100.0% recognised)；unported dump types 为空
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

`../circuitjs1/`（Java 原版，只读）**没有任何 Arduino/AVR 代码**——这块是纯新增，
规范来源是 AVR 指令集手册 + ATmega328P 数据手册 + Arduino core 源码 + `avr-libc` 头文件，不是 Java 移植。

---

## 1. 现在到哪了

| 层 | 文件 | 行数 | 内容 |
|---|---|---|---|
| AVR 核 | `crates/circuit-core/src/avr.rs` | 3832 | 指令集、数据空间、HEX/base64、中断、定时器、ADC、外部中断、EEPROM、USART |
| 元件 | `crates/circuit-core/src/elm/arduino.rs` | 675 | Uno 排针、GPIO 桥、固件载体、dump/undump |
| e2e 测试 | `crates/circuit-core/tests/arduino.rs` | 352 | 11 个测试，6 个真实固件 |
| fixture | `crates/circuit-core/tests/fixtures/*_uno.{hex,ino.txt}` | — | 5 组（blink / adc / interrupts / eeprom / serial） |
| 宿主 API | `crates/circuit-wasm/src/{session,lib}.rs` | +146 | 上传/固件信息/串口收发/EEPROM |
| 新前端 | `web-next/src/components/SerialConsole.svelte` | 258 | 串口控制台面板 |

相对 `main` 的总量：**27 文件、+5865/-2**。

### 已实现

**指令集（`step()`）**：AVR 全部常用指令，含 `LDD/STD`（6 位位移）、`LPM/ELPM`、`MUL` 族、
跳过类（`CPSE/SBRC/SBRS/SBIC/SBIS`）、`IJMP/ICALL`、`JMP/CALL`、`XCH/LAS/LAC/LAT`。
`SLEEP`/`WDR` 只消耗周期（无电源状态与看门狗）；`DES` 等 328P 未定义的编码当 nop
（擦除后的 flash `0xFFFF` 也走这条，所以未写的 flash 无害）。

**时间与中断模型**：`run(budget)` 循环，取向量前每指令检查；向量字地址 `= 2 * _VECTOR(n)`
（`TIMER0_OVF` = `_VECTOR(16)` → 字 0x20，已用 `avr-gcc` 链接产物核对）。中断是**电平式**：
外设给 `flag && enable`，核心取最小向量号，进入向量时清掉"提出请求的那个标志"。

**定时器 0/1/2**：预分频（CS=6/7 视为停）、normal/CTC/fast PWM/phase correct、TOP = 0xFF / OCRnA / ICR1、
比较输出脚 D5/D6/D9/D10/D11/D3、16 位寄存器高字节暂存、`TIFR` 写 1 清零、写 CS 重置预分频相位。
PWM 引脚电平由**计数位置推导**（`pwm_pin`），所以中途改 `TCNT`/`OCR` 不会翻转反。

**ADC**：`ADMUX/ADCSRA/ADCSRB/ADCL/ADCH/DIDR0`（0x7C/0x7A/0x7B/0x78/0x79/0x7E），向量 21。
转换在**开始时**锁存（起始周期、采样保持电压、参考源、`ADLAR`），13 个 ADC 时钟后完成，
`ADSC` 清零、结果入 `ADCL/ADCH`、`ADIF` 置位。参考源：AREF 引脚 / AVcc / 内部 1.1 V；
通道 0..7、14（bandgap 自测）、15（GND）；通道 8（温度）返回 0。`ADIF` 写 1 清零；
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

**元件（`elm/arduino.rs`）**：dump type **217**、类名 `ArduinoUnoElm`、28 排针
（0..13 = D0..D13，14 = AREF，15..20 = A0..A5，21 = IOREF，22 = RST，23 = 3V3，24 = 5V，
25/26 = GND，27 = VIN）。21 个驱动（20 个 I/O + RESET 上拉），各占一个内部节点与一个电压源；
引脚电阻：驱动 1 Ω / 输入上拉 40 kΩ / 释放 1e8 Ω / RESET 20 kΩ 上拉；逻辑阈值 2.5 V。
`cycles_per_step` 默认 80（= 16 MHz × 默认 5 µs）。RESET 低于 1 V 时保持并重新武装 CPU。
线路格式：`217 x1 y1 x2 y2 flags cycles_per_step image_start base64|-`（固件用 URL-safe base64：
分词器 delim 含 `+`，标准 base64 会被切断）。

**宿主 API**：
- `Elm` trait：`load_firmware_hex` / `firmware_info` / `take_serial` / `serial_input` / `eeprom`
- wasm `Sim`：`uploadArduinoHex` / `arduinoFirmware` / `takeArduinoSerial` / `arduinoSerialInput` / `arduinoEepromHex`
- web-next：Draw 菜单新增 `Microcontrollers` 分组 + `SerialConsole.svelte`（按 kind 识别板子、
  每帧排空、上传 .hex、输入回车发送、EEPROM/固件状态行）

### 现在能用什么 / 不能用什么

可用：`millis/micros/delay/delayMicroseconds`、`digitalRead/Write`、`pinMode`、
`analogRead`（A0..A5）、`analogWrite`/`tone`（定时器 PWM）、`attachInterrupt`（引脚 2/3 = INT0/INT1，
其他引脚要走 PCINT 的库）、`EEPROM.read/write/put/get`、`Serial.begin/print/println/write/available/read/flush`
（含 `begin(baud, config)`）、`pulseIn`（Arduino 用轮询实现，不依赖输入捕获）。

不可用/未建模：`SPI`、`Wire`(TWI)、`analogRead` 的片内温度通道（返回 0）、
输入捕获硬件路径（`ICR1`/`ICP1`/向量 10）、`EEPROM` 自编程（`SPM` 是 no-op）。

---

## 2. 有意偏离（都在代码注释与 README/ARCHITECTURE 里写明）

1. **时间模型**：以仿真时间为基准，`cycles_per_step` 每个被接受的时间步执行一次 → 固件相对墙钟是慢放。
   16 MHz 只在"每步周期数 ÷ 步长"这个意义上存在（默认 80 / 5 µs 正好是 16 MHz）。
2. **引脚边沿按时间步采样**：`sync_pins` 一次一步，比时间步窄的脉冲可能看不见。
3. **ADC**：固定 13 个 ADC 时钟（首次 25 未建模）；无噪声、无失调；温度通道不采样。
4. **EEPROM 写入时长**按数据手册（3.4/1.8 ms），以 CPU 周期计（假设 16 MHz）。
5. **USART**：不建模帧错误/奇偶错误上报（`FE0/DOR0/UPE0` 恒 0）；接收端是宿主喂入的队列，不是引脚波形。
6. **PCINT14**（PC6 = RESET 引脚）不参与：元件只把 PC0-PC5 喂给端口。
7. **无 `SPI`/`TWI`/模拟比较器/看门狗**：`ANALOG_COMP`(23)、`TWI`(24)、`SPI_STC`(17) 向量存在但无人触发。

---

## 3. 踩过的坑（别重踩）

- **`LDD/STD` 位移解码（`ld_disp`）**：6 位位移的低 3 位在 op[2:0]、中 2 位在 op[11:10]、最高位在 op[13]。
  旧掩码 `0x30` 丢掉了 op[10]，于是位移 bit3 被清零——`std Z+26` 变 `std Z+18`，
  编译器访问结构体第 8 字节之后的字段全错位（`Serial.begin` 的 C++ 构造函数因此清掉了自己的寄存器指针）。
  **教训：单元测试只用手写小位移，覆盖不到这条路径；加外设时一定要编译真实 sketch 打一遍。**
  真值来自汇编器：`avr-as` 把 `std Z+q, r0` 编成 `0x8200 | (q&0x20)<<8 | (q&0x18)<<7 | (q&7)`。
  回归测试 `ldd_and_std_reach_the_whole_six_bit_displacement` 覆盖 0/1/7/8/15/24/31/56/63 + Y/Z。
- **改完 `crates/` 必须 `wasm-pack build`**，否则前端 smoke 测的是旧模块（曾让"新接口不存在"被误判成前端 bug）。
- **`sync_pins` 一次只改一位**（元件按位调用），所以边沿检测必须用"新旧整字节异或"。
- **`write_data` 的特例拦截**：`PINx` 写忽略；`TIFR*`/`EIFR`/`PCIFR` 写 1 清零；`EECR`/`ADCSRA`/`UCSR0A`/`UDR0`
  是自定义路径；`UBRR0H`/`EEARH` 有掩码；定时器 16 位低字节有高字节暂存。新增寄存器前先看这里。
- **程序读要经 `Avr::load()`**（不是 `read_data`）：读 `UDR0` 会消费一个接收字节并清 `RXC0`。
  `step()` 里所有程序读取都已切到 `load()`；`read_data()` 保持纯函数供外设内部使用。
- **fixture 必须有出处**：`.hex` 旁放 `.ino.txt` 原文，测试注释写清 `arduino-cli`/`avr-gcc` 版本。
- **元素几何固定**：`set_points()` 决定尺寸（176×240），拖拽长度不影响；但放置仍需非零拖拽
  （`creation_failed()` 丢弃零尺寸元件）。
- **`ScopeElm` 故意没实现 `measurement()`**（需要 `max_time_step`），别"顺手补上"。
- **两个前端都要跑 smoke**；`web/`（参考前端）**还没有**串口控制台面板，这是已知缺口，不是回归。

---

## 4. 下一步（P3）

推荐顺序（小的先做，SPI 最小、TWI 最大）：

| # | 目标 | 关键寄存器 / 向量 | 做法要点 |
|---|---|---|---|
| 1 | **SPI 主模式** | `SPCR` 0x4C、`SPSR` 0x4D、`SPDR` 0x4E、向量 17 | 写 `SPDR` 启动 8 位移位（`SPI2X` 影响时钟分频但模型里可只记"一次传输占用 N 周期"）；完成后置 `SPIF`（读 `SPSR` 后再读 `SPDR` 才清）；`SPI.transfer` 忙等 `SPIF`。e2e：MOSI/SCK 需要外部从设备，或用 `SPDR` 回环（`MSTR` + 断言移位结果） |
| 2 | **片内温度通道** | ADC `MUX=8`（现返回 0） | 返回一个 1.1 V 附近的合理值并注明"非校准值"即可；单元测试断言代码值范围而不是精确值 |
| 3 | **输入捕获** | `TCCR1B` 的 `ICNC1/ICES1`、`ICR1`、`ICF1`、ICP1 = **D8/PB0**、向量 10 | 复用 `sync_pins` 的边沿检测（同 PCINT 那套），捕获时把 `TCNT1` 写进 `ICR1` 并置 `ICF1`；噪声消除器可不建模并注明 |
| 4 | **TWI 主发送** | `TWBR` 0xB8、`TWCR` 0xBC、`TWSR` 0xB9、`TWDR` 0xBB、`TWAR` 0xBA、向量 24 | 状态机：START → SLA+W → 数据 → STOP，每步把状态码写进 `TWSR` 并置 `TWINT`；`Wire.endTransmission()` 最常用。e2e 可用同一 Uno 的两个 TWI 元件？不行——用软件模拟从机太复杂，建议只用单元测试手算状态码序列，e2e 只验证"不挂起" |
| 5 | **SPM/自编程** | `SPMCSR` 0x57（`_SFR_IO8(0x37)`）、向量 25 | 只在 bootloader 场景需要；可最后做或不做（现状 no-op，需在 README 注明） |

**加外设的固定配方**（P2 每一步都是这么做的）：

1. 从 `~/Library/Arduino15/packages/arduino/tools/avr-gcc/7.3.0-atmel3.6.1-arduino7/avr/include/avr/iom328p.h`
   取 SFR 数据地址与 `_VECTOR(n)` 号（**不要凭记忆**；I/O 地址 + 0x20 = 数据地址）。
2. `avr.rs` 里加：寄存器常量（`pub`，便于测试与宿主）→ 状态结构 → `tick_peripherals()` 推进 →
   `write_data` 拦截 → `peripheral_irq()` / `clear_irq_source()` 接线（向量字地址 `= 2 * n`）。
3. 单元测试：**手算期望值**（周期、标志、状态码、向量落点），注释写清出处。
4. 用 `arduino-cli` 编译真实 sketch 做 fixture（见 §5），`.hex` + `.ino.txt` 一起进仓库。
5. `tests/arduino.rs` 加 e2e：电路文本 + 手算断言（时序、位型、读数）。
6. 宿主要看得见的话：`Elm` trait 钩子 → `Session::*` → wasm `#[wasm_bindgen(js_name = ...)]` →
   web-next 面板 + smoke。
7. 全量验证（§0 的命令）→ **按阶段提交**（一个外设一个提交，或"核心 / 真实固件测试 / 文档"三段）。

---

## 5. 工具链与 fixture 生成

```bash
CLI=/opt/homebrew/bin/arduino-cli                     # arduino:avr@1.8.8 已装
GCC=~/Library/Arduino15/packages/arduino/tools/avr-gcc/7.3.0-atmel3.6.1-arduino7/bin

# 编译一个 sketch（--output-dir 里会出 .hex）
mkdir -p /tmp/unofw/foo && cp foo.ino /tmp/unofw/foo/
$CLI compile --fqbn arduino:avr:uno --output-dir /tmp/unofw/foo /tmp/unofw/foo/foo.ino
cp /tmp/unofw/foo/foo.ino.hex crates/circuit-core/tests/fixtures/foo_uno.hex
cp /tmp/unofw/foo/foo.ino     crates/circuit-core/tests/fixtures/foo_uno.ino.txt

# 反汇编核对指令/向量真值
$GCC/avr-objdump -d /tmp/unofw/foo/foo.ino.elf | less
```

时序换算（16 MHz，Uno）：`delay(ms)` = `16000 * ms` 周期；`Serial.begin(9600)` 走 U2X：
`UBRR = (F_CPU/4/baud - 1)/2 = 207`，每位 `8*208 = 1664` 周期（模式里按 `UBRR+1` 算），一帧 10 位。
`micros()` 依赖 Timer0 溢出中断（`/64`、模式 3）。

---

## 6. 文件地图

| 路径 | 作用 |
|---|---|
| `crates/circuit-core/src/avr.rs` | AVR 核全部内容。分节：数据空间布局 → 核（`Avr`）→ 中断/外设推进 → 定时器 → USART0 → EEPROM → 外部/PCINT → ADC → Intel HEX → base64 → tests |
| `crates/circuit-core/src/elm/arduino.rs` | Uno 元件：排针几何、GPIO 桥（`do_step`/`step_finished`）、dump/undump、绘制、`pin_debug` |
| `crates/circuit-core/tests/arduino.rs` | e2e：真实固件 + 手算时序 |
| `crates/circuit-core/tests/fixtures/` | 5 组 `.hex` + `.ino.txt`（blink / adc / interrupts / eeprom / serial） |
| `crates/circuit-core/tests/harness/mod.rs` | 电路 harness：`Circuit::new` / `c.v(x,y)` / `c.run_until(t)` / `assert_clean` |
| `crates/circuit-wasm/src/session.rs` | 宿主门面 `Session`（wasm 的 `Sim` 委托到这里）；Arduino 段落含 `upload_firmware_hex` / `take_arduino_serial` 等 + 测试 |
| `crates/circuit-wasm/src/lib.rs` | `#[wasm_bindgen]` 导出（`js_name` 小驼峰） |
| `web-next/src/components/SerialConsole.svelte` | 串口控制台面板（每帧排空、上传、输入、清空） |
| `web-next/src/lib/sim-api.ts` | `SimLike` 中可选方法的声明（wasm 接口漂移在这里被抓到） |
| `web-next/scripts/smoke.mjs` | 浏览器行为验收，含新加的 Arduino 段落 |
| `README.md` / `ARCHITECTURE.md` | 状态表与设计说明；加外设后**必须**同步 |

## 7. 提交历史（本分支）

```
（本文件的提交）  Hand the Arduino work over in writing
2b86f68 Document the peripherals P2 added
b1644af Show a sketch's serial output in the new front-end
87cb492 Expose the Uno's console through the host API
92adb6e Give the Uno a serial port the host can read
9a3563d Decode the whole six-bit LDD/STD displacement
03448dd Persist a kilobyte of EEPROM, with the write's real timing
7d83d13 Watch the pins for edges: INT0/INT1 and pin change
3689e80 Give the Uno an analog-to-digital converter
562b1e8 Document the timers and the interrupt path
2bdfffc Run a real Arduino sketch end to end
2ff4cd1 Add the timer/counters and route their interrupts
8ec3d85 Document the AVR core and the Uno's timing model
cefe3f2 Test the Uno end to end with real avr-gcc firmware
f2e6f5b Add an ATmega328P core and the Arduino Uno element
```

P0 = `f2e6f5b`..`8ec3d85`（核心 / 测试 / 文档），P1 = `2ff4cd1`..`562b1e8`（定时器 / 真实固件 / 文档），
P2 = `3689e80`..`2b86f68`（ADC → 外部中断 → EEPROM → UART → LDD 修复 → wasm → 前端 → 文档）。

工作区仅剩两个与本次无关的未跟踪文件：`.playwright-mcp/`、`repro1.png`（**不要提交**）。

## 8. 还没提交的 / 待办

- 未提交：无（工作区干净，见上）。
- 未做：`web/`（参考前端）的串口控制台面板——核心与 wasm 已齐备，照 `web-next` 的做法加即可；
  但注意 `web/` 是行为契约，加功能不要让它退化。
- 未做：`README.md`/`ARCHITECTURE.md` 里"示波器 FFT/X-Y 在 `web/` 未接"等既有 TODO 与本线无关，别混进来。
