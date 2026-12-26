# ESP32 仿真 — circuitjs-rs

ESP32 这条线（RISC-V 核、ESP32-C3 片上系统、ESP32-C3-DevKitM-1 板元件）的专题文档：
**现状、有意偏离、踩过的坑、往后怎么扩展**。要加外设、加 ROM 函数、加固件测试，从这里开始。

与其他文档的分工：`docs/TECHNICAL.md` 是状态与保真取舍摘要，`ARCHITECTURE.md` 讲为什么这样分层，
`docs/ARDUINO.md` 是 AVR/Uno 那条线（I²C 总线、引脚跳变记录这些两块板共用的层在那里讲得更细）。
本文是实现向的细节，加了东西之后三处都要同步。

`../circuitjs1/`（Java 原版，只读）**没有任何 ESP32/RISC-V 代码**——这块是纯新增，
规范来源是 RISC-V 非特权/特权规范、ESP-IDF 5.5.5 随 Arduino-ESP32 3.3.11 发布的寄存器头文件
（`soc/esp32c3/register/soc/*_reg.h`）、HAL 头文件（`hal/esp32c3/include/hal/*_ll.h`）、
ROM 链接脚本（`ld/esp32c3.rom*.ld`），以及用真实 `arduino-cli` 编译出来的固件本身。

---

## 0. 验证命令

```bash
cd /Users/xvan/agents-home/circuitjs/circuitjs-rs

cargo test -p circuit-core --lib esp32c3 rv32      # 单元测试：RV32 指令、各外设、ROM 函数
cargo test -p circuit-core --release --test esp32c3  # 端到端：9 组真实固件 + 板子接进电路（release 下约 1.6 s）
cargo test -p circuit-core --release --test esp32c3_examples  # 菜单里的 ESP32 示例电路
cargo test -p circuit-wasm an_esp32c3                # wasm 会话里上传 .bin 并收到串口输出
cargo clippy --workspace --all-targets             # 期望：0 warning

# 无头运行任意固件，排查"卡在哪 / 缺哪个寄存器 / 缺哪个 ROM 函数"
cargo run --release -p circuit-core --example esp32c3_run -- <sketch>.ino.merged.bin 2000
```

`esp32c3_run` 的选项：`[ms]` 运行的固件毫秒数；`--calls N` 单步并在结束时列出最后 N 次函数调用
（地址喂给 `riscv32-esp-elf-addr2line -f -e <sketch>.ino.elf`）；`--window FROM TO` 打印这段毫秒内的每次调用；
`--volts PAD V` 给 GPIO0–5 之一加电压（ADC 用）；`--peek ADDR N` 结束时读 N 个寄存器。
它总会打印控制台输出、停机原因、程序计数器长时间不动的位置、中断矩阵状态、每个引脚的跳变次数，
以及**固件读写过但没有模型的寄存器清单**——这份清单是加外设时最有用的线索。

改了 `crates/` 之后**必须重建 wasm**，否则两个前端跑的还是旧核心：

```bash
wasm-pack build crates/circuit-wasm --target web --out-dir ../../web/pkg
```

**worktree 必须和 `circuitjs1/` 同级**（`circuitjs/circuitjs-rs-esp32`），测试与 `corpus_report` 按相对路径
`../circuitjs1` 找原版电路。

---

## 1. 现状

| 层 | 文件 | 内容 |
|---|---|---|
| RISC-V 核 | `crates/circuit-core/src/rv32/` | RV32IMC + Zicsr，只有机器模式；压缩指令先展开成 32 位再执行；`Bus` trait 让片上系统接管访存与个别 CSR |
| 片上系统 | `crates/circuit-core/src/esp32c3/mod.rs` | 内存映射、运行循环、复位、直接启动、事件调度 |
| ROM | `esp32c3/rom.rs`、`esp32c3/md5.rs` | 用 Rust 按地址实现 ROM 函数（136 个入口），不加载乐鑫的 ROM 镜像 |
| 启动 | `esp32c3/image.rs`、`flash.rs`、`firmware.rs` | 分区表、应用镜像（校验和）、MMU 映射；上传文件（合并镜像或应用镜像）与电路文件里的压缩载体 |
| 外设 | `esp32c3/` 其余文件 | 见下节 |
| 板元件 | `crates/circuit-core/src/elm/esp32c3.rs` | ESP32-C3-DevKitM-1（dump type **231**）：两排 15 针、GPIO 桥、RST、ADC 输入、I²C 接入、引脚跳变发布、板载 RGB LED；编辑对话框里可改"每个时间步的时钟周期数"（默认 800，即 5 µs 步长下与电路同速；固件等待多时调大）。ESP32-C3 Super Mini（dump type **233**，类名 `Esp32c3SuperMiniElm`）是同一个元件换一份板型描述（`Board`）：两排 8 针（左 5V、GND、3V3、IO4…IO0，右 IO5…IO10、IO20 (RX)、IO21 (TX)），没有 RST 引脚，GPIO8 上是低电平点亮的蓝色 LED（只画出来，不接进电路）；Arduino-ESP32 的 `nologo_esp32c3_super_mini` 板定义默认打开 "USB CDC On Boot"，控制台跟着走 USB |
| 端到端测试 | `crates/circuit-core/tests/esp32c3.rs` | 20 个：9 组 `arduino-cli` 固件（闪灯串口 / 输入与 NVS / 模拟量与 PWM / I²C / 板载 RGB LED / 重启与 panic / 两种看门狗 / 周期计数器 / USB CDC 串口）+ 板子在电路里（闪灯负载、分压读数、LCD1602 I2C 显示、RGB LED、RST、存档往返、空板、控制台切到 USB） |
| fixture | `crates/circuit-core/tests/fixtures/esp32c3/` | `blink_serial` / `io` / `analog` / `i2c` / `rgb` / `restart` / `wdt` / `cycles` / `usb_cdc` 九个应用镜像（`.bin`）+ 源码（`.ino.txt`）+ 默认分区表 |
| 宿主 API | `crates/circuit-wasm/src/{session,lib}.rs` | `uploadFirmwareBin(i, bytes)`；串口沿用 `takeArduinoSerial` / `arduinoSerialInput` |
| 前端 | `web-next/…/SerialConsole.svelte`、`web/src/serial-console.ts` | 板子下拉框多一项 ESP32-C3，上传按钮在 ESP32 时接受 `.bin` |
| 调试工具 | `crates/circuit-core/examples/esp32c3_run.rs` | 见 §0 |

