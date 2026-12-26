# Raspberry Pi Pico 仿真 — circuitjs-rs

Pico 这条线（ARMv6-M 核、RP2040 片上系统、Raspberry Pi Pico 板元件）的专题文档：
**现状、有意偏离、踩过的坑、往后怎么扩展**。要加外设、加 ROM 函数、加固件测试，从这里开始。

与其他文档的分工：`docs/TECHNICAL.md` 是状态与保真取舍摘要，`ARCHITECTURE.md` 讲为什么这样分层，
`docs/ARDUINO.md` 是 AVR/Uno 那条线（I²C 事务级总线、引脚跳变记录这些几块板共用的层在那里讲得更细），
`docs/ESP32.md` 是 ESP32-C3 那条线（本线的目录结构、调试工具、配方都照它来）。本文是实现向的细节，加了东西之后几处都要同步。

`../circuitjs1/`（Java 原版，只读）**没有任何微控制器代码**——这块是纯新增。规范来源：

| 资料 | 用途 |
|---|---|
| ARMv6-M Architecture Reference Manual（ARM DDI 0419） | 指令编码、标志位、异常进入与返回、`EXC_RETURN`、`PRIMASK`、WFI/WFE |
| Cortex-M0+ Technical Reference Manual（ARM DDI 0484） | NVIC、SysTick、SCB 与 RP2040 选用的实现选项（32 个外部中断、2 位优先级、VTOR） |
| RP2040 Datasheet | 地址映射、寄存器与复位值、GPIO 功能表、bootrom（§2.8）、各外设章节 |
| pico-sdk 2.x（随 arduino-pico 6.1.0 安装）`hardware_regs/include/hardware/regs/*.h` | 寄存器地址、位定义、复位值 |
| pico-sdk 的驱动与 TinyUSB（`dcd_rp2040.c`、`rp2040_usb.c`） | **以驱动的实际用法为准**的依据 |
| `arm-none-eabi-as` / `objdump` 16.1（arduino-pico 自带的 pqt-gcc） | 指令编码的真值；反汇编固件确认 ROM 函数码与库的行为 |
| 用 `arduino-cli` 编译的真实固件 | 端到端测试 |

仓库里**没有任何 Raspberry Pi 的二进制**：bootrom 用 Rust 按陷阱地址实现（§2 第 1 条）。

---

## 0. 验证命令

```bash
cd /Users/xvan/agents-home/circuitjs/circuitjs-rs

cargo test -p circuit-core --lib armv6m rp2040          # 单元测试：Thumb 指令、异常模型、各外设、ROM、UF2
cargo test -p circuit-core --release --test pico        # 端到端：真实固件 + 板子接进电路
cargo test -p circuit-core --release --test pico_pio    # PIO：Servo、tone、NeoPixel
cargo test -p circuit-core --release --test pico_usb    # USB CDC：默认的 Serial
cargo test -p circuit-core --release --test pico_parts  # 当场应答的器件（HC-SR04）
cargo test -p circuit-core --release --test pico_examples  # 菜单里的 Pico 示例电路
cargo test -p circuit-wasm a_pico                       # wasm 会话里上传 .uf2 并收到串口输出
cargo clippy --workspace --all-targets                  # 期望：0 warning

# 无头运行任意固件，排查"卡在哪 / 缺哪个寄存器 / 缺哪个 ROM 函数"
cargo run --release -p circuit-core --example pico_run -- <sketch>.ino.uf2 2000
```

`pico_run` 的选项：`[ms]` 运行的固件毫秒数；`--calls N` 单步并在结束时列出最后 N 次函数调用（`BL`/`BLX` 的目标与返回地址，
喂给 `arm-none-eabi-addr2line -f -i -e <sketch>.ino.elf`）；`--trace N` 列出最后 N 个程序计数器；`--level PIN 0|1` 从一开始
给某个引脚一个电平；`--volts N V` 给 ADC 通道 N 加电压；`--input TEXT` 在 100 ms 时向控制台输入。它总会打印控制台输出、
停机原因、结束时的寄存器与 IPSR、每个引脚的跳变（毫秒），以及**固件读写过但没有模型的寄存器清单**——这份清单是加外设时最有用的线索。

