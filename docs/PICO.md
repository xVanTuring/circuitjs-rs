# Raspberry Pi Pico 仿真 — 调研与方案

状态：**调研阶段，尚无代码**（2026-09-16 开始；worktree `../circuitjs-rs-pico`，分支 `pico`，从 `arduino-parts` 5a94242 开出）。

本文记录：Pico 固件实际依赖哪些硬件（从源码核实过的）、打算怎么分层、需要先定下来的问题、分阶段计划、需要安装的依赖。
实现开始后，本文照 `docs/ARDUINO.md` 的结构改写成"现状 / 偏离 / 踩坑 / 配方"。

---

## 0. 结论摘要

- **先做 RP2040（Raspberry Pi Pico，不带 W）。** Pico W 的板载 LED 和无线都挂在 CYW43 芯片上，不做；
  Pico 2（RP2350）放到最后：它的 RISC-V 核（Hazard3）可以复用 ESP32 分支的 `rv32`，Cortex-M33 核则是另一套指令集。
- **可行，结构照 Uno 的做法分三层**：`armv6m/`（CPU，只认 `Bus` trait）+ `rp2040/`（片上外设、ROM、UF2）+
  `elm/pico.rs`（排针、GPIO 桥、I²C 与引脚跳变记录的接入）。现有的 `i2c.rs`、`pin_trace.rs` 以及 LCD、74HC595、舵机等元件不需要改就能接上。
- **工作量集中在四处**：Cortex-M0+ 指令集与异常模型；ROM（**§3，需要决定**）；PIO（arduino-pico 的 `Servo`、`tone` 都用它）；
  USB CDC（arduino-pico 的 `Serial` 默认走 USB，不是 UART）。
- **编译测试固件需要 arduino-pico 内核**（内含 arm-none-eabi 工具链与 pico-sdk），见 §7。

---

## 1. 规范来源

| 资料 | 用途 |
|---|---|
| ARMv6-M Architecture Reference Manual（ARM DDI 0419） | 指令编码、标志位、异常进入与返回、`EXC_RETURN`、`PRIMASK`、WFI/WFE 语义 |
| Cortex-M0+ Technical Reference Manual（ARM DDI 0484） | NVIC、SysTick、SCB 寄存器与 RP2040 选用的实现选项（32 个外部中断、2 位优先级、VTOR） |
| RP2040 Datasheet | 地址映射、寄存器与复位值、GPIO 功能表、bootrom 章节 |
| pico-sdk 2.x `src/rp2040/hardware_regs/include/hardware/regs/*.h` | 寄存器地址与位定义（相当于 AVR 那边的 `iom328p.h`，装好 arduino-pico 后本地就有） |
| arduino-pico 6.1.0 源码（earlephilhower/arduino-pico，LGPL-2.1） | Arduino API 实际调用了哪些外设 |
| pico-bootrom-rp2040（Raspberry Pi，BSD-3 加例外，见 §3） | ROM 函数的语义 |
| Wokwi rp2040js（MIT） | 可对照的现成实现，**不是规范**；§5 列了不适合照搬的地方 |

`../circuitjs1/` 没有任何微控制器代码，这块和 Arduino 一样是纯新增。

---

## 2. 固件实际会碰到什么（已从源码核实）

### 2.1 启动链

1. **芯片复位 → ROM**：检查 flash 开头 256 字节的 boot2（CRC32），复制到 SRAM 执行。
2. **boot2**：通过 SSI 外设（0x1800_0000）给 flash 芯片发命令，打开 QSPI XIP；结束时 `LR == 0` 则把 VTOR 设为 `0x1000_0100`、
   装入 MSP、跳到应用复位向量。arduino-pico 的 Pico 板用 `boot2_w25q080_2_padded_checksum`。