### 已实现

**CPU**：RV32I 全部、M 扩展（除零与溢出按规范给值）、C 扩展全部 16 位编码、Zicsr（CSRRW/S/C 及立即数版本；
写 x0 的 CSRRW 不读）、`ecall`/`ebreak`/`mret`/`wfi`。CSR：`mstatus`（只有 MIE/MPIE，MPP 恒为 11）、`misa`
（RV32IMC，只读）、`mtvec`（向量模式 `base + 4 × cause`）、`mepc`、`mcause`、`mtval` 等；只读 CSR 写入报非法指令。
乐鑫的性能计数器 CSR（`0x7E0`–`0x7E2`）由片上系统接管：交接时已在计周期（`esp_cpu_get_cycle_count`、
`esp_random` 用到），按 `SYSTEM_SYSCLK_CONF`/`SYSTEM_CPU_PER_CONF` 选的 CPU 频率计数（交接时是 PLL 80 MHz）。

**时间**：1 tick = 160 MHz 的一个时钟周期（6.25 ns），每条指令 1 tick。外设都以 tick 计时并报告
"下一件事发生在哪个 tick"，运行循环到点才服务；`wfi` 直接跳到下一个事件，所以空闲的草图（`delay` 里）
几乎不花宿主时间。本机 release 构建跑满负荷的计算（数素数的循环）约每秒 1.2 亿条指令，比真机慢一些；
浏览器里的 wasm 更慢，且前端默认速度每秒约 165 个时间步，所以固件密集的电路要调大"每个时间步的时钟周期数"。

**启动**：不跑 ROM 引导与二级 bootloader，而是直接做它们留下的结果——读 0x8000 的分区表，选 factory 或 ota_0，
校验应用镜像，把 DROM/IROM 段映射进 MMU（128 项、64 KiB 页），把 RAM 段拷进 SRAM/RTC RAM，
在 ROM 栈（`0x3FCDE710`）上从入口开始执行；并填好应用会去读的 ROM 变量（flash 参数结构、ROM 内存布局表、
打印开关、coex 版本字符串），CPU 时钟停在 bootloader 留下的 PLL 80 MHz（见 §3 第 20 条）。

**ROM（`rom.rs`）**：`esp_rom_printf`、`esp_rom_delay_us`、复位原因、软件复位（真的重启芯片）、Cache 系列
（不建模缓存，都是空操作或返回固定值）、CPU 频率、GPIO 矩阵与 IO MUX 选择、中断矩阵与 `esprv_intc_*`、
MD5、CRC32、eFuse 的 SPI 配置、内部 I²C（`rom_i2c_*`，模拟模块的寄存器按字节存下）、newlib 的一组字符串函数、
`qsort`（比较函数回调进固件执行）、`itoa`、`strtoul`，以及 libgcc 的全部整数/浮点辅助函数（复数运算的四个除外）。
碰到没实现的 ROM 地址就停机并报告地址，不会乱跑。

**外设**（寄存器布局与复位值都来自头文件，每个文件顶部写明取舍）：