改了 `crates/` 之后**必须重建 wasm**，否则两个前端跑的还是旧核心：

```bash
wasm-pack build crates/circuit-wasm --target web --out-dir ../../web/pkg
```

**worktree 必须和 `circuitjs1/` 同级**（`circuitjs/circuitjs-rs-pico`），测试按相对路径 `../circuitjs1` 找原版电路。

---

## 1. 现状

| 层 | 文件 | 内容 |
|---|---|---|
| ARMv6-M 核 | `crates/circuit-core/src/armv6m/` | Cortex-M0+：全部 16 位 Thumb 指令与 32 位的 `BL`/`MSR`/`MRS`/`DMB`/`DSB`/`ISB`/`UDF`；异常模型（NVIC、SysTick、SCB、`EXC_RETURN`、锁死）；`Bus` trait 让片上系统接管访存 |
| 片上系统 | `crates/circuit-core/src/rp2040/mod.rs` | 内存映射、APB/AHB 原子别名、运行循环、事件调度、复位、上电与 boot2 |
| ROM | `rp2040/rom.rs`、`rom_float.rs`、`fpmath.rs` | 用 Rust 实现的 bootrom：查表、内存函数、flash 擦写、`SF`/`SD` 浮点表（各 32 项） |
| 固件 | `rp2040/uf2.rs` | UF2 解析（家族号 `0xE48BFF56`）、原始 `.bin`、电路文件里的打包格式 |
| 外设 | `rp2040/` 其余文件 | 见下表 |
| 板元件 | `crates/circuit-core/src/elm/pico.rs` | Raspberry Pi Pico（dump type **240**，241、242 也留给 Pico）：两排 20 针、GPIO 桥、RUN、ADC 输入、I²C 接入、引脚跳变发布、板载 LED（GP25）；编辑对话框里可改"每个时间步的固件时间（µs）"（默认 5 µs，即与电路同速） |
| 端到端测试 | `crates/circuit-core/tests/pico*.rs` | `pico.rs` 17 个、`pico_pio.rs` 4 个、`pico_usb.rs` 3 个、`pico_parts.rs` 1 个、`pico_examples.rs` 1 个 |
| fixture | `crates/circuit-core/tests/fixtures/rp2040/` | `blink`（.uf2）、`blink_usb`、`serial`、`io`、`hcsr04`、`lcd_i2c`、`eeprom`、`spi`、`servo`、`tone`、`neopixel`、`usb_serial`（.bin）+ 各自源码（`.ino.txt`） |
| 宿主 API | `crates/circuit-wasm/src/{session,lib}.rs` | 沿用 `uploadFirmwareBin(i, bytes)`（接受 .uf2 与 .bin）；串口沿用 `takeArduinoSerial` / `arduinoSerialInput` |
| 前端 | `web-next/…/SerialConsole.svelte`、`web/src/serial-console.ts` | 板子下拉框多一项 Raspberry Pi Pico，上传按钮接受 `.uf2,.bin`；元件菜单有 "Add Raspberry Pi Pico"（中/法/俄文案齐全） |
| 调试工具 | `crates/circuit-core/examples/pico_run.rs` | 见 §0 |

### 已实现

**CPU**：ARMv6-M 全部指令，编码逐条对照 `arm-none-eabi-as` 16.1 的输出。异常：NVIC 32 条线（电平敏感，外设的线由片上系统
每次服务后重算）、2 位优先级、SysTick（按需计算，不逐周期计数）、PendSV、SVC、HardFault；入栈 8 字并按 8 字节对齐（`xPSR` 第 9 位）、
`EXC_RETURN` 三种值、`PRIMASK`、`VTOR`、`AIRCR.SYSRESETREQ`；HardFault 里再出错即锁死并停机报告。
`WFI`/`WFE` 置等待标志，运行循环直接跳到下一个事件；`WFE` 有事件寄存器（`SEV` 与中断挂起会置位）。
每条指令的周期数按 Cortex-M0+ TRM（单周期乘法器，访存两周期，跳转三周期）。

