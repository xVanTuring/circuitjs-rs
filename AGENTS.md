# AGENTS.md — circuitjs-rs

## 这是什么

CircuitJS1（Paul Falstad / Iain Sharp 的电路仿真器）的 Rust 移植版。拆成三部分，目标是**一个仿真核心驱动任意多个界面**：

| 路径 | 内容 |
|---|---|
| `crates/circuit-core/` | 仿真、文件格式、视图与编辑模型。无平台依赖，可编译到原生和 `wasm32-unknown-unknown` |
| `crates/circuit-wasm/` | wasm-bindgen 绑定，把核心导出给 JavaScript |
| `web/` | **参考前端**（Vite + TypeScript + Canvas2D）：核心行为在这里被端到端验证，也是新前端的迁移蓝本 |
| `web-next/` | 新前端（Svelte 5 + Vite + TypeScript）：图表面板、测量面板、命令面板等 |
| `scripts/` | 两个前端共用的资产同步脚本（`sync-assets.mjs --root <前端目录>`） |

原 Java 项目在 **`../circuitjs1/`，是只读参考，不要修改它**（它有自己的 git 仓库）。

先读 `README.md`（构建、状态、与原版的保真取舍）和 `ARCHITECTURE.md`（为什么这样分层、接新界面需要做什么）。本文件只讲**做事时必须遵守的规矩和容易踩的坑**。

## 进行中的工作

Arduino Uno 仿真（AVR 核 + Uno 元件 + 串口控制台）在分支 `arduino-uno` 上，进度、下一步
和踩坑清单见 **`ARDUINO_HANDOFF.md`**（工作文档，这条线收尾后请删除该文件与本段）。
`crates/circuit-core/src/avr/`（一个外设一个文件）、`crates/circuit-core/src/elm/arduino.rs` 是它的代码。

## 常用命令

```bash
cargo test -p circuit-core            # 核心测试（含语料库回归，约 2 分钟）
cargo test -p circuit-wasm            # wasm 绑定的宿主端测试
cargo clippy --workspace --all-targets   # 必须 0 警告

# 语料库覆盖/健康报告：解析、运行、绘制全部 330 个示例电路，列尚未迁移的类型
cargo run --release -p circuit-core --example corpus_report

# wasm
wasm-pack build crates/circuit-wasm --target web --out-dir ../../web/pkg

# 网页端（参考前端）
cd web && npm install
npm run typecheck && npm run build
npm run dev                           # http://localhost:5173
node scripts/smoke.mjs                # 无头浏览器验收（Playwright）

# 新前端
cd web-next && npm install
npm run typecheck                     # svelte-check
npm run dev                           # http://localhost:5174
node scripts/smoke.mjs                # 同一套做法的行为验收
```

**两个前端共用 `web/pkg` 里的那一份 wasm 产物**（`web-next/vite.config.ts` 在 dev 时用中间件把 `/pkg/` 指过去，构建时复制）。改完 `crates/` 必须 `wasm-pack build` 一次，否则两个前端跑的还是旧核心。两个前端的 smoke 都必须绿：`web/` 的是契约，`web-next/` 的是新能力的验收。

参考项目不在默认位置时，用 `CIRCUITJS1_DIR=<路径>` 指定。

## Arduino 示例电路（`assets/arduino/`）

菜单里那三个 Arduino 例子（流水灯 / 按钮点灯 / 串口回显）是**本仓库自己的资产**，不在原版 330 个电路里：

```
assets/arduino/<name>.ino      草图（手写，唯一的事实来源）
assets/arduino/board.txt       它运行的电路板：Uno 元件（固件处留 "-"）+ 六个 LED + 一个按钮
assets/arduino/<name>.txt      生成物：board.txt 把固件塞进 Uno 那一行 —— 提交进仓库
```

**改了 `.ino` 或 `board.txt` 之后必须重新生成**（`--check` 只比对不写，用来发现过期）：

```bash
node scripts/build-arduino-examples.mjs            # 需要 arduino-cli
node scripts/build-arduino-examples.mjs --check
```

