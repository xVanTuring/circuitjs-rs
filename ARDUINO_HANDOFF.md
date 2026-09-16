# Arduino Uno 仿真：进度交接（工作文档）

> **这不是长期设计文档。** 事实来源是 `README.md`（构建/状态/保真取舍）与 `ARCHITECTURE.md`
> （为什么这样分层）。本文只回答三件事：**现在到哪了、下一步怎么做、别再踩哪些坑**。
> Arduino 这条线收尾（或转交他人）后请删除本文，把结论并进 README / ARCHITECTURE。

分支 `arduino-uno`（基线 `main` = `5c0c501`）；全部提交见 `git log --oneline main..HEAD`（§7 有全量清单，
本文件的更新随 P3 的收尾一起提交）。

---

## 0. 一分钟接手

```bash
cd /Users/xvan/agent-home/circuitjs/circuitjs-rs

cargo test -p circuit-core          # 期望：全绿（lib 473 + arduino e2e 14 + 语料库等 15 个桶）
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
| AVR 核 | `crates/circuit-core/src/avr/` | 5000（12 文件） | 指令集、数据空间、HEX/base64、中断、定时器、ADC、外部中断、EEPROM、USART、SPI、TWI、输入捕获 |
| 元件 | `crates/circuit-core/src/elm/arduino.rs` | 675 | Uno 排针、GPIO 桥、固件载体、dump/undump |
| e2e 测试 | `crates/circuit-core/tests/arduino.rs` | 461 | 14 个测试：8 组 `arduino-cli` 固件 + 3 段手写汇编 + 空板/上传等 |
| fixture | `crates/circuit-core/tests/fixtures/*_uno.{hex,ino.txt}` | — | 8 组（blink / adc / interrupts / eeprom / serial / spi / capture / twi） |
| 宿主 API | `crates/circuit-wasm/src/{session,lib}.rs` | +146 | 上传/固件信息/串口收发/EEPROM |
| 示例电路 | `assets/arduino/` | — | 3 个能直接从菜单打开的例子（流水灯 / 按钮点灯 / 串口回显）+ 生成器 + 行为测试 |
| 串口控制台 | `web-next/…/SerialConsole.svelte`、`web/src/serial-console.ts` | 258 + 300 | 两个前端各一套，同一对核心接口 |

相对 `main` 的总量：**42 文件、+9800 上下**（`git diff --stat main..HEAD` 为准）。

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

**输入捕获（Timer1）**：ICP1 = PB0 = **D8**，`ICES1` 选边沿，捕获把 `TCNT1` 抄进 `ICR1` 并置
`TIFR1` 的 bit 5（`ICF1`），向量 10 由此上线。边沿检测复用 `sync_pins` 的"新旧整字节异或"（同 PCINT）。
噪声消除器 `ICNC1` 不建模——本核一个时间步只采一次引脚，比它滤的四次采样粗得多，没有东西可滤。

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
START/STOP 各 1 个周期、一个字节 9 个。**总线上没有从设备，模型也不编一个**：每个地址字节都被 NACK，
`TWSR` 报 `TW_MT_SLA_NACK` 0x20 / `TW_MR_SLA_NACK` 0x48，于是 `Wire.endTransmission()` 返回 2
（"地址发出去收到 NACK"）——这正是芯片不在时固件看到的东西。`TWAR`/`TWAMR` 只存不用（没有从角色），
`TWWC` 恒 0，仲裁丢失不建模。**STOP 完成后不置 `TWINT`**（数据手册明说）：置了会让 `Wire` 的中断
在它自己的 `twi_stop()` 里反复重入，控制台一个字都出不来。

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
- **两个前端都有串口控制台**：`web-next` 在 Dock 里，`web/` 是画布下方的一条（`SerialConsole` 只认
  `takeArduinoSerial` 这几个可选方法，老 `pkg/` 或 mock 后端下就自动不出现）。两边都按 kind 找板子、
  每帧排空、上传 .hex、输入回车发送；`\r\n` 显示成一次换行，和终端一致。

**示例电路**：`assets/arduino/<name>.ino` + `board.txt`（Uno + 六个 LED + 一个按钮）→
`scripts/build-arduino-examples.mjs` 编译并拼出 `<name>.txt`（提交进仓库）；`sync-assets.mjs`
把它们以 `arduino-` 前缀放进每个前端、并在 `setuplist.txt` 末尾追加 `+Arduino` 分组。
行为由 `tests/arduino_examples.rs` 钉住。细节见 `AGENTS.md` 的"Arduino 示例电路"一节。

### 现在能用什么 / 不能用什么

可用：`millis/micros/delay/delayMicroseconds`、`digitalRead/Write`、`pinMode`、
`analogRead`（A0..A5，另有片内温度通道 = MUX 8，固定返回 25 ℃ 的标称读数）、
`analogWrite`/`tone`（定时器 PWM）、`attachInterrupt`（引脚 2/3 = INT0/INT1，
其他引脚要走 PCINT 的库）、Timer1 输入捕获（D8/ICP1，含 `ISR(TIMER1_CAPT_vect)`）、
`EEPROM.read/write/put/get`、`Serial.begin/print/println/write/available/read/flush`
（含 `begin(baud, config)`）、`SPI.begin/transfer/setClockDivider/end`（回环，见上）、
`Wire.begin/beginTransmission/write/endTransmission`（总线上没有从设备，恒返回 2）、
`pulseIn`（Arduino 用轮询实现，不依赖输入捕获）。

不可用/未建模：`EEPROM` 自编程（`SPM` 是 no-op，只有 bootloader 或自己写 flash 的 sketch 需要）、
SPI 从模式与 `SS` 拉低清 `MSTR`、TWI 从模式与仲裁、片内温度通道的**真实温度**（没有热模型）。

---

## 2. 有意偏离（都在代码注释与 README/ARCHITECTURE 里写明）

1. **时间模型**：以仿真时间为基准，`cycles_per_step` 每个被接受的时间步执行一次 → 固件相对墙钟是慢放。
   16 MHz 只在"每步周期数 ÷ 步长"这个意义上存在（默认 80 / 5 µs 正好是 16 MHz）。
2. **引脚边沿按时间步采样**：`sync_pins` 一次一步，比时间步窄的脉冲可能看不见
   （所以 fixture 里的脉冲都做到 1 ms 宽；输入捕获的噪声消除器 `ICNC1` 因此也不建模）。
3. **ADC**：固定 13 个 ADC 时钟（首次 25 未建模）；无噪声、无失调；温度通道固定返回
   25 ℃ 的标称电压 0.314 V（1 mV/℃ 斜率 + 数据手册的 25 ℃ 偏置），没有热模型，也没法猜片间偏置。
4. **EEPROM 写入时长**按数据手册（3.4/1.8 ms），以 CPU 周期计（假设 16 MHz）。
5. **USART**：不建模帧错误/奇偶错误上报（`FE0/DOR0/UPE0` 恒 0）；接收端是宿主喂入的队列，不是引脚波形。
6. **PCINT14**（PC6 = RESET 引脚）不参与：元件只把 PC0-PC5 喂给端口。
7. **SPI 移位寄存器回环**（MOSI 短接到 MISO）：模型没有从设备，也不编一个。`SPI.transfer(x)` 返回 `x`；
   `SS` 拉低清 `MSTR`、从模式不建模。
8. **TWI 恒 NACK**：总线上没有从设备。`endTransmission()` 返回 2；`TWAR`/`TWAMR` 只存不用；
   `TWWC` 恒 0；仲裁丢失/总线错误不可达。STOP 后不置 `TWINT`（数据手册：`TWSTO` 的注释）。
9. **无模拟比较器/看门狗/SPM**：`ANALOG_COMP`(23) 向量存在但无人触发；`SPM`（0x95E8）当 nop，
   `SPMCSR` 不建模，`SPM_READY`(25) 同理。

---

## 3. 踩过的坑（别重踩）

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
- **调试"固件卡住"时先看 PC，再看它卡在哪条指令上。** 这次 `pc = 0x398`(= `sbrs` 那条)，
  一条 4 周期死循环立刻指出了元凶；比在模型和电路之间来回猜快得多。
- **e2e 断言前先数清固件/电路真的做了几次。** 写输入捕获 fixture 时把 `HIGH; delay; LOW; delay; HIGH`
  数成"三个上升沿"（其实两个）、又把两沿间距算成 1 个 `delay(1)`（其实两个 `delay(1)`）。
  错的期望值看起来和模型 bug 一模一样。
- **排空串口的时间预算要盖住整行输出。** 断言"控制台里是 X"时，若 `c.run(N)` 不够把整行发完，
  拿到的就是半截字符串——本次真的把 `"2 272 32712"` 的第三个数当成了最后一个数。
  一个 9600 波特的字节是 16_720 周期，一个时间步才 80 周期。
- **TWI 的 `TWINT` 不能在 STOP 之后置位。** 数据手册在 `TWSTO` 的注释里明写"不置"；
  `Wire` 的中断里 `twi_stop()` 会自旋等 `TWSTO` 清零，STOP 一完成就置 `TWINT`，
  于是中断在返回前又被重新触发，状态码还是刚才那个 `0x20` → ISR 自激、主程序一条指令都跑不到。
  症状是"控制台完全空白"，不是"某行数字不对"。
- **改完 `crates/` 必须 `wasm-pack build`**，否则前端 smoke 测的是旧模块（曾让"新接口不存在"被误判成前端 bug）。
- **`sync_pins` 一次只改一位**（元件按位调用），所以边沿检测必须用"新旧整字节异或"。
- **`write_data` 的特例拦截**：`PINx` 写忽略；`TIFR*`/`EIFR`/`PCIFR` 写 1 清零；`EECR`/`ADCSRA`/`UCSR0A`/`UDR0`/
  `SPDR`/`SPSR`/`TWCR`/`TWSR` 是自定义路径；`UBRR0H`/`EEARH` 有掩码；定时器 16 位低字节有高字节暂存。
  新增寄存器前先看这里。
- **程序读要经 `Avr::load()`**（不是 `read_data`）：读 `UDR0` 会消费一个接收字节并清 `RXC0`，
  读 `SPSR` 会为"随后访问 `SPDR` 清 `SPIF`"那一步上膛。`step()` 里所有程序读取都已切到 `load()`；
  `read_data()` 保持纯函数供外设内部使用。
- **fixture 必须有出处**：`.hex` 旁放 `.ino.txt` 原文，测试注释写清 `arduino-cli`/`avr-gcc` 版本。
- **元素几何固定**：`set_points()` 决定尺寸（176×240），拖拽长度不影响；但放置仍需非零拖拽
  （`creation_failed()` 丢弃零尺寸元件）。
- **`ScopeElm` 故意没实现 `measurement()`**（需要 `max_time_step`），别"顺手补上"。
- **两个前端都要跑 smoke**；`web/` 的串口控制台（画布下方那条）是 P4 加的，别再当它是缺口。
- **`board.txt` 里的开关 position：`0` = 闭合，`1` = 断开**（原版 `SwitchElm` 的注释就是这么写的）。
  一开始按直觉写成 `0`，按钮例子就成了"上电即按下"，是 Rust 测试抓出来的。
- **手写电路别让端点落在别的导线中段**：编辑器画线时会自动把导线切开，手写文件不会，
  于是顶点成了孤立节点、界面还会标"bad connection"。`board.txt` 的接地排是一段一段的，
  `arduino_examples.rs` 里也有一条 `bad_connection_list` 必须为空的断言兜住。

---

## 4. 下一步

**P3 的五个目标做完四个**（SPI / 温度通道 / 输入捕获 / TWI），只剩：

| # | 目标 | 为什么没做 |
|---|---|---|
| 5 | **SPM/自编程**（`SPMCSR` 0x57 = `_SFR_IO8(0x37)`、向量 25） | 只有 bootloader 和"自己写 flash 的 sketch"用得到，本仓库既没有 bootloader 场景也没有这样的 fixture；要做就得顺带建模页缓冲、页擦/页写时序（4.5 ms）、`SIGRD`/`BLBSET` 的签名与锁位读取。现状是 `SPM` 当 nop、`SPMCSR` 不建模，**已在 README 与 §2 注明**。要做的话配方与下面一样，另加：页缓冲 128 字节、`PGERS`/`PGWRT` 走 `tick_peripherals` 计时、`SPM_READY` 是"`SPMEN` 清零且 `SPMIE` 置位"的电平。 |

顺手可做（都不是缺口，是别人留下的 TODO）：`web/`（参考前端）仍没有串口控制台面板——
核心与 wasm 都齐了，照 `web-next/components/SerialConsole.svelte` 的做法加即可；加时注意
`web/` 是行为契约，别让它退化。

**加外设的固定配方**（P2/P3 每一步都是这么做的）：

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
`UBRR = (F_CPU/4/baud - 1)/2 = 207`，每位 `8*208 = 1664` 周期（模式里按 `UBRR+1` 算），一帧 10 位 = 16_640。
`micros()` 依赖 Timer0 溢出中断（`/64`、模式 3）。`SPI.begin()` 后 `SPCR = 0x50`（`SPR1:SPR0 = 00`）
→ 分频 4，一次 `SPI.transfer` 8 个 SCK 周期 = 32 周期。`Wire.begin()` 后 `TWBR = 72`、`TWPS = 00`
→ 一个 SCL 周期 `16 + 2*72 = 160` 周期，一个字节 9 个周期 = 1440。
（单位测试里的 `begin_serial` 帮手故意用 `UBRR = 208`，所以那边的帧长是 16_720——两个数字都对，
别拿一个去核对另一个。）

---

## 6. 文件地图

| 路径 | 作用 |
|---|---|
| `crates/circuit-core/src/avr/` | AVR 核，一个外设一个文件（`mod.rs` 芯片骨架：状态、复位、数据空间分派、运行循环与中断调度；`cpu.rs` 指令解码器；`timers.rs` / `usart.rs` / `spi.rs` / `twi.rs` / `eeprom.rs` / `adc.rs` / `interrupts.rs` 各自带着寄存器、状态、tick、中断线和测试；`hex.rs` Intel HEX 与固件装载；`base64.rs` 电路文件里的固件载体；`testutil.rs` 测试共用的汇编帮手） |
| `crates/circuit-core/src/elm/arduino.rs` | Uno 元件：排针几何、GPIO 桥（`do_step`/`step_finished`）、dump/undump、绘制、`pin_debug` |
| `crates/circuit-core/tests/arduino.rs` | e2e：14 个测试，8 组真实固件 + 手算时序 |
| `crates/circuit-core/tests/arduino_examples.rs` | 3 个随仓库发布的示例电路：LED 依次点亮 / 按钮跟随 / 串口回显 + 无坏连接 |
| `assets/arduino/` | 示例的草图、`board.txt` 电路板、生成出来的 `<name>.txt` |
| `scripts/build-arduino-examples.mjs` | 编译草图并把固件拼进 `board.txt`（`--check` 查过期） |
| `crates/circuit-core/tests/fixtures/` | 8 组 `.hex` + `.ino.txt`（blink / adc / interrupts / eeprom / serial / spi / capture / twi） |
| `crates/circuit-core/tests/harness/mod.rs` | 电路 harness：`Circuit::new` / `c.v(x,y)` / `c.run_until(t)` / `assert_clean` |
| `crates/circuit-wasm/src/session.rs` | 宿主门面 `Session`（wasm 的 `Sim` 委托到这里）；Arduino 段落含 `upload_firmware_hex` / `take_arduino_serial` 等 + 测试 |
| `crates/circuit-wasm/src/lib.rs` | `#[wasm_bindgen]` 导出（`js_name` 小驼峰） |
| `web-next/src/components/SerialConsole.svelte` | 新前端的串口控制台面板（每帧排空、上传、输入、清空） |
| `web/src/serial-console.ts` | 参考前端的串口控制台：画布下方一条，无板子时整条消失 |
| `web-next/src/lib/sim-api.ts` | `SimLike` 中可选方法的声明（wasm 接口漂移在这里被抓到） |
| `web-next/scripts/smoke.mjs` | 浏览器行为验收，含 Arduino 段落 |
| `web/scripts/smoke.mjs` | 参考前端的验收，含串口段落（例子能打开、打印、回显、无板子时消失） |
| `README.md` / `ARCHITECTURE.md` | 状态表与设计说明；加外设后**必须**同步 |

## 7. 提交历史（本分支）

```
9a8dfd4 Give the Uno a TWI master
9fc2b10 Capture Timer1's counter on an edge at ICP1
94e512c Read the on-chip temperature sensor on ADC channel 8
4d5f312 Give the Uno an SPI master
8929cdf Read SBRC/SBRS's register from bits 8:4
f63bf62 Hand the Arduino work over in writing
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
P2 = `3689e80`..`2b86f68`（ADC → 外部中断 → EEPROM → UART → LDD 修复 → wasm → 前端 → 文档），
P3 = `8929cdf`..`9a8dfd4`（SBRC/SBRS 解码修复 → SPI → 温度通道 → 输入捕获 → TWI → 文档）。

工作区仅剩两个与本次无关的未跟踪文件：`.playwright-mcp/`、`repro1.png`（**不要提交**）。

## 8. 还没提交的 / 待办

- 未提交：无（工作区干净，见上）。
- 未做：`SPM`/自编程（§4 的最后一个目标，已注明）。
- 做完：`web/` 的串口控制台（P4），两个前端现在都能看 sketch 打印了什么。
- 未做：`README.md`/`ARCHITECTURE.md` 里"示波器 FFT/X-Y 在 `web/` 未接"等既有 TODO 与本线无关，别混进来。