**时间**：以 `clk_sys` 周期计时。`Clock`（`clock.rs`）把周期换算成纳秒与微秒，**频率变化时分段精确换算**，不累积误差：
上电时是环形振荡器 6.5 MHz，pico-sdk 的 `clocks_init` 切到 125 MHz，arduino-pico 再切到 200 MHz。TIMER 按真实微秒走。
引脚跳变按**纳秒**打戳，所以跳变记录的 `hz` 是 1e9（不是 `clk_sys`），频率变化前后的记录能直接比较。

**启动**：不跑 bootrom 的代码，而是做它做的事：检查 flash 开头 256 字节 boot2 的 CRC-32/MPEG-2（不对就按 BOOTSEL 停机），
把 boot2 拷到 SRAM `0x20041F00`，在 SP = `0x20041F00`、LR = 0 下执行它；boot2 通过 SSI 打开 XIP 后按 LR = 0 的约定
设 VTOR、装 MSP、跳到应用。SSI 只做到 boot2 所需（`ssi.rs`：状态寄存器、读 JEDEC ID 与唯一 ID、写使能与状态寄存器命令），XIP 读直接读 flash 镜像。

**ROM（`rom.rs`）**：`0x10` 的魔数 `'M' 'u' 1`、版本 3，`0x14`/`0x16`/`0x18` 的表指针与查表函数；表项都指向
`0x1000..0x2000` 的陷阱地址（内容是 `bx lr`），PC 走到那里时执行对应的 Rust 函数再返回 LR。函数码由反汇编 arduino-pico 6.1.0
的固件确定：`L3`（clz32）、`MS`/`MC`/`S4`/`C4`（memset/memcpy）、`IF`/`EX`/`RE`/`RP`/`FC`/`CX`（flash 的连接、退出 XIP、擦除、编程、
刷新缓存、进入 XIP——擦写直接改 flash 缓冲区）、`UB`（reset_usb_boot，按 BOOTSEL 停机）等；数据码 `SF`/`SD`
（版本 ≥ 2 时 SDK 把整张 32 项的表拷走）。浮点：加减乘除、开方按 IEEE 754 就近舍入到偶数，次正规数输入当 0、结果刷成 0（与 ROM 一致）；
整数与定点转换向 −∞ 舍入并饱和；`sin/cos/tan/exp/ln/atan2` 用 fdlibm 5.3 的算法（`fpmath.rs`），只用 IEEE 基本运算，
原生与 wasm 逐位一致。碰到没实现的 ROM 函数就停机并报告地址。

**外设**（寄存器布局与复位值都来自 pico-sdk 头文件，每个文件顶部写明取舍）：

| 外设 | 文件 | 要点 |
|---|---|---|
| RESETS、CLOCKS、XOSC、ROSC、PLL、VREG、WATCHDOG、PSM | `system.rs` | 就绪位立即置位；由时钟多路选择与 PLL 寄存器算出 `clk_sys`、`clk_peri`、`clk_adc`；看门狗按微秒倒数，超时或 `TRIGGER` 真的复位芯片；`FC0` 频率计立即报告 |
| SIO | `sio.rs` | GPIO 输出/方向/输入（含 SET/CLR/XOR 寄存器）、硬件除法器（结果立即可读）、自旋锁、`CPUID`、核间 FIFO（只有 core0） |
| IO_BANK0 + PADS_BANK0 | `gpio.rs` | 功能选择（SIO、UART、I²C、SPI、PWM、PIO0/1、USB）、输出与输入覆盖、上下拉、输入使能、边沿锁存与电平中断；带纳秒戳的跳变日志；**接在同一节点上的两个引脚互相立即可见**（`set_wired`） |
| TIMER | `timer.rs` | 64 位微秒计数、4 个 alarm 与中断；`delay` 的 alarm + `WFE` 靠它快进 |
| UART0/UART1 | `uart.rs` | PL011：32 级 FIFO、按波特率计时的字节、接收超时与各中断；UART0 是控制台（只开了 UART1 时用 UART1）；两个 UART 都经 `crate::uart` 与接在同一节点上的其他板子互发 |
| ADC | `adc.rs` | 12 位、5 个输入（GP26–GP29、温度传感器）、每次转换 96 个 `clk_adc` 周期、4 级 FIFO、轮转与中断 |
| PWM | `pwm.rs` | 8 个 slice × A/B；`CC`/`TOP` 双缓冲、相位校正、分频（含小数），边沿精确到周期 |
| I²C0/I²C1 | `i2c.rs` | DesignWare 主模式，走电路的事务级总线；按 SCL 周期计时；地址无应答时按芯片的方式中止 |
| SPI0/SPI1 | `spi.rs` | PL022 主模式，Motorola 格式、四种时钟模式、4–16 位帧、8 级 FIFO；SCK/MOSI 的边沿进跳变记录（74HC595 能读）；MISO 与 MOSI 接在一起时读回发出的数据 |
| PIO0/PIO1 | `pio.rs` | 每块 4 个状态机、全部 9 种指令、side-set（可选位、pindirs）、延时、wrap、自动 push/pull 与阈值、FIFO 合并、`EXEC`/`SM_INSTR`、IRQ 标志（相对编号）与等待、`FDEBUG`、块中断；各状态机按自己的分频（含小数）计时 |
| USB | `usb.rs` | 设备模式控制器 + 4 KiB 双口 RAM，另一端是一台模拟主机：复位总线、枚举、打开 CDC 串口，之后收发数据（§2 第 9 条） |