3. **SDK `crt0.S`**：读 SIO `CPUID`（非 0 号核回 ROM）→ 拷 `.data`、清 `.bss` → `runtime_init()`：
   - 复位外设（RESETS，轮询 `RESET_DONE`）；
   - `clocks_init`：XOSC 轮询 `STABLE`、PLL 轮询 `LOCK`、时钟多路选择轮询 `SELECTED`——**这些"就绪"位不给，固件就卡在启动里**；
   - 向量表复制到 RAM；初始化默认 alarm pool（TIMER）；
   - 通过 ROM 查表拿到 `memcpy/memset/clz/ctz/popcount/reverse` 和浮点函数表 `SF`/`SD`（ROM 版本 ≥ 2 时整张表从 ROM 拷贝，`float_init_rom_rp2040.c`）。
4. **arduino-pico `main()`**（`cores/rp2040/main.cpp`）：
   - RP2040 板默认 **F_CPU = 200 MHz**（`tools/makeboards.py` 里 `BuildFreq(name, 200)`），不等于 125 MHz 时先把稳压器调到 1.15 V（VREG_AND_CHIP_RESET）、
     忙等、`set_sys_clock_khz(200000)` 重新配置 PLL——**时间模型必须跟着固件设置的 clk_sys 走**；
   - `rp2040.begin()` 打开 **SysTick**（`rp2040.getCycleCount()` 用）；
   - 默认 USB 栈时 `USB.begin()` + `Serial.begin()`；
   - 只有定义了 `setup1/loop1` 才启动 core1，其余情况全程单核。

### 2.2 Arduino API 用到的硬件

Pico 板默认引脚来自 `variants/rpipico/pins_arduino.h`。

| API | arduino-pico 的实现 | 需要的模型 |
|---|---|---|
| `pinMode` / `digitalWrite` / `digitalRead` | SDK `gpio_*` | SIO + IO_BANK0（功能选择 FUNCSEL）+ PADS_BANK0（上下拉、输入使能） |
| `delay` / `delayMicroseconds` | `sleep_ms` / `sleep_us`：挂一个 alarm，然后循环 `WFE` | TIMER alarm；**核心等待时快进到下一个事件** |
| `millis` / `micros` | `time_us_64` / `time_us_32` | TIMER |
| `attachInterrupt` | IO_BANK0 的 `PROC0_INTE/INTS` + NVIC | GPIO 中断 |
| `analogWrite` | 硬件 PWM（`pwm_init`、`pwm_set_gpio_level`） | PWM（8 个 slice，每个 A/B 两路） |
| `analogRead` | ADC：GP26/27/28 = 通道 0/1/2，通道 4 = 片内温度 | ADC（12 位） |
| **`Serial`** | **USB CDC**。选 `usbstack=nousb` 时是空实现，源码注释原文："NO_USB selected. No output to Serial will occur!" | USB 设备控制器 + 模拟主机端枚举 CDC |
| `Serial1` / `Serial2` | UART0 / UART1（PL011），默认 GP0/GP1、GP8/GP9 | UART |
| `Wire` / `Wire1` | `i2c_write_blocking_until` / `i2c_read_blocking_until`（DesignWare I²C，轮询）；默认 GP4/GP5、GP26/GP27。异步接口另走 DMA | I²C 主模式 → 现有事务级 `i2c.rs` |
| `SPI` / `SPI1` | PL022；默认 SPI0 = GP16..19，SPI1 = GP12..15 | SPI 主模式 |
| `Servo` / `tone` | **PIO 状态机**（`servo.pio`、`tone2.pio`） | PIO |
| `EEPROM.commit()` | 关中断、暂停另一个核、调用 ROM 的 `flash_range_erase` / `flash_range_program` | flash 写入（在 ROM 实现里完成） |
| `pulseIn` | 轮询 `gpio_get` + `time_us_64` | GPIO + TIMER 已覆盖 |
| 整数除法 `/`、`%` | SIO 里的**硬件除法器**（`pico_divider`） | SIO `DIV_*` 寄存器 |
| `float` / `double` 运算 | ROM 里的浮点库（`SF`/`SD` 表） | ROM |
| 板载 LED | GP25（不在排针上） | 画在板子上 |