生成物**故意提交**（同 `tests/fixtures/*.hex`）：没有工具链的人也要能打开例子，两个前端是直接从 `public/circuits/` 里取这些文件的。新增一个例子要动三处：`EXAMPLES`（`scripts/sync-assets.mjs`，菜单名与复制名都在那儿）、`SKETCHES`（生成器）、以及 `web-next/src/lib/circuit-zh.ts` 里的中文名（漏了 web-next 的 smoke 会报"每一行电路名都必须含非 ASCII 字符"）。

`sync-assets.mjs` 现在把原版的 330 个电路和这三个例子一起复制进每个前端的 `public/`，并把 `+Arduino` 分组追加到生成的 `setuplist.txt` 末尾；原版检查缺失时例子照样复制，菜单里就只剩它们。

行为由 `crates/circuit-core/tests/arduino_examples.rs` 钉住（LED 依次点亮、按钮跟随、串口回显，外加"没有坏连接"），所以例子不是文档，是交付物的一部分。

## 硬性约束

1. **不要修改 `../circuitjs1/` 下的任何文件。** 它是规格说明书。
2. **不要重新编号 dump type。** 类型码是文件格式的一部分，新元件只能占用未使用的编号。
3. **不要改变节点分配顺序。** `make_node_list` 按 `elms` 顺序分配节点；换序会改变哪个节点成为参考点，从而改变仿真结果，破坏向后兼容。
4. **不要把 LU 分解换成第三方求解器。** `matrix.rs` 里的 Crout 分解、主元选取用 `>=`（并列时取**最后**一行）、零主元替换成 `1e-18`，这些细节决定非线性迭代是否收敛。
5. **不要在 `circuit-core` 里引入依赖。** 目前 `std` 之外没有依赖；`circuit-wasm` 只允许 `wasm-bindgen` + `js-sys`。不要用 `unsafe`。
6. **不要把"看起来奇怪"的行为当 bug 修掉。** 先查 Java 对应实现。网格对齐是半格向下偏置、接地符号的端点不是 node 0、`getrand` 有整数溢出行为——这些都是规格。
7. **新增文件必须带 GPL 头**（`// SPDX-License-Identifier: GPL-2.0-or-later` 加一行注明源自 CircuitJS1；`avr/` 与原版无对应关系，按 `elm/arduino.rs` 的写法注明规范来源即可）。许可必须是 GPL-2.0-or-later，因为这是派生作品。
8. **不要提交生成物**：`target/`、`web/pkg/`、`web/dist/`、`web/node_modules/`、`web/public/`（从原项目同步）、`web/screenshots/`。见根目录与 `web/.gitignore`。
9. **改了行为或设计，同步更新** `README.md` / `ARCHITECTURE.md`。
10. **`web/` 是参考前端，不要让它退化。** 现有的 Canvas2D 网页端就是核心的行为验证入口（验收命令是 `node scripts/smoke.mjs`），也是新前端的迁移蓝本：交互模型与画面按它对齐、搬迁，而不是在新 UI 里另起一套。因此：不要删它的功能、不要把它当临时 demo；核心（或 `circuit-wasm`）缺的能力要补在核心并让这个前端用上（`scopeAdvanceScale`、`setEditText` 就是这种补法）。
11. **`web-next/` 复用核心语义，不另起一套。** 命中测试、视图变换、选择、撤销、显示列表都在核心：新前端只做"回放显示列表 + 组织界面"，手势一律转成 `mouseDown`/`mouseDrag`/`mouseUp`/`wheel`/`key`。它需要的能力（频谱、游标、X-Y、测量读数、`selectElement`）都补在核心，两个前端共用；改核心接口时**两个前端的 smoke 都要跑**。
12. **`web-next/` 的多语言与示例电路中文名。** UI 框架支持 en/zh/fr/ru（`src/lib/i18n.ts` 的表 + `i18n.svelte.ts` 的响应式封装），菜单/面板标签一律以**英文原文作 i18n key**，渲染时经 `t()` 查表——存状态时不要先翻译。330 个示例电路的中文译名与一句话说明在 `src/lib/circuit-zh.ts`（按电路文件名键入，`en` 字段是菜单查找键）；只译了中文，其余语言回退英文。改 `setuplist.txt`（或同步脚本带进新电路）时，**必须**在 `circuit-zh.ts` 补对应条目：web-next 的 smoke 有一条"每一行电路名都必须含非 ASCII 字符"的断言会兜住漏项。同一英文标签被多个文件共用时（`Capacitor`、`I/V Curve` 等）译名必须统一——菜单按标签查译名，描述按文件区分。