### 现在能用什么 / 不能用什么

能用，并有真实固件测试（arduino-pico 6.1.0）：

- `pinMode`/`digitalWrite`/`digitalRead`（含 `INPUT_PULLUP`/`INPUT_PULLDOWN`）、`attachInterrupt`、`millis`/`micros`/`delay`/`delayMicroseconds`；
- `analogRead`（GP26–GP28，温度用 `analogReadTemp`）、`analogWrite`（硬件 PWM，默认 1 kHz）；
- `Serial1`/`Serial2`（UART）收发；**默认的 `Serial`（USB CDC）**收发，含 `while (!Serial)`；
- `Wire`（`LiquidCrystal_I2C` 驱动 LCD1602）、`SPI`（跳线回环、驱动 74HC595）、`EEPROM.commit()`（写 flash，复位后读回）；
- `Servo`（PIO）、`tone`/`noTone`（PIO）、Adafruit NeoPixel（PIO，WS2812 时序）；
- `float`/`double` 运算与数学函数（ROM 浮点表）、整数除法（SIO 除法器）；
- `rp2040.reboot()`、看门狗复位、RUN 脚复位；`pulseIn`（配 HC-SR04）。

在同一时间步内应答固件的器件（`crate::pin_device`）接到板子上也能用：板子按 `Rp2040::run_attended` 运行，被接上的引脚一变就停下来
告诉器件，器件要改输出时也停下来。HC-SR04 有固件测试（`tests/pico_parts.rs`），DHT22、74HC165 走同一条路径。

**速度**（2026-10 实测，M1 结束时测的忙循环，200 MHz）：本机 release 约每秒 7500 万条指令，约为真实时间的 0.74 倍；
浏览器里（Node 的 wasm）约每秒 4500 万条，约 0.44 倍。`delay` 里的草图靠 `WFE` 快进，远快于真实时间。
USB 串口的草图轮询 `Serial`，外设服务更频繁，约每秒 5000 万条。

不能用：

- **core1**（M6，可选，未做）：带 `setup1`/`loop1` 的草图只跑 core0；核间 FIFO 只有 core0 这一侧。
- DMA（包括 PIO、SPI、UART、ADC 的 DMA 请求）、RTC、插值器的计算（寄存器能读写，结果为 0）。
- I²C 与 SPI 的从机模式、SPI 的 TI/Microwire 格式、PWM 的 B 通道输入模式、UART 的 IrDA。
- USB 主机模式、除 CDC 以外的 USB 类（HID、MSC 等会被枚举，但主机不和它们通信）、USB 挂起与唤醒。
- 两个 PIO 块之间、PIO 与 DMA 之间的交互。
- Pico W（无线芯片 CYW43）、Pico 2（RP2350）。
- 没有测试过：MicroPython、C SDK 直接编译的固件（按道理能跑，没有验证）。

---

## 2. 有意偏离（都在代码注释与 TECHNICAL/ARCHITECTURE 里写明）

1. **ROM 用 Rust 实现，不加载官方 bootrom**：官方 bootrom 的浮点库另有授权限制，所以仓库与网页都不带它。只实现固件实际调用到的函数；
   浮点超越函数的最后一位可能与芯片不同（芯片用 CORDIC 等不同算法）。每次 ROM 调用按数据手册给的大致周期数计时，不是实测。