### 2.3 Wokwi 支持到什么程度（docs.wokwi.com/parts/wokwi-pi-pico）

处理器只模拟一个核；GPIO、PIO、UART、PWM、Timer、SysTick、Watchdog、RTC 完整；USB 只有 CDC；I²C、SPI 只有主模式；
DMA 只给 PIO 用；ADC 温度传感器恒为 0；SSI 只够 boot2 用。支持 arduino-pico、C SDK、MicroPython。
这可以作为"做到什么程度就够大多数教学例子用"的参考线。

---

## 3. 需要决定：ROM 从哪里来

RP2040 固件离不开 ROM：SDK 通过 ROM 查表调用内存与位运算函数、**全部 float/double 运算**、flash 擦写，core1 启动时也在 ROM 的等待循环里接收入口地址。

### 方案 A：内置官方 bootrom 二进制（16 KB，rp2040js 就是这么做的）

- 优点：行为与芯片一致（包括浮点结果的最后一位），实现量最小。
- 问题一（许可）：pico-bootrom-rp2040 的 `LICENSE.TXT` 写明 `mufplib.S` / `mufplib-double.S`（浮点库）**不在 BSD-3 范围内**；
  其文件头的授权是 "solely on a Raspberry Pi RP2040 device. No other use is permitted"，同时说明作者另以 GPLv2 提供。
  由 Raspberry Pi 编译出的二进制能否按 GPLv2 这条路径放进本仓库（GPL-2.0-or-later）并在浏览器里运行，需要你判断。
- 问题二：`flash_range_*` 要走 SSI + flash 芯片命令模型；core1 启动要跑 ROM 里的等待循环（需要 SIO FIFO 行为精确）。

### 方案 B：ROM 用 Rust 实现（ESP32 分支的做法，推荐）

- 构造一个 ROM 映像：固定地址的头（`0x10` 魔数 `'M' 'u' 0x01`，`0x13` 版本号，`0x14`/`0x16` 函数表与数据表指针，`0x18` 查表函数），
  表项指向 ROM 区里的"陷阱地址"；PC 落到这些地址时执行对应的 Rust 函数，再返回 `LR`。
- 优点：仓库里没有二进制，没有许可问题；flash 擦写直接改 flash 缓冲区（不需要 SSI 命令模型）；core1 等待循环直接写成状态机。
- 代价：
  - float 与 double 各 32 个表项要自己实现。加减乘除、`sqrt`、整数与定点转换可以按 IEEE 754 做到逐位一致；
  - `sin/cos/tan/exp/ln/atan2` 等**不能用 Rust 标准库**（各平台 libm 实现不同，wasm 与原生会算出不同结果，违反可重复性），
    要写确定性的实现，最后一位可能与真芯片不同，记进 `docs/DEVIATIONS.md`；
  - 要逐个核实 SDK 真正用到的函数码：装好工具链后反汇编固件统计，不凭记忆。

### 方案 C：不内置，由用户上传 bootrom 文件

使用门槛高，示例电路也没法开箱即用，不建议。

---

## 4. 模块设计

### 4.1 CPU：`crates/circuit-core/src/armv6m/`

| 文件 | 内容 |
|---|---|
| `mod.rs` | `Bus` trait（`read/write(addr, Width)`，与 `rv32::Bus` 同形）、寄存器 R0–R15、MSP/PSP、xPSR、Thread/Handler 模式、`step` |
| `thumb.rs` | 16 位指令全部 + 32 位的 `BL`、`MSR`、`MRS`、`DMB/DSB/ISB`、`UDF`；标志位按手册 |
| `exception.rs` | NVIC（32 个中断、2 位优先级、挂起/使能/活动）、SysTick、SCB（`ICSR` 的 PendSV/NMI、`VTOR`、`AIRCR`、`SHPR2/3`）、8 字入栈与对齐、`EXC_RETURN` 三种值、`PRIMASK`、`SVC`、HardFault |
| `testutil.rs` | 手写指令的测试帮手 |