## 核心设计（改代码前必须理解）

### 共享状态在 `Base`，求解器靠参数传入

元件不再访问全局单例 `CirSim sim`。每个元件内嵌一个 `Base`（`x/y/x2/y2/points/nodes/volts/current/bbox…`），通过 `base()` / `base_mut()` 暴露，`Elm` trait 的默认方法读它。求解器状态以 `&mut State` 显式传入 `stamp` / `do_step` / `calculate_current` / `step_finished` / `start_iteration` / `set_edit_value`。

`Simulator` 因此拆成 `elms: Vec<Box<dyn Elm>>` 和 `st: State` 两个字段——它们是分离借用（disjoint borrow），所以 `for e in &mut elms { e.stamp(st) }` 能直接编译，不需要 `Rc<RefCell>`。

### `instanceof` 用 kind 表 + `canonical`

`ElmKind` 每个 Java 类一个变体，`parent()` 记录父类链（从 Java 抄的），`is_a()` 沿链走。

**最容易踩的坑**：有些 Java 类既是具体类又是父类（`VoltageElm`、`RailElm`、`DiodeElm`、`MosfetElm`、`JfetElm` 等）。枚举里这类有**两个**变体：具体变体（`Voltage`）和 `*Elm` 别名（`VoltageElm`）。`canonical()` 把别名折叠到具体变体，这样穿过该类的继承链也能匹配：

```rust
is_a(ElmKind::Jfet, ElmKind::Mosfet)      // true：JfetElm extends MosfetElm
is_a(ElmKind::Rail, ElmKind::RailElm)     // true：别名等价
```

漏掉 `canonical` 曾让 `is_a(Rail, RailElm)` 为假，导致 `set_ground_node` 的轨检测失效，**25 个示例电路**报 "Matrix error"。

`ALL_KINDS` 是全部变体的列表，供穷举测试用；改继承关系后跑 `elm::tests::the_whole_hierarchy_is_well_formed` 和 `is_a_matches_the_java_class_hierarchy`。

### 元件不直接画图，写显示列表

元件的 `draw()` 把与分辨率无关的绘图指令追加到 `DisplayList`（`Vec<f64>` 操作码 + 字符串表），由界面回放。**好处**：新增一个界面不需要重写 130 个元件的图形，也不会出现"命中测试和画出来的东西不一致"。

核心唯一需要宿主提供的是**文字测量**（`TextMetrics` trait）：浏览器传 JS 回调，无头测试用近似值，以后 AppKit 传 `NSAttributedString.size()`。

### 缩放、平移、命中测试、撤销都在核心

`editor.rs` 里的 `View` 和 `Editor` 不是表现层，而是文档的纯函数。两个界面各自实现命中测试必然互相不一致，所以放在核心。

**注意**：命中测试用的是元件**上一次绘制时**算出的包围盒（原版就是这样），所以界面必须先渲染一帧，用户才能点中东西。没绘制过的元件回退到 `(x,y)-(x2,y2)` 跨度。

### 文件格式就是接口

`read_circuit` / `dump_circuit` 是 CircuitJS1 文本格式的唯一实现。因为格式完整，保存、载入、导出文本、导出链接（`?ctz=`）、撤销、重做、剪贴板、自动恢复都是同一条代码路径。

## 怎么加一个新元件（配方）