2. **每条指令的周期数是近似值**：按 TRM 的流水线说明取整，不建模 XIP 缓存未命中、总线竞争与访问 flash 的等待。
   `delay` 之类按 TIMER 的节奏是准的，按周期忙等的代码（`busy_wait_at_least_cycles`）只按指令周期数算。
3. **异常时序是简化的**：挂起的中断在下一条指令边界进入，进入与返回各记 15 个周期（TRM 给的中断延迟）；
   尾链与迟到优化不建模——返回后紧接着的下一个异常照常出栈再入栈，软件看到的结果相同，只有周期数不同。
   外部中断线是电平敏感的；SysTick 不管 `CLKSOURCE` 都按内核时钟计数。
4. **振荡器立即起振、PLL 立即锁定**；晶振 12 MHz，环形振荡器按标称 6.5 MHz（真片在 1.8–12 MHz 之间）。
   上电后到 `clocks_init` 之前的约 4.7 ms 都在 6.5 MHz 下运行（crt0 拷 `.data`、清 `.bss`），所以 `millis()` 的起点与真片不同。
   TICK 发生器不建模：TIMER 与看门狗总按真实微秒走，不看 `TICK.CYCLES`。
5. **ADC 是理想的**：`round(V / 3.3 V × 4096)`，饱和到 0–4095；无噪声、无偏置，不建模 RP2040-E11 勘误的非线性。
   片内温度传感器固定为 27 °C（0.706 V，读 876，`analogReadTemp` 算出 27.1 °C）。
6. **UART 与 I²C 是字节级、事务级的**：UART 按波特率计时但不出现比特波形（TX 引脚在发送器使能期间保持高电平）；
   I²C 与 Uno、ESP32-C3 相同，SDA/SCL 保持上拉电平，一次传输在它的 SCL 时长结束时整体执行，无仲裁、时钟拉伸、超时。
   在固件把 I²C 接到引脚之前，板子按 Arduino 默认引脚取总线快照：I2C0 是 GP4/GP5，I2C1 是 GP26/GP27。
7. **SPI 的 MISO 按帧采样**：一帧开始时读一次 MISO 电平并保持整帧（电路每个时间步只给一次电平）；
   MISO 与 MOSI 在电路里是同一节点时直接读回发出的数据。SCK 与 MOSI 的每个边沿都精确记进跳变记录。
8. **PIO 按需追赶，不逐周期运行**：状态机不在每个 CPU 周期里推进，而是在固件访问 PIO 或 SIO、引脚电平变化、外设服务、
   每次运行结束时补到当前周期。三个不改变结果的捷径：卡在只有处理器能改变的条件上（TX FIFO 空、RX FIFO 满）或
   只有它自己在等的引脚与 IRQ 条件上时"停放"，保留时钟相位，被唤醒时从唤醒时刻接着算；延时一步走完；
   只改 X/Y 计数器的循环第二次出现时按整圈跳过，停在分支结果可能变化之前。跳变的周期戳与逐周期运行完全相同。
9. **USB 主机是脚本，不是协议栈**：固件拉高 D+ 后，主机等 1 ms、复位总线、再等 1 ms，然后枚举（设备描述符、`SET_ADDRESS`、
   设备与配置描述符、`SET_CONFIGURATION`），从配置描述符找到 CDC 数据接口的批量端点，设 115200 8N1 并拉高 DTR 与 RTS，
   就像终端程序打开串口。之后固件放出的每个 IN 包都立即取走（CDC 数据进控制台），键盘输入从批量 OUT 端点送进去。
   包按 12 Mbit/s 总线上的字节数计时；主机从不回 NAK、从不重试；被 STALL 的控制传输直接结束。VBUS 始终存在，没有挂起与断开。
   端口打开后控制台输入走 USB，否则走控制台 UART；输出两边都进控制台。