中断由 SoC 注入（和 `rv32` 一样，核心不认识任何外设）。WFI/WFE 置等待标志，宿主据此快进；WFE 还要有"事件寄存器"（`SEV`、中断挂起都会置位）。

### 4.2 片上系统：`crates/circuit-core/src/rp2040/`

| 文件 | 内容 |
|---|---|
| `mod.rs` | 地址分派（ROM 0x0、XIP 0x1000_0000、SRAM 0x2000_0000、APB 0x4000_0000、AHB 0x5000_0000、SIO 0xD000_0000、PPB 0xE000_0000）、**APB 原子别名**（+0x1000 异或、+0x2000 置位、+0x3000 清零，统一在分派层处理）、时间、运行循环 |
| `uf2.rs` | UF2 解析：每块 512 字节，魔数 `0x0A324655`/`0x9E5D5157`/`0x0AB16F30`，RP2040 家族号 `0xE48BFF56` |
| `rom.rs` | 方案 B 的 ROM（或方案 A 的装载） |
| `sio.rs` | GPIO 输出/方向/输入、硬件除法器、自旋锁、`CPUID`、核间 FIFO |
| `gpio.rs` | IO_BANK0 功能复用与输出覆盖、PADS_BANK0、GPIO 中断（边沿锁存、电平） |
| `system.rs` | RESETS、CLOCKS、XOSC、PLL、VREG、WATCHDOG、PSM：寄存器存取 + 就绪位；**由 PLL 与时钟选择寄存器算出 clk_sys** |
| `timer.rs` / `uart.rs` / `i2c.rs` / `spi.rs` / `adc.rs` / `pwm.rs` | 各自的寄存器、状态、推进函数与中断线（照 `avr/` 的一外设一文件） |
| `ssi.rs` | 只够 boot2 通过的最小实现（方案 B 下不需要 flash 命令模型） |
| `pio.rs` | 2 个 PIO 块 × 4 个状态机，9 种指令、FIFO、时钟分频；**按 CPU 周期时间推进** |
| `usb.rs` | USB 设备控制器 + 模拟主机端的枚举与 CDC 收发 |
| `pins.rs` | 带周期戳的引脚变化日志（同 `avr/pins.rs`） |

### 4.3 板子元件：`crates/circuit-core/src/elm/pico.rs`

- 类名 `RaspberryPiPicoElm`。**dump type 待定**：226/227 已被主工作区未提交的步进电机 / A4988 占用，ESP32 分支也会要一个，合并前统一分配。
- 40 个排针按实物顺序排两列（间距 16）：
  左列 1–20：GP0 GP1 GND GP2 GP3 GP4 GP5 GND GP6 GP7 GP8 GP9 GND GP10 GP11 GP12 GP13 GND GP14 GP15；
  右列 40–21：VBUS VSYS GND 3V3_EN 3V3 ADC_VREF GP28 AGND GP27 GP26 RUN GP22 GND GP21 GP20 GP19 GP18 GND GP17 GP16。
  26 个 I/O（GP0–GP22、GP26–GP28）各占一个内部节点与一个电压源，照 Uno 的 `do_step` 写法。
- 电气：输出 3.3 V；复位后 FUNCSEL 为空（不驱动）、PADS 默认**下拉**打开；上拉/下拉取数据手册的 50–80 kΩ 范围内一个值；
  输入阈值取 3.3 V 电源下的中间值（写进偏离清单）；RUN 低电平保持复位（同 Uno 的 RESET）。