1. **读 Java 源**，确认 dump type、`getPostCount`、`getVoltageSourceCount`、`getInternalNodeCount`、`stamp`、`doStep`、`calculateCurrent`、`stepFinished`、`reset`、`connection`、`hasGroundConnection`、`getCurrentIntoNode`、`dump`/undump、`getEditInfo`、`draw`。
2. **在所属族文件里实现**（见下表），内嵌 `Base`，实现 `Elm` trait。
3. **接进 registry**：`create_ce` 加分支、`OWNED_TYPES` 加类型码、`kind_for_type` 加映射、`construct_element` 加类名（网页端的 Draw 菜单靠它列出元件）。
4. **如果新建族文件**，在 `registry.rs` 顶部的族分发链里加一行。
5. **决定它测不测东西**：元件要显示读数就实现 `Elm::measurement()`（面板的 header 行是 `rows[0]`；只报元件真正算出来的量——原版里从未赋值的字段不要报），数据记录类元件另外实现 `Elm::export_text()`。这一步不是可选的：`tests/measure.rs` 的 `MEASURING` / `NOT_MEASURING` 两张表必须与 `ALL_KINDS` 完全覆盖，新增一个 `ElmKind` 变体就会让 `every_kind_is_classified` 失败，直到在这里做出决定。

| 族文件 | 内容 |
|---|---|
| `elm/routing.rs` | 导线、地、标签节点、Text、Box |
| `elm/passive.rs` | 电阻、电容、极性电容、电感 |
| `elm/sources.rs` | 各类电压/电流源、时钟、噪声、Sweep、AM/FM、天线 |
| `elm/semiconductor.rs` | 二极管族、三极管、MOSFET |
| `elm/logic.rs` | 反相器、与/与非/或/非/异或门 |
| `elm/switches.rs` | 开关、逻辑输入输出 |
| `elm/measure.rs` | 探针、电流表、测试点、数据记录、停止触发、示波器元件 |
| `elm/analog.rs` | 运放、受控源、比较器/OTA/光耦/达林顿、复合元件（子电路） |
| `elm/digital.rs` | `ChipElm` 及全部数字芯片、自定义逻辑 |
| `elm/magnetics.rs` | 电位器、变压器族、传输线、继电器、直流电机、保险丝、火花隙、忆阻器、晶振 |
| `elm/discrete.rs` | JFET、晶闸管族、电子管、变容管、隧道二极管、热敏/光敏电阻、灯、音频 |

### 族分发契约（重要）

`registry::create_ce` 按 `analog → digital → magnetics → discrete → 基础 match` 的顺序调用各族。**族模块只有在确认类型码属于自己之后才能从 `toks` 里取 token**；不属于自己就返回 `None` 且不能消费任何 token，否则后面所有行的解析都会错位。

## 测试规范

**这是本项目的重点。** 测试要用手算的期望值，不能"跑一遍看输出什么就记什么"——后者只能锁住当前行为，锁不住正确性。

```rust
// 正确：期望值来自电路理论，注释写清出处
// 两个 1kΩ 串联接 10V，中点 = 10 × 1k/(1k+1k) = 5V
assert_close(c.v(48, 32), 5.0, 1e-4, "divider midpoint");
```

- **用共享 harness**：`crates/circuit-core/tests/harness/mod.rs`。有 `Circuit::new(body)`、`c.v(x,y)`、`c.current(i)`、`c.run_until(t)`、`c.assert_clean()`、`assert_close/assert_between`、`max_kcl_residual()`、`bundled_circuits()`。要在多个测试文件里复用的辅助函数加进 harness，不要复制。
- **组合测试**（`tests/composition.rs`）：2–6 个元件的小电路，先手算再断言。
- **不变式测试**（`tests/invariants.rs`）：对全部电路都该成立的命题——无 NaN、基尔霍夫电流定律、dump 往返是不动点、确定性（同电路两次运行逐位相同）、电阻整体缩放不改变电压、线性电路叠加原理、LC 能量守恒。
- **每元件往返测试**：dump → 解析 → dump 必须是固定点；`kind()` 和 `dump_type()` 都要保持不变。
- **语料库回归**：改完跑 `cargo run --release -p circuit-core --example corpus_report`，应为 0 个未识别类型、0 个报错。`tests/completeness.rs` 和 `tests/fidelity.rs` 也覆盖这些。
- **网页端**：`node scripts/smoke.mjs` 用真实 wasm 在真实浏览器里断言行为（节点电压、深链接往返、示波器缓冲区有真实波形），不是看截图。另有两条断言："视图变化后电路区域的像素必须跟着变"（画布被裁死时，所有只看一帧的检查——包括"画布不是空白"——都会通过）和"信号远小于量程时示波器曲线要填满面板"（自动量程只增不减时它是一条直线）。