| 外设 | 文件 | 要点 |
|---|---|---|
| 中断矩阵 + CPU 中断 | `intc.rs` | 62 个源映射到 31 条线；优先级 ≥ 阈值（且 > 0）才触发，同优先级取小线号 |
| 系统定时器 | `systimer.rs` | 两个计数器、三个比较器（单次/周期），FreeRTOS 节拍靠它 |
| 定时器组 ×2 | `timg.rs` | T0 定时器、看门狗（超时真的复位芯片，复位原因照实报告）、RTC 慢时钟校准 |
| RTC 控制器 | `rtc_cntl.rs` | RTC 定时器、复位原因、STORE 寄存器（复位后保留） |
| eFuse | `efuse.rs` | 出厂熔丝：MAC 02:C3:00:00:00:01（本地管理地址）、芯片版本 v0.4、ADC 校准（校准点在模型 ADC 的直线上） |
| UART ×2 | `uart.rs` | FIFO、按波特率计时的帧、电平/锁存中断；UART0 是控制台。两个 UART 都接到 `crate::uart` 的字节级总线：发完的字节贴到 TX 引脚所在的节点，RX 引脚所在节点上收到的字节送进接收 FIFO（引脚按 GPIO 矩阵找，UART0 在 IO MUX 默认功能时是 GPIO21/GPIO20），所以 `Serial1.begin(…, rx, tx)` 能和 Uno 等其他板子互发；不在引脚上画波形 |
| USB Serial/JTAG | `usj.rs` | 接着一台 USB 主机：每毫秒一个帧起始标志（`SOF` 中断位、`FRAM_NUM`），交出的包按全速总线上一次传输的时长取走，输入按包送进 OUT 端点；程序打开接收中断（Arduino 的 `HWCDC`）后，控制台改用这个口（见 §2） |
| SPI0/SPI1 + flash 芯片 | `spi_mem.rs`、`flash_chip.rs` | SPI1 执行用户命令与内建命令；flash 芯片照 JEDEC 命令编程/擦除（瞬时完成），NVS 因此可用 |
| GPIO + IO MUX | `gpio.rs` | 22 个引脚、矩阵输出选择、上下拉、开漏、边沿/电平中断、带 tick 戳的跳变日志 |
| ADC | `saradc.rs` | 单次采样；GPIO0–4 是 ADC1，GPIO5 是 ADC2；四档衰减满量程 750/1050/1300/2500 mV；读数按 ESP-IDF 的非线性修正弯曲，`analogReadMilliVolts` 读回引脚电压 |
| LEDC | `ledc.rs` | 4 个定时器、6 个通道；PWM 边沿按分频精确落到 tick；硬件渐变与完成中断 |
| RMT（发送） | `rmt.rs` | 通道 0/1；符号在发送器走到时才从 RMT 内存读（发送中补写的符号会发出去）；结束/阈值/循环/越界中断 |
| I²C | `i2c.rs` | 主机模式命令列表（开始/写/读/停止/结束、ACK 检查），按 SCL 周期计时，走电路的事务级总线 |
| SPI 主机（GPSPI2） | `spi2.rs` | Arduino 用的"用户自定义事务"路径：`W0..W15` 按字节流收发、MSB/LSB 先、四种模式、按 `SPI_CLOCK` 分频计时；SCK、MOSI、CS0 作为矩阵信号逐沿送到引脚（引脚跳变记录与当场应答的器件都能用），MISO 在采样沿当时经输入矩阵读取；不做命令/地址/dummy 阶段、DMA、从机模式和中断线（Arduino 轮询 `USR`） |

### 现在能用什么 / 不能用什么

能用，并有真实固件测试：`Serial`（收发；"USB CDC On Boot" 打开时走芯片自带 USB，含 `while (!Serial)`）、`millis`/`delay`、`pinMode`/`digitalWrite`/`digitalRead`
（含 `INPUT_PULLUP`/`INPUT_PULLDOWN`）、`attachInterrupt`、`analogRead`、`analogReadMilliVolts`、`analogWrite`、
`ledcAttach`/`ledcRead`/`ledcFadeWithInterrupt`、`Wire`（主机：扫描、写、`requestFrom`）、`Preferences`（NVS，
重新上电后还在）、`ESP.getChipModel`/`getChipRevision`/`getEfuseMac`、`LED_BUILTIN`（Arduino 的 C3 变体把它定义成
板载 RGB LED，`digitalWrite` 走 RMT）与 `rgbLedWrite`、`ESP.restart`、`esp_reset_reason`、`RTC_NOINIT_ATTR`
变量跨重启保留，以及非法访存后 ESP-IDF 的 panic 报告（Guru Meditation、寄存器与栈转储）与自动重启，
还有它们底下的 FreeRTOS 调度。

在同一时间步内应答固件的器件（`crate::pin_device`）接到板子上也能用，并有固件测试（`tests/esp32c3_parts.rs`）：
HC-SR04 配 `pulseIn`、DHT22 配 Adafruit DHT 库本身、两片级联的 74HC165 配 `shiftIn` 与逐位 `digitalRead`。
和 Uno 一样，板子在所有元件的 `step_finished` 之后运行固件（`run_firmware`）；有器件和板子共用节点时，芯片按
`Esp32c3::run_attended` 运行：被接上的引脚一变就停下来告诉器件，器件自己要改输出时也停下来，然后把线上的电平
交给引脚。`esp_rom_delay_us` 一次跳过整段延时，器件在延时结束后补上进度（延时期间芯片本来就不读引脚）。