- 电源脚：Uno 的 5V/3V3 是被动端点。Pico 先保持一致；如果要"用板子给外设供电"，两块板一起改。
- I²C：按 FUNCSEL 找出当前是 I2C0/I2C1 的 SDA/SCL 的引脚，用它们的节点对接 `st.i2c`（引脚可以重映射，这比 Uno 固定 A4/A5 多一步）。
- 引脚跳变：声明全部 26 个 I/O，照 Uno 的 `publish_pin_traces` 发布，`hz` 用当前 clk_sys。

### 4.4 宿主接口与前端

- 固件是 **UF2 二进制**（Uno 是 hex 文本）：`Elm` trait 与 wasm 要加按字节上传的接口；电路文件照 Uno 用 URL-safe base64，只存 flash 实际占用的块。
- 串口控制台要能选 UART0 / UART1 / USB CDC。
- `web-next/src/lib/elements.ts` 的 "Microcontrollers" 分组加 Pico，`i18n.ts` 补文案；两个前端的 smoke 都要跑。

---

## 5. 时间模型

- **沿用 Uno 的原则**：以仿真时间为基准，每个被接受的时间步推进一段固件时间，固件相对墙钟是慢放。
- **周期长度跟着固件设置的 clk_sys 变**（启动时 125 MHz，arduino-pico 默认改到 200 MHz）。TIMER 的微秒计数由累计时间推出：
  按"周期数 × 1 000 000 ÷ 频率"做整数累加、余数进位，不累积误差，也不用浮点。
  因此 Uno 的 `cycles_per_step` 参数在这里更适合改成"每步固件时间"，频率变化时每步的固件时间不变。实现时再定，并写清与 Uno 的差别。
- **每条指令的周期数是近似值**（ARM 没有公开逐条周期表；参考 TRM 的流水线说明与 rp2040js 的计数）。
  只影响 `busy_wait_at_least_cycles` 这类按周期忙等的代码和跳变的周期戳，记进偏离清单。
- **WFI/WFE 快进**：核心等待时直接跳到下一个事件（TIMER alarm、SysTick、外设的下一次状态变化、本步结束）。
  `delay()` 走的就是 alarm + WFE，这是示例电路跑得动的关键。
- **所有外设在同一个时间轴上推进**：PWM 计数、UART 位时间、I²C SCL 周期、PIO 分频都按周期算，引脚跳变带周期戳，下游的舵机、595 才能按记录回放。
  **不要照搬 rp2040js 的 PIO 调度**：它用 `setTimeout` 每次跑 1000 步，和 CPU 时间不同步（`src/peripherals/pio.ts` 的 `run()`），脉宽因此不准。
- **速度要实测**：200 MHz 下一个 5 µs 的时间步是 1000 个周期，Uno 同样步长只要 80 个。M1 结束时在原生与 wasm 下各测一次每秒指令数，再决定示例电路的步长设置。

---

## 6. 分阶段计划

每一阶段都按 TDD：先写手算期望值的单元测试，再用真实固件做端到端测试（Arduino 那边的教训：手写的整齐输入覆盖不到真实固件的路径）。