## 踩过的坑（不要再踩）

- **单端点元件不能读 `volts[1]`。** `Rail`/`Clock`/`Antenna`/`AudioInput` 只有 1 个端点，`volts` 长度是 1。Java 靠虚方法覆写 `getVoltageDiff()` 返回 `volts[0]`，Rust 里 struct 字段不能虚分派，必须显式覆写。漏掉曾让 **141 个电路**在网页端直接 panic（wasm 里 panic 之后实例永久失效，只能重建）。
- **`l` 行的电感和电流两个字段都是必需的。** Java 会连读两个 token，少一个整行按非法跳过。
- **电压源的尾部字段要逐个 token 读。** `v 112 368 112 48 0 0 40.0 10.0 0.0` 这种短格式很常见；用 `if let (Some(a), Some(b), …)` 一次性读会在短格式下把整组默认值留下（曾导致 `voltdivide.txt` 显示 2.5/3.75/1.25 V，应为 5/7.5/2.5 V）。
- **子类的 `dump()` 必须用 `self.dump_type()`。** 如果委托给内嵌元件的 `dump()`，就会写出内嵌元件的类型码（曾让 VCVS/CCVS/CCCS 都 dump 成 213、施密特 dump 成 183、双刀模拟开关 dump 成 159）。
- **`InductorElm` 的 `current` 要写回 `base.current`**，否则保存后重新载入电流归零（曾影响 32 个电路）。
- **接地符号的端点不是 node 0。** node 0 是分析器分配的隐含参考点，地符号的端点由 0V 电压源连到它——两个不同的节点。
- **网格对齐是半格向下偏置**：`(x + size/2 - 1) & ~(size-1)`。16 格时第一个进位到 16 的是 9 而不是 8。
- **判断"这一行是不是元件行"**要排除 `$ o h ! % ? B 34 32 38 .` 这些结构行。参考 `examples/corpus_report.rs`。
- **wasm 的 `option()` 名用 `State` 的字段名**（`speed_bar`、`white_background`、`grid_size`…），`optionNames()` 返回 JSON 数组。
- **示波器的时基不能为 0**，否则采样条件恒真，环形缓冲每个时间步都推进。
- **复位必须同时把采样时钟挪回新时间**。原版有两个 `resetGraph`：`full=true`（Reset 按钮和 `ScopeElm.reset` 用）在清空波形的同时执行 `lastUpdateTime = t`；移植里 `Scope::reset_graph()` 只对应非 full 的那半，漏了 re-base——`reset_action` 把 `t` 归零后 `t - last_update_time` 恒负，环形指针停在 0，点完复位底部示波器就再也不滚动。对应方法是 `Scope::reset_graph_full(t)`。
- **前端画布上的画布状态同样会"泄漏"成长期故障，而且症状极具误导性。** `scopes.ts` 的 `drawAnnotations()` 少了一个 `ctx.restore()`，而它的 `save()` 位于 `drawScope()` 的 `clip()` 里面：示波器条的裁剪区从此常驻，之后每一帧（清屏、导线、元件、文字）都被裁掉，画布停在条出现的那一帧而仿真照常跑。表现是"电流完全不动、开关拨了没反应、整个电路点不中拖不动"——画面停在旧视图，命中测试却用当前视图，所以点击全部落空；只有带 `o` 行的电路会画条、才会触发。教训：`save()`/`clip()` 必须与 `restore()` 成对，"帧内容不再变化"是 BUG，不是环境噪声。
- **别用会重置画布的动作去测这类 bug。** `canvas.width = …`（`resize()` 里那一行）会清掉整个上下文状态，顺带把泄漏的裁剪区也清掉，所以任何会触发 `resize()` 的检查都会"修好"它而误报通过；断言要等在示波器条稳定之后，并且只采样条以外的电路区域（条在被裁掉的情况下仍会重画自己）。
- **读画布像素要在应用自己的帧里读。** 在 `draw()` 末尾用 `this.ctx.getImageData` 记录，看到的是同一帧的真实内容；在帧外用 `getImageData`/截图会受合成时机影响，容易得出"环境问题"的错误结论。整屏填洋红再读回是最快的裁剪探针（`getImageData` 不受裁剪影响，因此"填了却读不到"就等于被裁掉了）。
- **隔几个像素采一次的采样，会整条漏掉 1px 的细线。** `smoke.mjs` 的 `pixelSample` 默认按 stride 3 扫点：1px 网格线若恰好全部落在 `x ≡ 2 (mod 3)` 的列上（平移相位 + 间距都是 3 的倍数时就会这样），一条都采不到，"画了网格"会被判成"画布纯色"。断言细线/细笔画时用 stride 1（`pixelSample(1)`），或先确认线的相位与采样格点不对齐。
- **调试钩子 `__sim.setOption` 直连 wasm，绕过 `Session.setOption` 的 `optionsVersion` 递增。** 用它在页内切选项，核心立即生效、前端派生态（如 `whiteBackground`）却留在旧值——截图会呈现"核心换了配色、背景没换"的分裂画面。写验收/探针脚本要走 UI（Options 菜单）或 `session.setOption`。
- **自动化浏览器能复现真 bug，别急着把不顺眼的观察归类成"环境噪音"。** 这次"画布不重绘"在 headless chromium、真实 Chrome、WebKit 上都能复现，是真 bug；正确反应是立刻去查上下文状态，而不是换环境继续试。
- **示波器的自动量程要每帧推进，否则小信号只剩一条直线。** 原版在 `Scope.draw` 里每画一帧就把每个单位的 `scale` 减半、再按 2 的幂翻倍到刚好盖住窗口峰值（`calcPlotScale` + `draw()` 末尾的 `reduceRange` 循环）；移植里这一步是核心的 `Scope::advance_auto_scale()`，前端画条时必须每帧调 `scopeAdvanceScale(i)`，且要在读 `scopeInfo` **之前**。漏掉它就只会"只增不减"：信号比文件里的 scale 小、或者信号衰减之后，曲线就贴在面板中线（原版靠这个衰减自动跟随）。`o` 行里的 scale 写的就是当前自动量程，所以保存时会带上它——原版也如此。
- **示波器的采样间隔是 `max_time_step`，不是 `timeStep()`。** 环形缓冲按 `max_time_step * speed` 推进（`Simulator::scopes_time_step`），而 `timeStep()` 是自适应步长，两者能差一个量级。`web-next` 的图表一开始用了后者，于是时间轴、网格和游标读数全都落在错的量级上。新接口 `scopeSampleInterval(i)` 就是为此存在的：优先用它。
- **读示波器数据必须遵守帧序：`setScopeLayout` → `setScopeSpeed` → `scopeAdvanceScale` → 读。** `setScopeLayout` 在宽度变化时会重建并清空环形缓冲，`scopeAdvanceScale` 决定这一帧的比例尺；顺序错了就会用到上一帧的量程或过期数据。另外 `scopePlotData` 只给最近的 `min(rect.width, 点数)` 列，不是整个环。
- **放置元件必须拖拽。** 原版（和移植）在 `mouseUp` 时用 `creation_failed()` 丢弃零尺寸元件（`x == x2 && y == y2`），导线还要求至少 32 单位。所以"点一下放一个"是不成立的，右键菜单的"在此处添加"必须自己给一个默认长度（`Session.addAt` 用 32 单位）。
- **右键菜单的删除/剪切/复制作用在"选中的元素 **加上** 鼠标下那个元素"上**（原版 `willDelete = ce.isSelected() || ce.isMouseElm()`）。核心为此加了 `Editor::select_element(sim, i, additive)`，前端把上下文元素并进选区再跑普通命令，不必给每个元素做一套专用命令。
- **`vite build` 只在构建时把 `web/pkg` 复制进 `dist/`。** 所以改完核心、只重建 `web/pkg` 就跑 `node web/scripts/smoke.mjs`（复用旧 `dist/`）测的仍是旧模块——必须走 `npm run smoke`（它会先 build）。这个坑真的骗过一次：读数"没变化"被当成"改动无害"。
- **smoke 脚本的失败路径要关掉浏览器和静态服务器。** 断言失败只是设个错误码，但 selector 超时是抛异常：早先的 `main().catch(fail)` 不清理，于是 node 进程因为还开着 server 和 chromium 永远不退出，CI 里表现为"卡死"而不是"失败"。
- **等异步载入要等"内容变了"，不能等 `count > 0`。** 点 Circuits 菜单载入电路是异步 fetch，旧文档仍然在屏上，"元素数 > 0"立刻成立；测试随后就在旧文档上跑，而新电路几毫秒后把它换掉。修法是先记下当前元素数，再等它变化。

