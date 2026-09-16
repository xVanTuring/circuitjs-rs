# 测试规范 — circuitjs-rs

从 `AGENTS.md` 拆出来的测试约定，写测试前查。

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