中断看门狗（关中断死循环 300 ms 后 panic 重启，`esp_reset_reason` 为 5）与任务看门狗（订阅的任务不喂狗，
报告任务名后 panic 重启，原因为 6）也有固件测试。实现了但还没有固件测试：开漏输出（`PAD_DRIVER`，有单元测试）。

任务看门狗报告里的时间戳（`E (611) task_wdt: …`）约是重启后实际时间的两倍，这是 ESP-IDF 自己的算法，
不是模型的错误（见 §3 第 19 条）。周期计数器与系统定时器对得上（`cycles` 固件测试：上电后与重启后
都是每微秒 160 个周期，见第 20 条）。

`Esp32c3::resets()` 记下上电以来的每次复位（tick 与 ROM 的复位原因码），`esp32c3_run` 结束时会列出来。

不能用（会停机报告缺失的 ROM 函数，或卡在没有模型的寄存器上）：

- **Wi-Fi / 蓝牙**：射频、PHY 与协议栈的 ROM 函数一个都没做，这是最大的缺口，短期也不打算做。
- SPI 的 DMA 与从机模式、RMT 接收、I2S、TWAI、温度传感器、硬件加解密加速器
  （SHA/AES/RSA，`mbedtls` 会用到）、Light/Deep sleep 的唤醒、I²C 从机模式、ADC 连续采样（DMA）。
- 不经 Arduino 的二级 bootloader、flash 加密、安全启动、OTA 切换分区（启动只认 factory/ota_0）。

---

## 2. 有意偏离（都在代码注释与 TECHNICAL/ARCHITECTURE 里写明）

- **ROM 用 Rust 实现，不加载乐鑫的 ROM 镜像**：仓库与网页都不需要另外取得 ROM 文件；按地址实现的函数
  只做 ESP-IDF 实际调用到的部分。代价是每遇到一个没实现的 ROM 函数就要补一个（`esp32c3_run` 会直接报地址）。
  每次调用按"ROM 里大约要执行多少条指令"估一个 tick 数，不是实测。
- **跳过 ROM 引导与二级 bootloader**：芯片从应用入口开始，时间从 0 算起；真机上这两段要花的时间这里没有，
  所以同一时刻 `millis()` 比真机小。
- **每条指令 1 tick**：不建模流水线、分支预测、缓存未命中带来的时序差异；`delay` 之类的节奏是准的，
  忙等循环的长度只按指令条数算。
- **引脚读数**：芯片自己在驱动的引脚读到的是自己的驱动电平；电路里用导线或标签直接连在一起的几个引脚，
  在同一时间步内互相读到对方的驱动（`Gpio::set_links`，低电平优先），所以 MOSI 跳线到 MISO 的回环当场成立。
  其余情况读的是上一步解出的节点电压，比如 `setup()` 里刚打开上拉，同一步内第一次读仍是上拉前的电压。
- **CPU 频率固定 160 MHz**：`setCpuFrequencyMhz` 改的是时钟寄存器与 ROM 里报告的值，模型运行速度不变；
  只有周期计数器（`esp_cpu_get_cycle_count`）按寄存器选的频率计数，这样 ESP-IDF 换频率时对它的换算才对。
- **缓存与 MMU**：映射过的 flash 总是可读，没有缓存失效与命中时间；flash 编程/擦除瞬时完成。
- **ADC 是一条直线加上 ESP-IDF 预期的非线性**：直线从 0 到满量程，eFuse 里的校准点就在这条直线上，所以 ESP-IDF
  第一步换算出的正是这条直线；第二步它会减去为 C3 标定的修正多项式（`curve_fitting_coefficients.c` 的
  `adc1_error_coef_atten`/`adc1_error_sign`，系数从编译好的固件里读出）。模型把读数按这个多项式弯过去：
  输入电压 V 时，取满足 `u − 修正(u) = V` 的 u（迭代 4 次），`raw = round(u / 满量程 × 4095)`。于是
  `analogReadMilliVolts` 读回的就是引脚电压，误差只剩 ESP-IDF 整数运算的舍入：12 dB 下 −3.3～+1.1 mV，
  其余三档 −2.4～+1.5 mV（0.5 V 读 499，1.65 V 读 1650，1.8 V 读 1799）；`analogRead` 的原始值则带着这段弯曲
  （1.8 V 读 2969，直线是 2948）。读数在 u 到满量程时饱和，四档分别在 744.6/1039.9/1288.3/2452.8 mV，
  这也是 ESP-IDF 用这组 eFuse 校准点能换算出的最大值。无噪声、无偏置。
- **LEDC**：占空比寄存器的 4 位小数（抖动）忽略；RC_FAST 时钟按标称 17.5 MHz；`CLK_EN` 不门控
  （ESP-IDF 在 C3 上从不置它）。
