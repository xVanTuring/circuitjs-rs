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

先读 `docs/TECHNICAL.md`（构建、状态、与原版的保真取舍；`README.md` 是写给新手用户的上手说明）和 `ARCHITECTURE.md`（为什么这样分层、接新界面需要做什么）。本文件只讲**做事时必须遵守的规矩和容易踩的坑**。

## 进行中的工作
参见 `WIP.md`


## 编码规范
- 使用标准的rust规范开发，符合rust风格
- 尽量编写测试代码，包括单元测试，继承测试
- 优先编写测试代码，以TDD方案，即测试驱动开发，保证代码实现的正确性，而非实现代码后再编写测试

## 常用命令

```bash
cargo test -p circuit-core            # 核心测试（含语料库回归，约 2 分钟）
cargo test -p circuit-wasm            # wasm 绑定的宿主端测试
cargo clippy --workspace --all-targets   # 必须 0 警告
cargo fmt --all                          # 每个功能完成后、提交前都要跑（仓库保持 rustfmt 格式）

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

## 硬性约束

1. **不要修改 `../circuitjs1/` 下的任何文件。** 它是规格说明书。
2. **不要重新编号 dump type。** 类型码是文件格式的一部分，新元件只能占用未使用的编号。
3. **不要改变节点分配顺序。** `make_node_list` 按 `elms` 顺序分配节点；换序会改变哪个节点成为参考点，从而改变仿真结果，破坏向后兼容。
4. **不要把 LU 分解换成第三方求解器。** `matrix.rs` 里的 Crout 分解、主元选取用 `>=`（并列时取**最后**一行）、零主元替换成 `1e-18`，这些细节决定非线性迭代是否收敛。
5. **不要在 `circuit-core` 里引入依赖。** 目前 `std` 之外没有依赖；`circuit-wasm` 只允许 `wasm-bindgen` + `js-sys`。不要用 `unsafe`。
6. **不要把"看起来奇怪"的行为当 bug 修掉。** 先查 Java 对应实现。网格对齐是半格向下偏置、接地符号的端点不是 node 0、`getrand` 有整数溢出行为——这些都是规格。
7. **新增文件必须带 GPL 头**（`// SPDX-License-Identifier: GPL-2.0-or-later` 加一行注明源自 CircuitJS1；`avr/` 与原版无对应关系，按 `elm/arduino.rs` 的写法注明规范来源即可）。许可必须是 GPL-2.0-or-later，因为这是派生作品。
8. **不要提交生成物**：`target/`、`web/pkg/`、`web/dist/`、`web/node_modules/`、`web/public/`（从原项目同步）、`web/screenshots/`。见根目录与 `web/.gitignore`。
9. **改了行为或设计，同步更新** `docs/TECHNICAL.md` / `ARCHITECTURE.md`；用户能看到的变化（新板子、新元件、操作方式）再更新 `README.md` 和中文版 `README.zh-CN.md`（两份内容保持一致），那里只写新手看得懂的内容。
10. **`web/` 是参考前端，不要让它退化。** 现有的 Canvas2D 网页端就是核心的行为验证入口（验收命令是 `node scripts/smoke.mjs`），也是新前端的迁移蓝本：交互模型与画面按它对齐、搬迁，而不是在新 UI 里另起一套。因此：不要删它的功能、不要把它当临时 demo；核心（或 `circuit-wasm`）缺的能力要补在核心并让这个前端用上（`scopeAdvanceScale`、`setEditText` 就是这种补法）。
11. **`web-next/` 复用核心语义，不另起一套。** 命中测试、视图变换、选择、撤销、显示列表都在核心：新前端只做"回放显示列表 + 组织界面"，手势一律转成 `mouseDown`/`mouseDrag`/`mouseUp`/`wheel`/`key`。它需要的能力（频谱、游标、X-Y、测量读数、`selectElement`）都补在核心，两个前端共用；改核心接口时**两个前端的 smoke 都要跑**。
12. **`web-next/` 的多语言与示例电路中文名。** UI 框架支持 en/zh/fr/ru（`src/lib/i18n.ts` 的表 + `i18n.svelte.ts` 的响应式封装），菜单/面板标签一律以**英文原文作 i18n key**，渲染时经 `t()` 查表——存状态时不要先翻译。330 个示例电路的中文译名与一句话说明在 `src/lib/circuit-zh.ts`（按电路文件名键入，`en` 字段是菜单查找键）；只译了中文，其余语言回退英文。改 `setuplist.txt`（或同步脚本带进新电路）时，**必须**在 `circuit-zh.ts` 补对应条目：web-next 的 smoke 有一条"每一行电路名都必须含非 ASCII 字符"的断言会兜住漏项。同一英文标签被多个文件共用时（`Capacitor`、`I/V Curve` 等）译名必须统一——菜单按标签查译名，描述按文件区分。