## 与 Java 的已知偏离

都有意为之，且在代码处注明。摘要：

- **可复现性**：RNG 固定种子（实现与 `java.util.Random` 逐位一致的 LCG，含 `getrand` 的整数溢出行为）；`HashMap` 换成有序结构。
- **仿真循环不读墙上时钟**：帧率调度移到调用方，结果与宿主计时无关；探针用仿真时间而非 `System.currentTimeMillis()`。
- **音频元件**保留信号通路（采样缓冲、交给 Web Audio 的整数流）但不接触声卡。
- **子电路内部节点**按插入顺序编号（原版按 `HashMap` 迭代顺序，不可复现）。
- **SPICE 风格的 CCVS/CCCS 不起作用**：原版靠 `setParentList` 让被控源找到自己的检测电源，这个钩子在 Rust 里因借用冲突无法照搬。无示例电路使用，代码里有 `TODO`。
- **示波器条只在有 scope 时占位**（原版恒留 20~25% 的 `circuitArea`），所以条出现/消失时会重新 `zoomToFit()`，把电路重新框进条以外的区域；否则条会盖住电路下半部分，落在条里的点击按原版属于 scope。
- **环里"从未写过"的槽位存 NaN 而不是 0.0**（原版的 0.0 填充与真 0V 不可区分）：换时基仍按原版丢弃历史（`ScopePlot.reset` 的 `oldSpc = 0; // throw away old data`——曾试过把旧环再聚合到新时基，但折叠是破坏性的：暂停后 4→1024 再折回，剩下的几根满量程包络柱会被逐格复制铺满面板，画成实心砖），清空后的面板因此必须画空白而不是假 0V 平线。两个前端在非有限值处断开波形；`stats`/自动量程对全空窗口返回 null（原版返回 0）；FFT 输入与频率基线把空槽计为 0（与原版填充一致）；首次采样会初始化 NaN 列（对 NaN 的比较恒为 false，不初始化就会丢掉指针前进前的第一个区间）。