- **I²C 走事务级总线**，与 Uno 相同（理由见 `docs/ARDUINO.md` 与 `i2c.rs` 模块注释）：SDA/SCL 引脚保持上拉电平，
  不出现波形；一整张命令列表在它的比特时长结束时一次执行；无仲裁、时钟拉伸、超时。读到的是从设备上一个时间步
  排好的字节。板子在固件把控制器接到引脚之前，按 Arduino 默认的 SDA=IO8、SCL=IO9 去取总线快照。
- **控制台跟着程序的 `Serial` 走**：DevKitM-1 的 USB 口接的是板上 USB 转串口芯片，也就是 UART0，所以控制台默认是
  UART0。但 XIAO_ESP32C3、ESP32C3 Super Mini 这类板子的 USB 口直接接芯片自带的 USB Serial/JTAG，Arduino 按它们
  编译时默认打开 "USB CDC On Boot"，`Serial` 走那个口。为了让这类固件在仿真里也能用，程序一旦打开 USB Serial/JTAG
  的接收中断（`HWCDC::begin` 会这样做；ESP-IDF 自己往这个口写日志时从不开中断），控制台就改用这个口，输出与输入都
  走它，UART0 的输出不再进控制台（ESP-IDF 的日志两个口都写，两边都收会重复）。芯片复位后保持，重新上电或重新上传
  才回到 UART0。板子信息里会多一行 `serial console: USB Serial/JTAG`。真实的 DevKitM-1 做不到这一点：这类固件在
  它的 USB 口上没有输出。模型里的 USB 主机从上电起一直连着；它交出的包立即开始传输、按全速总线上一次传输的比特数计时，
  不会因为总线上别的通信而让程序等待。
- **随机数是固定种子的 xorshift32**：真机混入射频与 ADC 噪声；这里同一份固件同样输入逐位复现。
- **eFuse 是只读的**：编程命令会完成但不烧写任何位。MAC 地址用本地管理地址，避免与真实设备混淆。
- **板子不供电**：3V3/5V/GND 排针是无源的，和 Uno 一样；引脚高电平是 3.3 V 电压源经 1 Ω，内部上下拉 45 kΩ，
  释放是 1e8 Ω；逻辑阈值取 1.65 V。
- **电路每步只看一次引脚电平**：PWM 等快速跳变在芯片里是逐边沿的，电路只在时间步结束时看到当时的电平；
  读引脚跳变记录的元件（74HC595、舵机、并口 LCD）能看到每个边沿。
- **RMT 不做载波调制**（复位值里 `CARRIER_EN` 是 1，ESP-IDF 不用载波时会关掉它）；多通道同步启动与接收通道不建模。
- **板载 RGB LED 不在电路里**：它解码 GPIO8 自己的脉冲（按 WS2812B 数据手册：高电平 ≥ 0.6 µs 为 1，
  低电平 ≥ 50 µs 锁存），不消耗电流；画出来的颜色比字节值亮（非零通道映射到 64–255），否则 Arduino 默认的
  亮度 64 在屏幕上几乎是黑的。芯片 RST 不清掉颜色（LED 由板上 3V3 供电），仿真复位与重新上传才清。

---

## 3. 踩过的坑（别重踩）

1. **worktree 放错位置测试会找不到原版电路**：必须和 `circuitjs1/` 同级。
2. **RTC 慢时钟校准从复位起就要在跑**：ESP-IDF 启动时直接读校准结果，等不到它发起的那一次。
3. **模拟模块的"校准完成/锁定"标志要读成已置位**：内部 I²C 上 `I2C_ULP` 与 `I2C_BBPLL` 的状态位，否则启动卡在轮询。
4. **ROM 自己的数据要先填好**：`rom_spiflash_legacy_data` 指向的 flash 参数、`ets_rom_layout_p` 指向的内存布局表
   （堆的起点从这里来）。
5. **`qsort` 的比较函数在固件里**：ROM 函数要能回调固件（`call_guest`，返回地址是 ROM 窗口里一个不存在函数的地址）。
6. **性能计数器在交接时已经在计数**：固件读周期计数从不先使能它。
7. **中断阈值比较是 `>=`**：写成 `>` 时 FreeRTOS 的节拍中断永远进不来。
8. **esptool 会插一个加载地址为 0 的填充段**让代码段对齐到页；bootloader 既不映射也不加载它，模型要跳过，
   否则报"镜像截断"。
9. **`millis()` 每两秒多出 5 ms 不是 bug**：Arduino 核心的 `loopTask` 在距上次让出超过 2000 ms 时
   `vTaskDelay(5)`（`cores/esp32/main.cpp` 的 `yieldIfNecessary`）。
10. **ADC 自校准把通道设成 `0xF`**：单元由 `ADC1/ADC2_ONETIME_SAMPLE` 使能位决定，不能从通道字段的第 3 位推断；
    否则校准一直等不到完成中断。
11. **没有 eFuse 校准数据时 `analogReadMilliVolts` 返回 0**（`adc_cali_create_scheme_curve_fitting` 报
    "Calibration required eFuse bits not burnt"）。