## 延伸文档（按需查阅，不必每次都读）

本文件只保留必须遵守的规矩和最常用的命令；下面这些挪进了单独的文件：

- **新增/修改元件的完整流程**（配方、族文件归属、registry 接入、族分发契约）→ `docs/ADDING_ELEMENTS.md`
- **测试规范**（共享 harness、组合/不变式测试、语料库回归、网页端 smoke 的断言方式）→ `docs/TESTING.md`
- **踩过的坑**（历史 bug 与教训，改相关代码前扫一眼对应主题）→ `docs/PITFALLS.md`
- **与 Java 版本的已知行为偏离**（RNG、墙上时钟、示波器细节等的实现向清单）→ `docs/DEVIATIONS.md`
- **Arduino 仿真**（AVR 核、Uno 元件、I²C 总线与显示模块的现状、偏离、踩坑，加外设/加 I²C 器件的配方与候选方向）→ `docs/ARDUINO.md`
- **`assets/arduino/` 示例电路怎么维护**（生成、`--check`、新增一个例子要改哪几处）→ `docs/ARDUINO_EXAMPLES.md`
- **核心为什么这样分层**（`Base`/`State` 分离、kind 表、显示列表、view/editor、文件格式即接口）→ `ARCHITECTURE.md`，这里不重复

## 未完成

macOS 界面未实现（核心侧接口齐备，见 `ARCHITECTURE.md` 最后一节）；示波器的 FFT 频谱与 X-Y 模式：核心与 wasm 已经给出绘制所需的数据（`Scope::spectrum`、`Scope::xy_points`、`Scope::grid_geometry`、`Scope::pick_plot`，对应 wasm 的 `scopeSpectrum`/`scopeXyInfo`/`scopeXyData`/`scopeGridInfo`/`scopePickPlot` 与 `setScopeDisplay`），但 `web/` 前端仍只读标志位、没有绘制路径；示波器排列命令未接；编辑对话框的 textarea 行只读（wasm 接口只传数字，缺 `setEditText`）；`?editable=false` 不挡拖动。

测量面板（`Elm::measurement` / `Elm::export_text`，wasm 的 `measurementInfo` / `dataRecorderText`）已经实现，覆盖探针、测试点、电流表、数据记录仪、停止触发和逻辑输入/输出，`web-next/` 的探头面板在用；`web/` 还没接。**`ScopeElm` 故意没有实现 `measurement()`**：它的统计（`Scope::stats`）要 `max_time_step`，而不带 `State` 的元件拿不到这个数，硬凑一个量程反而会给出与示波器面板不一致的数字。

`ProbeElm` 的峰值/均方根统计与原版有一处不一致，未改动（怕动既有行为）：原版 `stepFinished` 的"电压上升"分支会顺手把 `decreasingV` 置 `false`，移植里漏了这一步（`TestPointElm` 有）。对恒定输入，探针因此会算出 `rms_v`（原版停在 0），`last_max_v` 两边都是 0。要改的话得同时核对 `fidelity.rs` 里钉住的探针读数。