10. **板子不供电**：VBUS、VSYS、3V3、3V3_EN、ADC_VREF、GND、AGND 都是无源端点，和 Uno、ESP32-C3 一样。
    GP24（VBUS 检测）读作有 USB 供电，ADC3（GP29，VSYS/3）读作 4.7/3 V。引脚高电平是 3.3 V 电压源经 1 Ω，
    内部上下拉取数据手册 50–80 kΩ 的下限 50 kΩ，释放是 1e8 Ω；逻辑阈值取 1.65 V。输入同步器（两个周期）不建模。
11. **向 XIP 窗口的写入被丢弃**：真片上它们进缓存；flash 只经由 ROM 的擦写函数改变。
12. **板载 LED（GP25）画在板子上，不在电路里。**

---

## 3. 踩过的坑（别重踩）

1. **boot2 的栈不能放在 `0x20042000`**：boot2 在 SRAM `0x20041F00` 执行，栈顶若在它上方 256 字节处，入栈会覆盖它自己的文字池，
   随即 HardFault。按 bootrom 的做法 SP = `0x20041F00`（栈向下长，不碰代码）。
2. **ADC 的 `READY` 在使能且空闲时必须读 1**：`adc_init` 轮询它，否则启动卡住。
3. **窄写要复制到整个字**：APB 外设的 8/16 位写在总线上被复制到 32 位各处（数据手册 §2.1.4），SDK 有地方依赖这一点。
4. **原子别名对"写 1 清零"的寄存器要直接传掩码**：TinyUSB 用 CLR 别名清 `SIE_STATUS` 的位（`usb_hw_clear->sie_status = BIT`）。
   通用的"读出旧值再 `old & !v` 写回"会把其余置位的位写成 1 清掉、却清不掉想清的那一位，于是总线复位中断永远挂着，
   处理函数无限重入。`usb::write_clears` 列出这些寄存器。
5. **写 ROM 不能出总线错误**：TinyUSB 的 `hw_endpoint_start_next_buffer` 对 EP0 通过空指针读写"端点控制寄存器"
   （EP0 没有这个寄存器，指针是 NULL）。真片上写 ROM 被忽略，模型起初报总线错误，于是 HardFault 后锁死。
6. **`delayMicroseconds(10)` 可能只有 9.x µs**：它数的是整微秒的 TIMER 跳变，从某微秒中间开始就少了一截。
   HC-SR04 要求 TRIG 至少 10 µs，所以测试草图用 11 µs；这是 arduino-pico 的行为，真片一样。
7. **I²C 不能跨标签节点**：板子按引脚所在的节点登记总线，事务级总线只认直连的节点；示例电路用导线连 LCD。
8. **arduino-pico 的 `Servo` 默认范围是 1000–2000 µs**，不是 AVR `Servo` 的 544–2400 µs；舵机元件按 544–2400 µs 换算角度，
   所以测试草图写 `attach(pin, 544, 2400)`。
9. **`analogWrite` 的量程是 1020，不是 255**：arduino-pico 为了让分频不超过 255 把量程翻倍（200 MHz / (255 × 1000) = 784 太大，
   ×4 后 196.08），`TOP` = 1019、`DIV` = 0xC41。
10. **`clk_sys` 会变两次**：跳变按周期打戳时，频率变化前后的记录没法比较，所以改成纳秒戳；运行目标（`run_until_ns`、
    `run_attended`）也用纳秒。板子的 `ns_per_step` 同理用固件时间而不是周期数。
11. **PIO 被唤醒时要把时钟相位对齐到现在**：停放期间状态机没有推进，唤醒后若从停放时刻接着算，会执行一段"过去"的周期。
12. **PIO 循环加速不能越过 X == Y**：计数器用 `saturating_sub` 算可跳过的圈数，并在计数器与比较值相等时停下，否则会跳过分支条件变化的那一圈。
13. **启动慢的前 4.7 ms 不是模型错误**：所有草图在环形振荡器下都要先拷 `.data`、清 `.bss`，`pico_run --trace` 会看到停在 crt0 的
    `data_cpy_loop`。
14. **UART 复位时要把还没发完的字节并入控制台**，否则 `rp2040.reboot()` 之前打印的最后几个字节会丢。
15. **I²C 中止要在传输结束时才生效**：地址无应答时芯片发完地址字节才中止，过早中止会让 `Wire.endTransmission` 的返回值与真片不同。

---

## 4. 扩展方向与配方

### 候选方向（按对电路仿真的价值排）