12. **LEDC 在 C3 上不设 `CLK_EN`**：按寄存器描述去门控时钟，PWM 永远不动。
13. **Arduino 把满量程占空比改成 `2^bits`**：`ledcFade(…, 1023, …)` 最后读回 1024，引脚一直为高，这是库的行为。
14. **对测试文件跑 `rustfmt` 会顺带格式化 `tests/harness/mod.rs`**（它是子模块），提交前 `git checkout` 恢复。
15. **reset 会重建整条总线**：电路那一侧的东西（引脚电压、I²C 快照、未取走的总线事件、控制台）要显式带过去。
16. **Arduino 的 C3 变体里 `LED_BUILTIN` 不是普通引脚**：它是 `SOC_GPIO_PIN_COUNT + 8`，`digitalWrite` 会转去
    `rgbLedWrite` 走 RMT。没有 RMT 模型时，最普通的 Blink 例子会在等发送完成时永远阻塞，控制台一个字也没有。
17. **web-next 的串口面板按元件序号记板子**：换成另一个元件数相同的电路时，同一序号上的板子种类可能变了，
    要按种类重新扫描，否则上传会走错加载函数、旧日志也会串过来（smoke 里有这一条）。
18. **CPU 复位不复位 UART**：ESP-IDF 每次重启（包括 panic 之后）都用 ROM 的 `software_reset_cpu`，真机上 UART
    会把 FIFO 里剩下的字节继续发完。模型复位时整条总线重建，起初把这些字节丢了，panic 报告总在栈转储中间断掉；
    现在复位时把 UART0 还没发出的字节并入控制台，ROM 的 `uart_tx_wait_idle` 也按帧时长真的等待。
19. **日志时间戳约是实际时间的两倍不是 bug**：ESP-IDF 5.5 的 `esp_log_timestamp` 在调度器启动后第一次被调用时，
    把 `esp_log_early_timestamp()`（周期计数 ÷ 每毫秒周期数）存进静态变量 `base`，此后返回 `base + 节拍数`
    （反汇编 ELF 里的 `esp_log_timestamp` 可见）。`wdt` 草图在看门狗报告之前没有打过任何日志，`base` 在重启后
    309 ms 才取到，再加上 302 个节拍就是 611。这段算法在固件里，真机上一样会出现。
20. **周期计数器要按 CPU 时钟寄存器选的频率计数**：`esp_clk_init` 把 CPU 从 bootloader 留下的频率切到 160 MHz 后，
    把周期计数乘以"新频率 ÷ 旧频率"（`csrr 0x7e2` … `csrw 0x7e2`），旧频率由 `rtc_clk_cpu_freq_get_config` 从
    `SYSTEM_SYSCLK_CONF`、`SYSTEM_CPU_PER_CONF` 读出。起初这两个寄存器没有模型、读成 0（晶振 40 MHz），计数器却一直按
    160 MHz 计，于是启动那约 4.6 ms 被乘了 4，计数多出约 13.9 ms（看门狗日志因此是 625）。现在交接时按 bootloader 的结果
    设成 PLL 80 MHz（`bootloader_clock_configure` 跑 `rtc_clk_init`；ESP-IDF 的 `esp_restart_noos` 重启前会先切回晶振，
    所以重启后 bootloader 同样设 80 MHz），计数器按寄存器选的频率计数，`RTC_APB_FREQ_REG`（STORE5）也记下 80 MHz。
    C3 的 bootloader ELF 在 `esp32c3-libs/3.3.11/bin/`，带符号，可以直接反汇编。
21. **USB 主机要每毫秒给一个帧起始标志**：`HWCDC::isPlugged()` 调 `usb_serial_jtag_is_connected()`，它看的是 FreeRTOS
    节拍钩子 `usb_serial_jtag_sof_tick_hook` 维护的状态：每个节拍读 `INT_RAW` 的 `SOF` 位再清掉，连续 3 个节拍没看到就算断开。
    没有这个位，`while (!Serial)` 永远出不来，写入也走"未连接"的丢弃路径。
22. **主机取包不能按帧等**：起初让主机每毫秒只取一个包，ESP-IDF 的日志控制台每写一行就交包并等主机取走，panic
    打印字符写满 64 字节也要等，看门狗测试里的 panic 报告因此多花了约 270 ms，第二次复位时间超出预期。现在按全速总线上
    一次传输的比特数计时（64 字节约 51 µs）。

---

## 4. 扩展方向与配方

### 候选方向（按对电路仿真的价值排）

1. ~~SPI 主机（GPSPI2）~~：已完成（`spi2.rs`）。下一步可以是 SPI 从设备元件（SD 卡、ST7735 屏）。
2. ~~WS2812 灯带元件~~：已完成（`elm/neopixel.rs`，dump type 232），板载 RGB LED 也改用它的解码器 `Ws2812Chain`。
3. ~~UART1 引到 TX/RX 以外的引脚、`Serial1`~~：已完成（引脚按 GPIO 矩阵找，见 §1 的 UART 一行）；
   测试 `tests/serial_link.rs`：Uno → ESP32-C3 `Serial1`（RX IO4、TX IO5）→ 另一块 Uno。
