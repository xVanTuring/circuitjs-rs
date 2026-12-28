# circuitjs-rs

[English](README.md) | **简体中文**

在浏览器里运行的电路仿真器。画好电路，就能看到电压和电流的变化；还可以放一块
**Arduino Uno、ESP32-C3 或 Raspberry Pi Pico**，运行你自己编译的程序。

### ▶ [打开仿真器](https://xvanturing.github.io/circuitjs-rs/?lang=zh)

不用安装，也不用注册账号。第一次打开要下载约 1 MB，网络慢时请多等一会儿。

![Raspberry Pi Pico 读取电位器，并显示到液晶屏上](docs/images/web-next-pico-zh.png)

## 先试试这几个

点开链接，电路就已经在运行了：

| 示例 | 怎么玩 |
|---|---|
| [按钮点灯](https://xvanturing.github.io/circuitjs-rs/?startCircuit=arduino-button-led.txt&lang=zh)（Arduino Uno） | 按住电路里的开关，六个 LED 全亮 |
| [串口回显](https://xvanturing.github.io/circuitjs-rs/?startCircuit=arduino-serial-echo.txt&lang=zh)（Arduino Uno） | 在右侧的**串口控制台**里输入文字，按回车 |
| [摇杆控制直流电机](https://xvanturing.github.io/circuitjs-rs/?startCircuit=arduino-joystick-motor.txt&lang=zh)（Arduino Uno） | 按住摇杆往上或往下推，电机就会转动 |
| [按钮与液晶屏](https://xvanturing.github.io/circuitjs-rs/?startCircuit=esp32-button-lcd.txt&lang=zh)（ESP32-C3） | 点按钮，液晶屏上的次数会增加 |
| [按钮、电位器与液晶屏](https://xvanturing.github.io/circuitjs-rs/?startCircuit=pico-button-lcd.txt&lang=zh)（Raspberry Pi Pico） | 液晶屏显示电位器的读数 |

**电路**菜单里还有三百多个例子，从分压电路到运放、滤波器、逻辑门和电源都有。

## 基本操作

- **运行和停止**：点顶部的绿色按钮。**复位**会从头开始。
- **添加元件**：点**元件面板**，搜索并选中元件，然后在电路里按住鼠标拖动来放置。
  只单击一下放不上去。
- **修改数值**：双击元件。
- **操作开关和按钮**：直接点击。
- **测量电压**：点右键，选**在此处添加探头**。
- **移动视图**：滚轮缩放；点**居中显示电路**可以回到完整画面。
- **分享电路**：点**文件 ▸ 导出为链接…**。链接里包含整个电路，也包括板子上的程序。

按 `?` 可以查看全部快捷键。界面语言在顶部切换。

## 运行你自己的程序

仿真器运行的是**编译好的**程序，所以要先在电脑上编译，再上传。

1. **安装 [`arduino-cli`](https://arduino.github.io/arduino-cli/latest/installation/)**
   和板子的支持包。以 Arduino Uno 为例：

   ```bash
   arduino-cli core install arduino:avr
   ```

2. **编译程序**。程序要放在同名的文件夹里，例如 `blink/blink.ino`：

   ```bash
   arduino-cli compile --fqbn arduino:avr:uno --output-dir blink/out blink
   ```

3. **打开一个带有这块板子的示例**，在**串口控制台**里点**上传**，选择 `blink/out`
   里的文件。

| 板子 | `--fqbn` | 要上传的文件 |
|---|---|---|
| Arduino Uno | `arduino:avr:uno` | `blink.ino.hex` |
| Arduino Nano | `arduino:avr:nano` | `blink.ino.hex` |
| ESP32-C3 DevKitM-1 | `esp32:esp32:esp32c3` | `blink.ino.bin` |
| ESP32-C3 Super Mini | `esp32:esp32:nologo_esp32c3_super_mini` | `blink.ino.bin` |
| Raspberry Pi Pico | `rp2040:rp2040:rpipico` | `blink.ino.uf2` |

ESP32 和 Pico 的支持包要指定下载来源：

```bash
arduino-cli core install esp32:esp32 \
  --additional-urls https://espressif.github.io/arduino-esp32/package_esp32_index.json
arduino-cli core install rp2040:rp2040 \
  --additional-urls https://github.com/earlephilhower/arduino-pico/releases/download/global/package_rp2040_index.json
```

ESP32 的支持包要下载约 1.7 GB，Pico 约 500 MB。下载慢的话，可以给 `arduino-cli`
设置代理，把地址换成你自己的：

```bash
arduino-cli config set network.proxy http://127.0.0.1:7890
```

上传只替换程序，不会改变接线，所以程序里用的引脚要和电路对得上。

## 有哪些元件

- **基础电子元件**：电阻、电容、电感、二极管、三极管、运放、逻辑门、555 定时器、
  变压器、电机、继电器等
- **内置示例画廊**：支持**网格（Grid）**与**列表（List）**双模式浏览 345+ 个内置电路（含 16 个 Arduino、ESP32-C3 与树莓派 Pico 硬件演示），实时渲染每个电路的预览缩略图
- **显示**：16×2 和 20×4 液晶屏、SSD1306 与 SH1107 OLED、TM1637、MAX7219 点阵与八位数码管、
  数码管、WS2812 灯带
- **传感器**：DHT22、DS18B20、HC-SR04、人体红外、MPU-6050、BMP280、BH1750、
  HX711、气体、光敏、土壤湿度
- **电机**：舵机、步进电机（配 A4988 或 ULN2003）、直流电机（配 L298N）
- **输入和计时**：矩阵键盘、旋转编码器、摇杆、红外遥控、DS1307 和 DS3231 时钟

## 常见问题

**程序跑得很慢？** 这是正常的：你的程序每运行一秒，仿真器都要把整个电路计算成千
上万次。把**仿真速度**往右调可以加快。

**液晶屏一直不亮？** 先等一会儿：液晶屏的库启动时会停顿约一秒（按程序里的时间算）。
如果还是不亮，检查程序里的地址和液晶屏设置里的是否一致（`0x27` 或 `0x3F`）。

**能直接粘贴 `.ino` 代码吗？** 还不能，要先按上面的步骤编译。

**哪些不支持？** Wi-Fi 和蓝牙，以及上表以外的板子，例如 ESP32-S3、经典款 ESP32 和
Arduino Mega。

## 在自己的电脑上运行

需要先装好 [Rust](https://rustup.rs/)、[wasm-pack](https://github.com/rustwasm/wasm-pack)
和 [Node.js](https://nodejs.org/)（20.19、22.12、24 或更新版本）。

```bash
# 示例电路来自原项目，两个文件夹要放在一起
git clone https://github.com/sharpie7/circuitjs1.git
git clone https://github.com/xVanTuring/circuitjs-rs.git
cd circuitjs-rs

rustup target add wasm32-unknown-unknown
wasm-pack build crates/circuit-wasm --target web --out-dir ../../web/pkg

cd web-next
npm install
npm run dev
```

然后打开 <http://localhost:5174>。

## 给开发者

circuitjs-rs 是 [CircuitJS1](https://github.com/pfalstad/circuitjs1) 的 Rust 移植版。
仿真部分是一个没有第三方依赖的 Rust 库，编译成 WebAssembly 后在浏览器里运行。

| 文档 | 内容 |
|---|---|
| [技术总览](docs/TECHNICAL.md)（英文） | 现状、测试、与原版的一致程度、各元件和板子的实现方式、源码结构 |
| [架构](ARCHITECTURE.md)（英文） | 代码为什么这样组织，怎样接入新的界面 |
| [Arduino](docs/ARDUINO.md)、[ESP32](docs/ESP32.md)、[Pico](docs/PICO.md) | 每块板子的内部实现 |
| [新增元件](docs/ADDING_ELEMENTS.md)、[测试规范](docs/TESTING.md) | 参与开发的说明 |

## 许可证

GNU 通用公共许可证第 2 版或更新版本（GPL-2.0-or-later），与原项目相同，见
[`COPYING.txt`](COPYING.txt)。CircuitJS1 版权归 Paul Falstad 和 Iain Sharp 所有。