1. ~~板间串口~~（已完成）：UART0/UART1 接进 `State::uart`（`crate::uart`）：发完的字节贴到 TX 引脚所在节点，RX 引脚所在节点上收到的字节送进接收 FIFO；
   引脚取 UART 功能里编号最小的 TX / RX 脚（UART0 的 TX 在 GP0/12/16/28、RX 在 GP1/13/17/29，UART1 的 TX 在 GP4/8/20/24、RX 在 GP5/9/21/25）。
   测试 `tests/serial_link.rs`：Uno ping → Pico `Serial1` → 另一块 Uno。
2. ~~I²C 主机把每个事件登记到总线~~（已完成）：`I2c::record` 先 `bus.note(&ev)` 再记下，寄存器型器件在同一次运行里就跟着寄存器指针走；
   测试 `tests/pico_parts.rs` 用重复起始读 MPU-6050 的两个寄存器（去掉 `note` 时第二个读成 0）。
3. **core1**（M6）：SIO 核间 FIFO 两侧、`multicore_launch_core1` 的 ROM 等待循环、`multicore_lockout`（`EEPROM.commit` 会暂停另一个核）。
4. **DMA**：先做 PIO/SPI 用到的通道与 DREQ。
5. **Pico 2（RP2350）**：RISC-V 模式可以复用 `rv32`（要补 Zba/Zbb/Zbs/Zbkb/Zcb/Zcmp），bootrom 与镜像格式另做。

### 配方 A：让一份新固件跑起来

1. 用 `arduino-cli` 编译（§5），拿到 `.ino.uf2`（或 `.ino.bin`）和 `.ino.elf`。
2. `pico_run <uf2> 2000`：
   - **停机 "call to unmodelled ROM function"**：在 pico-sdk 的 `bootrom_constants.h` 查函数码，在 `rom.rs` 加实现与单元测试。
   - **程序计数器停在一处**：`addr2line` 看卡在哪个函数；多半在轮询一个没有模型的寄存器，查看结尾的未建模寄存器清单。
   - **HardFault / 锁死**：`--trace 60` 看出错前的指令，与 `objdump -d` 对照。
3. 给缺的外设建模（配方 B），直到控制台输出正确。
4. 把 `.bin`（或 `.uf2`）和源码（改名 `.ino.txt`）放进 `tests/fixtures/rp2040/`，写端到端测试，**期望值手算**并在注释里写出推导。

### 配方 B：加一个外设

1. 从 pico-sdk 的 `hardware/regs/<名字>.h` 取基址、偏移、字段与复位值；从 `hardware_<名字>/` 的驱动与 arduino-pico 的库看实际怎么用它。
2. 新建 `rp2040/<名字>.rs`：GPL 头、模块注释写清来源与取舍、`read(off)`/`write(off, v, now)`、需要计时的话
   `update(now)` + `next_event()`、有中断的话 `irq()`，单元测试放在同文件。
3. 接进 `mod.rs`：`SocBus` 字段、`register_read`/`register_write` 分发（基址按 16 KiB 对齐，原子别名已在分派层处理；
   有"写 1 清零"的寄存器要像 USB 那样声明）、`service`（更新与下一个事件）、`sync_interrupts`（中断号查 `intctrl.h`）、`apply_resets`（`RESETS` 的位）。
4. 输出到引脚的，用 `gpio.set_function_output(功能, 引脚, 电平, 使能, 纳秒)` 报告每次变化，功能号查数据手册 §2.19.2。
5. 电路侧需要的输入/输出，在 `Rp2040` 上加方法，由 `elm/pico.rs` 的 `run_firmware` 每步调用。

### 配方 C：加一个 ROM 函数

函数码是两个 ASCII 字符（`rom::code(b'X', b'Y')`），在 `rom.rs` 的表里给它一个陷阱地址并在分发处实现；参数在 r0–r3，
`double` 与 64 位整数占两个寄存器（低位在前），返回同理。读写固件内存越界时按 `RomAccessFault` 停机。浮点表的新项放在 `rom_float.rs`。

---

## 5. 工具链与 fixture 生成

需要用户自己装（本文不执行安装）：

```bash
arduino-cli core update-index
arduino-cli core install rp2040:rp2040@6.1.0
```