| 阶段 | 内容 | 验收 |
|---|---|---|
| **M0 工具与指令集** | 依赖安装；UF2 解析；`armv6m` 全部指令 + 异常模型 | 每条指令的编码真值来自 `arm-none-eabi-as`（不凭手册手算）；异常入栈/返回、优先级、PendSV/SysTick 单元测试 |
| **M1 能启动、能闪灯** | ROM（按 §3 的决定）、系统寄存器就绪位、SIO（含除法器）、IO_BANK0/PADS、TIMER、SSI + boot2、SysTick；Pico 板元件 + GPIO 桥 + 跳变记录 + WFE 快进；测速度 | arduino-pico 的 blink（默认 USB 栈与 `nousb` 两种都能启动，USB 寄存器不把固件卡住）；LED 在电路里按 `delay` 周期翻转；测试电路的读数与 `millis()` 一致 |
| **M2 常用外设** | UART0/1 → 串口控制台；GPIO 中断；ADC（含温度通道）；PWM | `Serial1` 回显；`attachInterrupt`；`analogRead` 读分压；`analogWrite` 调光（沿用 `tests/leds.rs` 的做法） |
| **M3 总线** | DesignWare I²C 主模式 → `i2c.rs`；PL022 SPI；flash 写入 → `EEPROM` | `LiquidCrystal_I2C` 在 Pico 上驱动 LCD 16x2（两种时间结构）；`EEPROM.commit` 后复位仍能读回 |
| **M4 PIO** | PIO 全部指令、FIFO、分频，按周期推进并发布跳变；DMA 只做 PIO 需要的部分 | arduino-pico 的 `Servo.write(0/90/180)` 让现有舵机元件转到对应角度；`tone` 频率 |
| **M5 USB CDC** | USB 设备控制器 + 模拟主机枚举 | 默认 USB 栈下 `Serial.println` 出现在控制台；（可选）MicroPython REPL |
| **M6 双核** | core1、核间 FIFO、`multicore_lockout` | `setup1/loop1` 草图；`EEPROM.commit` 暂停另一个核 |
| **M7（可选）Pico 2** | RP2350：RISC-V 模式复用 `rv32`（需补 Zba/Zbb/Zbs/Zbkb/Zcb/Zcmp），新的 bootrom 与镜像格式 | 另行调研 |

前端（菜单、控制台、示例电路、smoke）在 M1 末开始，随各阶段补。

---

## 7. 依赖（需要你安装）

### 现在就需要：arduino-pico 内核

arduino-cli 的配置里**已经有** arduino-pico 的板管理地址（`arduino-cli config get board_manager.additional_urls` 已核实），只需：

```bash
arduino-cli core update-index
arduino-cli core install rp2040:rp2040@6.1.0
```

- 下载量约 500 MB：平台本身 133 MB、`pqt-gcc`（arm-none-eabi）104 MB、`pqt-gcc-riscv` 172 MB、`pqt-python3` 90 MB，其余几个很小；
  装到 `~/Library/Arduino15/packages/rp2040/`。
- 用途：
  - `arduino-cli compile --fqbn rp2040:rp2040:rpipico` 编出 `.uf2` / `.elf` 作为测试固件（`.ino.txt` 原文一起进仓库，同 Uno 的规矩）；
  - `arm-none-eabi-as` / `objdump`：核对指令编码、写手写汇编固件、反汇编统计 ROM 函数码；
  - 内含的 pico-sdk 头文件（寄存器定义）与 `pioasm`、`picotool`。
- 不需要另外装 brew 的 `arm-none-eabi-gcc`、`cmake`，也不需要单独克隆 pico-sdk。

### 以后的阶段再装（到时候再问）

- M4：Adafruit NeoPixel 库（PIO 的第二个验收对象）。
- M5：MicroPython 的 Pico UF2 固件（下载一个文件，不是安装）。
- 可选：rp2040js 作为逐条指令对比的参照（Node 项目，放在临时目录 `npm install`），用于排查 CPU 实现错误。

---

## 8. 预先登记的风险与偏离

- M6 之前只模拟 core0，带 `setup1/loop1` 的草图不支持。
- M5 之前 `Serial`（USB）没有输出，固件照常运行；需要改用 `Serial1`。
- M4 之前 `Servo`、`tone`、NeoPixel 不工作。
- 方案 B 下浮点超越函数的最后一位可能与芯片不同。
- I²C 是事务级、读方向晚一个时间步（与 Uno 相同，见 `docs/ARDUINO.md` §2）。
- 指令周期数是近似值；片内温度传感器返回固定值。
- **固件体积**：arduino-pico 最小草图的 flash 占用要实测，预计比 Uno 大一个数量级以上，电路文件会明显变大，`cct=` 分享链接可能放不下。
- Pico W、RP2350 不在前六个阶段内。