4. **更多开发板**：Super Mini 已完成（dump type 233）。再加一块（如 XIAO ESP32C3）只需在 `elm/esp32c3.rs` 里写一份 `Board`
   （排针标签、GPIO 与端点的对应、有没有 RST、板载 LED 的种类、画图位置），加进 `BOARDS`，再分配 dump type 和 `ElmKind`。
5. **ESP32-S3 / 经典 ESP32**：Xtensa 核是另一份工作量，外设模型可以部分复用。
6. Wi-Fi/蓝牙：不做。

### 配方 A：让一份新固件跑起来

1. 用 `arduino-cli` 编译（§5），拿到 `.ino.merged.bin` 和 `.ino.elf`。
2. `esp32c3_run <merged.bin> 2000`：
   - **停机 "unmodelled ROM function 0x4000xxxx"**：在 `ld/esp32c3.rom*.ld` 里查名字，在 `rom.rs` 加常量与实现
     和单元测试（期望值来自 C 标准或头文件的函数说明）。
   - **"pc stuck at …"**：`addr2line` 看卡在哪个函数；多半是在轮询一个没有模型的寄存器，查看结尾的未建模寄存器清单。
   - **静默跑偏**：`--calls 40` 或 `--window` 看调用序列，和 ELF 反汇编对照。
3. 给缺的外设建模（配方 B），直到控制台输出正确。
4. 把应用镜像（`.ino.bin`，不是合并镜像）和源码（改名 `.ino.txt`）放进 `tests/fixtures/esp32c3/`，
   在 `tests/esp32c3.rs` 写端到端测试，**期望值手算**并在注释里写出推导。

### 配方 B：加一个外设

1. 从 `soc/esp32c3/register/soc/<名字>_reg.h` 取基址（`reg_base.h`）、寄存器偏移、字段与复位值；
   复位值按每个字段注释里的 `default` 拼出来，写成 `(偏移, 复位值)` 表放在文件里。
2. 从 `hal/esp32c3/include/hal/<名字>_ll.h` 看 ESP-IDF 实际怎么写它——**以驱动的用法为准**，寄存器描述里有些位
   在 C3 上根本不用（比如 LEDC 的 `CLK_EN`）。
3. 新建 `esp32c3/<名字>.rs`：GPL 头、模块注释写清来源与取舍、`read`/`write`、需要计时的话 `update(now)` +
   `next_event()`、有中断的话 `irq()`，单元测试放在同文件。
4. 接进 `mod.rs`：`SocBus` 字段、`register_read`/`register_write` 分发、`service`（更新）、`sync_interrupts`
   （中断源号查 `soc/interrupts.h`，注意枚举里带 `=` 的别名不占号）、`reschedule`（下一个事件）；
   复位时如果有电路侧的状态要带过去，在 `start` 里处理。
5. 输出信号要进 GPIO 矩阵的，在 `gpio.rs` 的 `compute_drive` 里认它的信号号（`soc/gpio_sig_map.h`），
   由外设通过 `set_signal(信号, 电平, tick)` 报告每次变化。
6. 电路侧需要的输入/输出，在 `Esp32c3` 上加方法，由 `elm/esp32c3.rs` 的 `run_firmware` 每步调用。

### 配方 C：加一个 ROM 函数

地址来自 `ld/esp32c3.rom.ld`（及 `.libc`、`.newlib`、`.libgcc` 等）；参数在 a0–a7，64 位整数与 `double` 占两个寄存器
（低位在前），返回同理；实现完设 `pc = ra`。读写固件内存用 `peek8/peek32/poke8`，越界会停机报告。
需要调用固件函数时用 `call_guest`。每个函数返回一个大致的 tick 数。

---

## 5. 工具链与 fixture 生成

需要用户自己装（本文不执行安装）：

```bash
brew install arduino-cli
arduino-cli core install esp32:esp32@3.3.11
```

编译（默认板子选项：4 MiB QIO flash、CPU 160 MHz、"USB CDC On Boot" 关闭、默认分区表；要打开 USB CDC，
板子写成 `esp32:esp32:esp32c3:CDCOnBoot=cdc`，`usb_cdc` fixture 就是这样编的）：

```bash
arduino-cli compile -b esp32:esp32:esp32c3 \
  --build-path <草稿区>/build --output-dir <草稿区>/out <草图目录>
```

`out/` 里：`<草图>.ino.bin` 是应用镜像（fixture 用它）、`.ino.merged.bin` 是从 0 开始的整片 flash
（`esp32c3_run` 与网页上传都能用）、`.ino.partitions.bin` 是分区表（和 `fixtures/esp32c3/partitions.bin` 相同时不用再放）、
`.ino.elf` 调试用。工具在 `~/Library/Arduino15/packages/esp32/tools/`：`esp-rv32/2601/bin/riscv32-esp-elf-*`
（`objdump -d`、`addr2line -f -i`、`nm -n`），头文件与链接脚本在 `esp32c3-libs/3.3.11/`。

