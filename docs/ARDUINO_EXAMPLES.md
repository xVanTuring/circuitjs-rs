# Arduino 示例电路资产 — circuitjs-rs

从 `AGENTS.md` 拆出来的 `assets/arduino/` 维护流程，改示例草图/电路板或新增示例时查。

菜单里那四个 Arduino 例子（流水灯 / 按钮点灯 / 串口回显 / I2C 液晶屏）是**本仓库自己的资产**，不在原版 330 个电路里：

```
assets/arduino/<name>.ino      草图（手写，唯一的事实来源）
assets/arduino/board.txt       它运行的电路板：Uno 元件（固件处留 "-"）+ 六个 LED + 一个按钮
assets/arduino/board-lcd.txt   LCD 例子自己的电路板：Uno + A4/A5 上的 LCD1602 I2C + 5 V 电源
assets/arduino/<name>.txt      生成物：board.txt 把固件塞进 Uno 那一行 —— 提交进仓库
```

**改了 `.ino` 或 `board.txt` 之后必须重新生成**（`--check` 只比对不写，用来发现过期）：

```bash
arduino-cli lib install "LiquidCrystal_I2C@2.0.0"  # lcd-hello 需要，只装一次
node scripts/build-arduino-examples.mjs            # 需要 arduino-cli
node scripts/build-arduino-examples.mjs --check
```

生成物**故意提交**（同 `tests/fixtures/*.hex`）：没有工具链的人也要能打开例子，两个前端是直接从 `public/circuits/` 里取这些文件的。新增一个例子要动三处：`EXAMPLES`（`scripts/sync-assets.mjs`，菜单名与复制名都在那儿）、`SKETCHES`（生成器；不用 `board.txt` 的话再在 `BOARDS` 里写上它的电路板）、以及 `web-next/src/lib/circuit-zh.ts` 里的中文名（漏了 web-next 的 smoke 会报"每一行电路名都必须含非 ASCII 字符"）。

`sync-assets.mjs` 现在把原版的 330 个电路和这四个例子一起复制进每个前端的 `public/`，并把 `+Arduino` 分组追加到生成的 `setuplist.txt` 末尾；原版检查缺失时例子照样复制，菜单里就只剩它们。

行为由 `crates/circuit-core/tests/arduino_examples.rs` 钉住（LED 依次点亮、按钮跟随、串口回显、LCD 问候并数秒，外加"没有坏连接"），所以例子不是文档，是交付物的一部分。

**每步周期数**：`board.txt` 是每步 8000 周期；`board-lcd.txt` 是 65536，因为 `LiquidCrystal_I2C` 的 `init()` 先等 1.05 秒——按 8000 算要 2100 步黑屏。浏览器里实测 65536 时约每秒 130 步，固件跑到真机速度的一半左右，上电约 2 秒后出字。它在 debug 下测试也更慢（固件 1 秒约要 13 秒），所以 LCD 例子的测试只设两个检查点。
