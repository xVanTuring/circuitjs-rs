# 踩过的坑（不要再踩）— circuitjs-rs

从 `AGENTS.md` 拆出来的历史 bug 与教训。改相关代码前扫一眼对应主题。

- **改 `ElmKind` 继承关系（`parent`/`canonical`）后必须跑穷举测试**：`elm::tests::the_whole_hierarchy_is_well_formed` 和 `is_a_matches_the_java_class_hierarchy`。漏掉 `canonical`（把 `RailElm` 这类"别名"折叠到具体变体）曾让 `is_a(Rail, RailElm)` 为假，`set_ground_node` 的轨检测失效，**25 个示例电路**报 "Matrix error"。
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
- **尺寸手柄是元件的两个定义点 `(x, y)`/`(x2, y2)`，不是引脚。** 早先的手势按"离指针最近的引脚"来抓，再把 0 号以外的引脚一律映射到 `(x2, y2)`：抓晶体管的集电极、运放的输入端，都会把另一个端点直接拉到指针处，元件被扭歪、引脚落到网格外。对两端引脚的元件（电阻）这两者恰好重合，所以只测电阻发现不了。
- **`undump` 里整体替换 `base` 会丢掉 `new()` 设的标记。** `let mut e = X::new(..); e.base = Base::at_points(..)` 这种写法把 `no_diagonal` 一起覆盖掉了：变压器、继电器、自定义变压器新建时禁止斜放，从文件加载后就不禁止了。`tests/editing.rs` 同时检查新建和加载两条路径。
- **放置元件必须拖拽。** 原版（和移植）在 `mouseUp` 时用 `creation_failed()` 丢弃零尺寸元件（`x == x2 && y == y2`），导线还要求至少 32 单位。所以"点一下放一个"是不成立的，右键菜单的"在此处添加"必须自己给一个默认长度（`Session.addAt` 用 32 单位）。
- **右键菜单的删除/剪切/复制作用在"选中的元素 **加上** 鼠标下那个元素"上**（原版 `willDelete = ce.isSelected() || ce.isMouseElm()`）。核心为此加了 `Editor::select_element(sim, i, additive)`，前端把上下文元素并进选区再跑普通命令，不必给每个元素做一套专用命令。
- **`vite build` 只在构建时把 `web/pkg` 复制进 `dist/`。** 所以改完核心、只重建 `web/pkg` 就跑 `node web/scripts/smoke.mjs`（复用旧 `dist/`）测的仍是旧模块——必须走 `npm run smoke`（它会先 build）。这个坑真的骗过一次：读数"没变化"被当成"改动无害"。
- **smoke 脚本的失败路径要关掉浏览器和静态服务器。** 断言失败只是设个错误码，但 selector 超时是抛异常：早先的 `main().catch(fail)` 不清理，于是 node 进程因为还开着 server 和 chromium 永远不退出，CI 里表现为"卡死"而不是"失败"。
- **等异步载入要等"内容变了"，不能等 `count > 0`。** 点 Circuits 菜单载入电路是异步 fetch，旧文档仍然在屏上，"元素数 > 0"立刻成立；测试随后就在旧文档上跑，而新电路几毫秒后把它换掉。修法是先记下当前元素数，再等它变化。
- **web-next 的 `ready` 只表示后端就绪，启动电路是之后才异步载入的。** smoke 在 `ready` 后等 300 ms 就开始自己载入电路，启动电路晚到时会把它替换掉，于是后面的双击打不开编辑框，时好时坏。另一处是载入 `3way.txt` 后等"元素数 > 0"，上一个电路本来就有元素，坐标按旧电路算、点不中开关。现在调试接口有 `isStarted()`（启动电路载入完毕才为真），smoke 打开页面时等它；载入示例后等电路里真的出现要找的元件。**教训与"等内容变了"同源：等待条件必须只有目标状态能满足。**
- **图表出现时的第一帧宽度不一定是最终宽度。** web-next 的 smoke 在 `.dock .chart` 出现后立刻同步跑 1 秒仿真、断言环形缓冲写满；但第一帧画的时候画布宽度可能还是 414 px，下一帧布局到 1262 px，`setScopeLayout` 因宽度变化重建并清空缓冲，于是"波形连续"这条检查看到只有右边一小段波形。中间恰好插进一帧时就能通过，所以时好时坏，换回上一个提交的代码也一样失败。现在先等核心里示波器的宽度等于画布宽度再跑。**教训：等"出现"不等于等"布局稳定"；凡是依赖尺寸的状态，要等尺寸本身稳定。**
- **跨元件的事务不会一次到齐，`deliver` 这类接口必须自己记住"进行中"的状态。** I²C 一次传输在 100 kHz 下是 1440 个 CPU 周期，而一个时间步只跑 80 个：主设备把地址、每个数据字节、STOP 分散在几十个时间步里交出来，每次调用只有一条事件。`I2cBus::deliver` 一开始每次调用都从"没有人被寻址"起步，于是地址之后的字节全被丢弃——单元测试里一次投递整个事务，完全测不到；真实固件跑完、总线看着一切正常（`responds=true`、`ack=true`），屏幕就是空白。回归测试 `a_transaction_spread_over_several_timesteps_arrives_whole` 按真实的碎片节奏投递。**教训与 `LDD/STD` 那条同源：手写的整齐输入覆盖不到真实器件的时间结构，新外设一定要用真实固件打一遍。**
- **跨步持有的句柄不能是 `Vec` 下标。** `I2cBus::begin_step` 用 `retain` 清掉掉线的从设备，下标随之整体前移：删掉两块屏里的第一块，第二块手里的下标就指向了别人的收件箱。改成单调递增的 id（`I2cSeat`），回归测试 `a_seat_still_names_its_own_slave_after_a_neighbour_leaves`。
- **HD44780 的移位方向按"显示"命名，和窗口方向相反。** 数据手册的 S/C=1 那一栏说的是显示往哪边移：`scrollDisplayLeft()` 是 0x18（R/L 位是 0），显示左移等于窗口在 DDRAM 里右移。写数据时的 `S`（entry mode）同理——I/D=1 递增时显示左移，才会"看起来光标不动"。光标移动（S/C=0）则是 R/L 直接对应地址计数器的加减，两者别用同一个方向变量。
- **新元件的几何要在前端上目检一次，不能只看测试绿。** LCD 的引脚标签从端点向内画，玻璃从 `GLASS_X` 起，第一版 `GLASS_X = 24` 让 "VCC" 正压在第一个字符上——所有测试都是绿的，因为没有一条断言画面。同理，测试电路里把电源线从端点往**右**拉会横穿元件本体：端点在左边，线就该往左走。
- **`-nostartfiles` 的手写汇编 fixture 必须自己设栈指针。** 没有 crt0，复位后 SP 是 0，第一条 `rcall` 就把返回地址压在 0x00/0x01 上，正好砸掉 r0/r1。ATmega328P 写 `SPL/SPH = 0x08FF`。症状是固件行为诡异而 PC 看着还在正常代码里。
- **AVR 的 SBC/SBCI 结果为 0 时保持 Z 原值。** 仿真曾按本字节结果设置 Z，avr-gcc 的软件浮点乘法靠跨两个字节的 `subi`/`sbci`/`breq` 判断指数，于是浮点乘法、整数乘浮点、`sqrt` 全错。之前没有一个固件测试做浮点运算；是 `AccelStepper` 的加速比理论慢了一倍才发现的。同时发现 LSR/ROR/ASR/INC/DEC 会清掉 H。细节见 `docs/ARDUINO.md` §3。**教训：库测试要对时间下断言；怀疑运算错时，把中间结果按位打印出来和主机算的值比，再单步跟踪可疑的库函数。**
- **AVR 的 AND/OR/EOR 不改变进位标志 C。** 仿真里曾把它们的 C 清零（还把 V 设成奇偶位、清掉 H），而 avr-gcc 用 `adc r,r` → `eor r,r` → `adc r,r` 取一个字节的最高位，于是 `shiftOut` 发出的每一位都是 0。十几个真实固件测试没有一个走到这条路径，是新加的引脚跳变记录测试暴露的。细节与回归测试见 `docs/ARDUINO.md` §3。**教训：标志位逐条对照指令手册的 "I T H S V N Z C" 行写测试，不要凭印象；新的观测手段要配一个真实固件测试。**
- **Svelte 5 的 `bind:this` 在元素移除后把变量设成 `null`，不是 `undefined`。** web-next 的串口面板每帧自动滚动日志，判断写的是 `logEl !== undefined`；从带 Arduino 板的电路切到不带板的电路，面板被移除，之后每一帧都去读 `null.scrollHeight`，帧循环报错，整个页面显示"仿真核心崩溃"。原来的 smoke 切换电路后只画了一帧就结束，没有让真实的帧循环跑起来，所以没发现。现在 smoke 在切换后等待约一秒的真实帧再检查。**教训：带 `bind:this` 的变量一律按可空处理；测"元素被移除"要让帧循环真的跑几帧。**
- **跳变记录里"从电压得知的变化"不能随便挑一个时刻。** 做 A4988 时暴露了两处，74HC595 的代码里也有同样的隐患，只是它的测试恰好没触发：
  1. `OutputTraces` 把"从电压读出的变化"（例如电源接通）记在时间段**末尾**，而同一段里随后回放的跳变周期更早，发布出去的记录就乱了序——驱动器上电那一步的输出状态排到了最后，电机因此少走 1.5 步。电压是这一整步的解，改成记在"回放已经推进到的周期"（这一步还没有跳变时就是时间段开头）。
  2. 排在板子前面的元件读到的是**上一步**发布的记录。记录开头引脚还是输入状态（`pinMode` 之前）时，`LogicInputs` 用**本步**的电压去读，而本步电压已经是板子把引脚拉高之后的解，于是凭空多出一个上升沿——A4988 多走一步。改成用"记录开始的那一步"的电压（`read_with_step` 给出发布时的步号，`LogicInputs` 保留最近两步的读数）。
  回归测试 `a_change_seen_in_a_voltage_is_stamped_where_the_replay_had_got_to`、`a_late_trace_that_starts_released_reads_the_voltage_of_the_step_it_began_in`，元件层面由步进电机测试的四种元件顺序兜住。**教训：跨元件的记录，每个"没有周期戳"的值都要问一句它属于哪个时刻；测试除了排列元件顺序，还要断言"接收方与发送方的计数完全相等"，只看最终画面对不对会漏掉差一两步的错误。**