网页里上传：两种文件都接受。应用镜像会被放到 0x10000，并配上与 `arduino-cli` 默认分区表逐字节相同的分区表
（MD5 行也对得上）。电路文件里存的是用到的 4 KiB 扇区打包后的 URL 安全 base64，没写过的 flash 不占地方。

### 菜单里的示例电路

`assets/esp32/` 是本仓库自己的 ESP32-C3 示例，菜单"电路 → ESP32"里打开，不需要装工具链：

```
assets/esp32/button-lcd.ino     草图（唯一的事实来源）
assets/esp32/board-lcd.txt      它运行的电路板：板子元件（固件处留 "-"）+ IO2 上的 LED + IO4 上的按钮 + IO7/IO6 上的 LCD1602 I2C
assets/esp32/button-lcd.txt     生成物：固件拼进板子那一行 —— 提交进仓库（约 440 KB，大部分是固件）
```

改了草图或电路板之后重新生成（需要 ESP32 核心和 `LiquidCrystal_I2C@2.0.0` 库，由使用者自己安装）：

```bash
node scripts/build-esp32-examples.mjs            # 写
node scripts/build-esp32-examples.mjs --check    # 只比对
```

它和 `build-arduino-examples.mjs` 分开，检查 AVR 例子不需要 ESP32 工具链。ESP32 的构建不能逐字节重复：
Arduino 核心的启动报告嵌了 `__DATE__`/`__TIME__`（脚本用 `SOURCE_DATE_EPOCH=0` 固定成 1970 年），镜像里还有
ELF 文件的 SHA-256（ELF 记录了临时构建目录），所以 `--check` 比较时忽略 ELF 哈希与镜像末尾的校验和、摘要。

新增一个例子要动四处：生成脚本的 `SKETCHES`/`BOARDS`、`scripts/sync-assets.mjs` 的 `EXAMPLE_SETS`（菜单名）、
`web-next/src/lib/circuit-zh.ts` 的中文名与说明、`crates/circuit-core/tests/esp32c3_examples.rs` 的行为测试。

这个例子有两处设计取舍，都是真实硬件的约束：
- **I²C 不用默认的 IO8/IO9**：板载 RGB LED 在 GPIO8 上，第一次 `rgbLedWrite` 会把 GPIO8 交给 RMT，I²C 就丢了数据线
  （起初按默认引脚做，LCD 在 `setup()` 里能写、进入 `loop()` 后再也写不进去）。所以草图先 `Wire.begin(7, 6)`，
  库里随后的 `Wire.begin()` 看到总线已启动就不再改引脚。
- **每步 640 000 个时钟周期（4 ms 固件时间）**，和 Uno 的 LCD 例子相当：前端默认速度每秒约 165 步，
  `lcd.init()` 的约 1 秒等待在 2 秒内过完。一次鼠标点击可能只按住一个时间步，所以 `loop()` 每 1 ms 查一次按钮。

---

## 6. 文件地图

```
crates/circuit-core/src/rv32/
  mod.rs          Hart、Bus trait、异常与陷入、mret、wfi
  exec.rs         32 位指令译码执行（含 M 扩展与 SYSTEM/CSR）
  compressed.rs   16 位压缩指令展开
  csr.rs          CSR 存储与各寄存器的可写掩码
  testutil.rs     测试用的内存总线与指令编码器（只在测试里编译）
crates/circuit-core/src/esp32c3/
  mod.rs          内存映射、SocBus、运行循环、复位与直接启动、对宿主的接口
  rom.rs          ROM 函数（按地址分发）、ROM 变量的初值、回调固件
  md5.rs          ROM 的 MD5
  image.rs        分区表与应用镜像解析
  flash.rs        MMU
  firmware.rs     上传文件 → 整片 flash、默认分区表、电路文件里的打包格式
  flash_chip.rs   SPI NOR flash 芯片
  spi_mem.rs      SPI0/SPI1 控制器
  intc.rs         中断矩阵
  systimer.rs     系统定时器
  timg.rs         定时器组（含看门狗、RTC 校准）
  rtc_cntl.rs     RTC 控制器
  efuse.rs        eFuse 控制器与出厂熔丝
  uart.rs         UART
  usj.rs          USB Serial/JTAG
  gpio.rs         GPIO、GPIO 矩阵、IO MUX
  saradc.rs       ADC
  ledc.rs         LED PWM
  rmt.rs          RMT 发送
  i2c.rs          I²C 控制器（主机）
  tests.rs        芯片级测试
crates/circuit-core/src/elm/esp32c3.rs     ESP32-C3-DevKitM-1 板元件
crates/circuit-core/tests/esp32c3.rs       端到端测试
crates/circuit-core/tests/fixtures/esp32c3/ 固件与源码
crates/circuit-core/examples/esp32c3_run.rs 无头运行与排查
```