编译（默认板子选项：2 MiB flash、无文件系统、200 MHz、`-Os`；除 `usb` 字样的 fixture 外都加 `usbstack=nousb`）：

```bash
arduino-cli compile -b rp2040:rp2040:rpipico:usbstack=nousb \
  --build-path <草稿区>/build --output-dir <草稿区>/out <草图目录>
```

工具在 `~/Library/Arduino15/packages/rp2040/tools/pqt-gcc/<版本>/bin/arm-none-eabi-*`（`objdump -d`、`addr2line -f -i`、`size -A`），
pico-sdk 与 TinyUSB 源码在 `~/Library/Arduino15/packages/rp2040/hardware/rp2040/6.1.0/pico-sdk/`。

网页里上传：`.uf2` 与 `.bin`（从 flash 开头起的原始镜像）都接受。电路文件里存的是用到的 4 KiB 扇区打包后的 URL 安全 base64
（`RPFL` 标记、长度、连续扇区段），没写过的 flash 不占地方。

### 菜单里的示例电路

`assets/pico/` 是本仓库自己的 Pico 示例，菜单"电路 → Raspberry Pi Pico"里打开，不需要装工具链：

```
assets/pico/button-lcd.ino     草图（唯一的事实来源）
assets/pico/board-lcd.txt      它运行的电路板：板子元件（固件处留 "-"）+ GP14 上的按钮 + GP16 上的 LED + GP26 上的电位器 + GP4/GP5 上的 LCD1602 I2C
assets/pico/button-lcd.txt     生成物：固件拼进板子那一行 —— 提交进仓库（约 87 KB）
```

改了草图或电路板之后重新生成（需要 arduino-pico 核心和 `LiquidCrystal_I2C@2.0.0` 库，由使用者自己安装）：

```bash
node scripts/build-pico-examples.mjs            # 写
node scripts/build-pico-examples.mjs --check    # 只比对（逐字节）
```

新增一个例子要动四处：生成脚本的 `SKETCHES`、`scripts/sync-assets.mjs` 的 `EXAMPLE_SETS`、
`web-next/src/lib/circuit-zh.ts` 的中文名与说明、`crates/circuit-core/tests/pico_examples.rs` 的行为测试。
示例每步 4 ms 固件时间（`4000000` ns），`lcd.init()` 的等待在前端默认速度下很快过完；草图每 1 ms 查一次按钮，因为一次点击可能只按住一个时间步。

---

## 6. 文件地图

```
crates/circuit-core/src/armv6m/
  mod.rs          Core、Bus trait、寄存器、运行一步
  thumb.rs        Thumb 指令译码执行
  exception.rs    NVIC、SysTick、SCB、异常进入与返回、锁死
  testutil.rs     测试用的内存总线（只在测试里编译）
crates/circuit-core/src/rp2040/
  mod.rs          内存映射、SocBus、运行循环、复位、boot2、对宿主的接口
  uf2.rs          UF2 / .bin → flash、电路文件里的打包格式
  clock.rs        周期与纳秒/微秒的分段换算
  rom.rs          bootrom 映像、查表、内存与 flash 函数
  rom_float.rs    SF/SD 浮点表
  fpmath.rs       确定性的超越函数（fdlibm 算法）
  system.rs       RESETS、时钟、振荡器、PLL、看门狗
  sio.rs          SIO（GPIO、除法器、自旋锁、FIFO）
  gpio.rs         IO_BANK0、PADS_BANK0、跳变日志
  timer.rs        TIMER
  ssi.rs          SSI（boot2 所需）
  uart.rs         UART
  adc.rs          ADC
  pwm.rs          PWM
  i2c.rs          I²C 主模式
  spi.rs          SPI 主模式
  pio.rs          PIO
  usb.rs          USB 设备控制器与模拟主机
  tests.rs        芯片级测试
crates/circuit-core/src/elm/pico.rs         Raspberry Pi Pico 板元件
crates/circuit-core/tests/pico*.rs          端到端测试
crates/circuit-core/tests/fixtures/rp2040/  固件与源码
crates/circuit-core/examples/pico_run.rs    无头运行与排查
assets/pico/、scripts/build-pico-examples.mjs  菜单里的示例及其生成脚本
```