- **按钮开关（momentary）要在松手时弹起。** 原版在 `doSwitch` 里把它记进 `heldSwitchElm`，`onMouseUp` 再调 `mouseUp()` 翻回去；移植时漏了这一半，按钮点一下就一直闭合，要再点一次才断开。所有测试都是绿的，因为测试只直接调 `toggle_switch`，没有走"按下—松开"这一对手势；是做"串口显示到 LCD、按钮清屏"示例时才发现的。现在由 `Editor::press_switch` / `release_switch` 实现，wasm 的 `mouse_up` 不论指针移到哪里都会松开；核心、wasm 与两个前端的 smoke 各有一条检查。
- **把点阵合并成矩形时，线段不能跨字符格，宽度要按坐标算。** LCD 的 `dot_runs` 第一版让一行里的连续亮点跨过字符之间的间隙继续合并，宽度却按"亮点个数 × DOT"累加：前一个字符最右列与后一个字符最左列同时亮时，之后的每个点都左移一个间隙宽。"Hello, Arduino!" 里的 e/r/d/u/p/m 全部错位，而第一次目检用的 "Hi" 恰好没有这种相邻、测试也全绿。回归测试 `every_dot_is_drawn_where_its_glyph_puts_it` 把输出的矩形还原成点，和字模逐点比对。目检要用有代表性的内容。