## 未完成

macOS 界面未实现（核心侧接口齐备，见 `ARCHITECTURE.md` 最后一节）；示波器的 FFT 频谱与 X-Y 模式：核心与 wasm 已经给出绘制所需的数据（`Scope::spectrum`、`Scope::xy_points`、`Scope::grid_geometry`、`Scope::pick_plot`，对应 wasm 的 `scopeSpectrum`/`scopeXyInfo`/`scopeXyData`/`scopeGridInfo`/`scopePickPlot` 与 `setScopeDisplay`），但 `web/` 前端仍只读标志位、没有绘制路径；示波器排列命令未接；编辑对话框的 textarea 行只读（wasm 接口只传数字，缺 `setEditText`）；`?editable=false` 不挡拖动。

测量面板（`Elm::measurement` / `Elm::export_text`，wasm 的 `measurementInfo` / `dataRecorderText`）已经实现，覆盖探针、测试点、电流表、数据记录仪、停止触发和逻辑输入/输出，`web-next/` 的探头面板在用；`web/` 还没接。**`ScopeElm` 故意没有实现 `measurement()`**：它的统计（`Scope::stats`）要 `max_time_step`，而不带 `State` 的元件拿不到这个数，硬凑一个量程反而会给出与示波器面板不一致的数字。

`ProbeElm` 的峰值/均方根统计与原版有一处不一致，未改动（怕动既有行为）：原版 `stepFinished` 的"电压上升"分支会顺手把 `decreasingV` 置 `false`，移植里漏了这一步（`TestPointElm` 有）。对恒定输入，探针因此会算出 `rms_v`（原版停在 0），`last_max_v` 两边都是 0。要改的话得同时核对 `fidelity.rs` 里钉住的探针读数。
