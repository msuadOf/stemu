# 架构 (Architecture)

本文描述当前项目的分层、宿主和数据边界。具体契约以代码及对应 ADR 为准；交易规则的实现范围和简化见 [trading-rules.md](trading-rules.md)，完成情况见 [work-status.md](work-status.md)。工程约束见 [principles.md](principles.md)。

## 分层与依赖方向

```text
React UI / Redux
       ↓ EngineHost
浏览器 Worker  |  远程 server  |  Tauri actor
       ↓                  ↓               ↓
   WASM 绑定              │               │
       └───────────→ Rust engine ←────────┘
                          ↓
                        LibOS
```

`packages/engine` 负责规则、市场模拟、撮合、账户和组合计算，不依赖 UI、网络或持久化。engine 决定模拟节奏、交易日界和处理顺序。宿主按引擎的唤醒计划等待，负责传输和存储，把用户动作交给 engine，并向 UI 发布结果。核心状态与规则可独立于渲染层测试；同一 engine 可由浏览器、server、desktop 和测试分别运行。引擎内部的 runtime 使用线程和消息通道，并不意味着它负责外部 I/O。语言与部署决策见 [ADR-0002](decisions/0002-engine-rust-wasm.md)、[ADR-0005](decisions/0005-unified-engine-three-deployments.md)。

依赖由外向内：UI 通过应用接口访问宿主；宿主和绑定依赖 engine；engine 不依赖任何 app。各 app 不互相导入，desktop 复用 web 构建产物。存储与网络属于宿主边界，不能由 UI 散落地直接访问。

## 宿主与通信

| 宿主 | engine 位置 | 传输 | 持久化 |
|------|-------------|------|--------|
| 浏览器本地局 | Web Worker 中的 Rust/WASM | `postMessage` | IndexedDB 日终快速槽及 JSON 导入/导出 |
| 远程局 | server 的 Rust actor | REST 和 WebSocket | server 的 SQLite 数据库 |
| 桌面本地局 | Tauri 的 Rust actor | Tauri IPC | 本机 SQLite 日终快速槽及 JSON 导入/导出 |

Web UI 和 desktop 可在启动时选择本地或远程宿主；静态 WebUI 服务不运行浏览器本地局。部署入口和构建目标见 [ADR-0027](decisions/0027-runtime-deployment-and-build-targets.md)，原生数据库与浏览器存储方向见 [ADR-0033](decisions/0033-day-end-database-and-browser-storage.md)。

React 应用通过 `EngineHost` 提交命令，消费统一的 `HostUpdate`：初始化、读档和显式刷新交付 `baseline`，后续 `delta` 声明连续的 seq 覆盖区间。`baseline` 包含权威 `civilDate`；缺失或无效时显式报错。宿主差异通过 `HostCapabilities` 暴露。命令入队确认不等于委托已被接受或成交；详细协议见 [ADR-0010](decisions/0010-unified-host-protocol-and-local-refresh.md)。

## 运行时与状态

Server、Desktop 与浏览器产品只使用 [ADR-0043](decisions/0043-std-thread-ownership-runtime.md) 的所有权转移 World：NPC 分组和各股票交易部处理决策与撮合，协调者收敛并提交 tick。Native 启动拒绝旧配置 `ENGINE_STEP_RUNTIME=0`；旧管线仅用于具名验证入口或专用 engine 单测进程。浏览器宿主校验 World ABI、等待设置和线程门面后才建立会话，底座未就绪立即报错，不回退串行。路径存在不代表完整验收已经通过。

`packages/libos` 提供分配器选型、线程创建与回收、单调时钟、阻塞等待、worker 死亡通知及有界后台析构，不依赖 engine 或产品宿主。Native 使用 OS 线程，Browser 使用 `packages/libos/browser` 内的共享内存、R+C 池和 supervisor。Web 提供池宽度与 adapter，生产任务通过 `env.pal_submit` 提交。共享槽布局仍用于 bootstrap 和诊断，旧槽位 Worker 仅由兼容协议创建。engine 决定交易相位、正常日结、可重试 Abort 和永久停止等业务顺序，不检测宿主。共享会话 authority 统一业务错误语义与运行时转移；各宿主负责 UI、传输、实际存储与底座错误上下文，例如 Axum HTTP/WS、Browser postMessage 装配和 IndexedDB。底座返回的 Worker death 不是可重抛的 Rust panic payload，不能伪造；保留清理次错不覆盖主错。

LibOS 收件合同：协调者通过 `CoordinatorReceiver::recv_deadline` 使用相位预算；worker 正常空闲没有自退出时限，消息与普通断连按 FIFO 交付缓冲。永久停止优先于业务交付，必须同时发送唤醒哨兵；正常 `Drain → Shutdown → Final` 与可重试 tick Abort 不置永久停止标记。时钟逆序差值饱和为零，严格顺序检查用 `checked_duration_since`。相同合同不等于同一 OS 原语、时钟原点或诊断精度。两个宿主的 `deferred_drop` 在正常和拥塞时共用同一有界队列策略，满队列只允许显式内联。Native owner 随进程存活。Browser owner 随共享 Memory 存活，只有 owner 线程可以提交。同一 Memory 内更换会话时保留 owner。最终关闭时先停止提交、排空并 join，再由 supervisor 验证池退出。WASM 的 join 等待任务实例释放回执，执行任务的 Worker 仍可复用。启动和死亡诊断因底座而不同；性能需按同底座对照独立验证。

新局和读档都由浏览器加载同一个 WASM 文件。Pages 在跨源隔离就绪后、显示启动选择页时用 `WebAssembly.compileStreaming` 边下载边编译，并把 Module 共享给 Worker。其他 Web 构建由 Worker 加载。启动页显示当前步骤、耗时和历史记录，在浏览器 Console 中搜索 `[游戏启动]` 可查看下载、实例化、线程配置和读档明细。重复或缺失的进度通知不影响启动。Web 客户端不读取构建清单，也不计算 WASM 或存档的摘要。构建工具的复用收据留在仓库的 `.tmp/`。

WASM 实时订阅通过 TickBatch 逐批交付分时，日结时用 CivilSettlement 交付事件和刷新快照。它沿用 CivilUpdate 的 tick 和 seq 屏障，refresh.intraday 为空。引擎先交接存档候选，再释放已交付的分时。完整 CivilUpdate 仍按原协议携带历史。Web 复用当日已归一化的批次，只在重发时比较内容，日结后断开旧批次引用。

浏览器归档 Worker 从同一份不可变 SaveSlot 取得 setup、seed，由 Rust 在序列化正文与历史页时分别通过 flate2 流式生成 gzip，避免 JS 同时持有整份未压缩的 UTF-8 JSON。Worker 将压缩块组成 Blob，将启动参数、Blob 和写入序号在同一个 IndexedDB 事务中提交。IndexedDB 快速槽保存最近一次完整日结。Rust 收到匹配的 Durable 回执后，ProtocolSession 释放该日冻结的 SaveSlot，只保留 seq 和已结算自然日供基线查询。此后显式导出按 writer lease 和 seq 取回快速槽正文和历史游标，再按游标读取对应的独立历史页。读取期间市场可以继续推进，换代后不向新局返回旧结果。写入尚未确认或失败时，候选仍由引擎持有。

三端共用的 GameSession 在自然日结提交后释放已消费的 World.report_log，只保留最后一个 TickRecord 作为市场提交点。日结失败时保留本日记录供重试。行情查询和交割单使用各自的业务历史，独立运行 World 的诊断工具仍可读取完整报告。

NpcInformationState 的运行态和冻结快照共享同一账户的获知记录。重复阅读保持共享，仅新增获知记录时分离。PlanRecords 只在计划编号真正分叉的位置建索引，快照共享未修改的计划。

浏览器日结时，行情线程和会话镜像在冻结 SaveSlot 后移出已终止且无在途子单的投资者计划。冻结候选持有原记录直到 Durable。活动计划、暂停计划、公司回购和账户编号游标继续保留在热簿。LegacyOperations 局还将非玩家交割单分到历史页，在 Durable 后按已结算日期释放，保留玩家交割单和全局回执水位。CompanySystem 的登记和税务依赖完整成交来源，交割单仍保留在正文中。

最新一批归档记录同时包含在恢复正文和压缩尾页 receiptTail 中。下一次日结把前一尾页追加为独立 IndexedDB 记录，快速槽的 receiptPages 只保存系列和页数。旧格式的 Blob 数组在续玩后首次成功日结时迁移。换局首份日结或删除快速槽时，在同一事务中清除旧页。恢复只展开正文，第一次日结重新冻结恢复时的尾页。显式完整导出才合并历史交割单和计划，按账户和计划序号恢复计划顺序。

日 K、公司账簿和 NPC 获知记录仍属于运行态。页面启动只读取启动参数，通过 MessagePort 传递 Blob。引擎 Worker 解压后直接将 JSON 原文交给 Rust 恢复。手动读档和外部导入仍走完整的 SaveSlot 解析。

浏览器继续游戏时只向 WASM 传入快速槽的压缩字节。Rust 通过 MultiGzDecoder 和 serde_json 流式读取，沿用 JSON 导入的拓扑初始化与恢复入口。显式导出需要解压历史页时直接读取流，保留原始读错误。

Server 与 Desktop 共用 native-store。SQLite 的 archive_slots 保存快速槽正文和历史数组行数，archive_history 按槽、字段路径和页号存储日 K、保留交易日、交割、计划、个人获知、经历、信念已消费订单、账簿批次及报告版本。写入只更新发生变化的页。正文、页和选中槽共用事务，复制槽同时复制所有页，删除槽级联清理。加载在同一读事务内恢复完整 SaveSlot，再校验交易和税务引用。旧的完整正文在第一次成功保存时分页。旧版程序无法打开加表后的数据库，回退需使用升级前的数据库副本。

日 K 按页首时间和页内时间二分查找。信念簿只扫描新增失败和退出事件，首次形成新股票信念或恢复时重新按已消费订单去重。游标只用于运行期加速，衰减时钟和个人获知时点仍由原有事实决定。

旧的 `gzip:` 字符串快速槽仍可读取，下一次日结才写入新格式。旧版网页无法读取新格式快速槽，需要回退时先导出 JSON 存档。

Web WASM 每个 document 同时只持有一个游戏实例。共享 `WebAssembly.Memory` 的 initial 为 64 MiB，maximum 沿用发布包 import 声明的 32768 页（2 GiB）。这项声明不预分配整个上限。开局不依赖浏览器的 JS Heap 观测、历史分配总量或跨页面内存台账。上一实例须停止增长并释放强引用，收到最终回执后才能创建下一实例。分配、Worker 启动和释放的实际错误由宿主报告。

浏览器的 setSpeed 在收到 speedSet 后确认生效。等待 10 秒只在 Console 记录请求序号和倍速。Worker 明确拒绝、连接失败、会话换代或关闭都会结束等待并释放监听器。

浏览器快速槽只有一个写者。日内行情可与写入并行，到下一个自然日日结前若上一份仍未确认，自动推进等待归档回执，仍处理控制命令。连续休市也逐自然日写入，不积压多份待写快照。收据腾出空位后继续，显式暂停期间不自动重启。实际写入或交接失败仍保留候选并报告 blocked。浏览器快速槽按写入回执确认完成，连接故障、换代或关闭时结束相应的等待。Worker 退出期限仅用于收尾，不限制正常写入耗时。

Web WASM 的 panic 早期死亡通知与有界 tombstone 采用受控 std 构建，诊断记录可能缺席或尚未完成；hard trap 由宿主报告。固定工具链、消息限制、构建平台与尚待验证的边界见 [ADR-0044](decisions/0044-wasm-panic-tombstone.md)。该 ADR 仍为 draft，不能将局部探针视为完整产品验收。

混合日历 raw runtime 接口仍在独立审查与组合验证中：`World::spawn(spec, calendar)` 显式接收 `TradingCalendar`；`calendar_start_date` 与当前 `civil_start_date` 是不同事实。`run_ticks(n)` 在执行前拒绝跨当前自然日的区间，raw caller 显式完成日终并设置下一自然日；生产 `GameSession` 仍拥有自然日经营与提交权威。

每个 tick 的失败须显式报告，不能发布部分结果；自然日更新是独立事务。并发受理顺序和重放边界见 [ADR-0017](decisions/0017-escrow-parallel-tick.md) 与 [testing.md](testing.md)。不以固定 seed 承诺不同并发到达轨迹产生相同成交结果。

`SaveSlot` 保存恢复所需的权威事实，仅成功自然日日结产生持久存档候选；恢复时重建 runtime。输入在宿主边界及 engine 中校验，不兼容或损坏的存档显式报错。`Money` 在 engine 内以分为单位，跨 JSON、WASM 和宿主边界使用十进制分字符串；Web 用 `BigInt` 计算，但不将其存入 Redux。具体契约见 [ADR-0025](decisions/0025-day-end-only-persistence.md)、[ADR-0029](decisions/0029-responsibility-names-and-contract-versions.md) 和 [ADR-0031](decisions/0031-money-decimal-cents-wire.md)。

## 共享会话运行时

[ADR-0046](decisions/0046-shared-session-authority.md) 规定同一 Rust session authority 拥有自动与手动推进、暂停、故障锁存、归档顺序、replacement 提交及 observer 生命周期。宿主入口只实施命令解码、部署权限、ABI 和副作用，不因运行在 Server、WASM 或 Desktop 而选择另一套恢复策略。完整实现与各端实跑结果须另外核验，不能从共享函数存在推断全部接线已通过。

权威线程将不可变输出交给独立 publisher；归档使用独立非阻塞通道。观察者不接收或不 ACK 不会挡住跨日或保存；真实存储失败则显式进入 blocked，保留失败的 sealed checkpoint，不回滚已提交日界、不把 queued 当 durable。shutdown 须报告未确认归档。日内数据清理和日K形成仍属于 engine 日结，与观察端无关。

恢复分 prepare 与 commit。prepare 拒绝保留旧局，commit 后的失败带新 generation，旧 ingress、writer lease 和观察流失效。同一 generation 内重新挂接观察者也须更新 observer lease，以拒绝迟到旧 ACK/release/cut。传输发送或 flush 与应用 accepted cursor 各自记录；WS、Worker 和 Tauri 不强求同一 ACK 物理时机。

### 同进程调用与三端交付

同进程程序从 [`engine` 根路径](../packages/engine/src/lib.rs) 导入模拟和数据类型，例如 `use engine::{Simulation, MarketCommit, MarketParticipant, TickFrame, PlayerInput, OrderPreview, SaveCandidateKey};`。节拍使用 `PacingStatus`、`RequestedSpeed` 和 `WakePlan`，读取使用 `CapturedBaseline`、`NativeTickBatch`、`PlayerRuntime`、`PlayerWorkingOrder` 和 `CivilUpdate`。这些导出保留原类型和借用关系，调用方无需跟随内部模块调整导入路径。

[Simulation](../packages/engine/src/session/simulation.rs) 组合 `ProtocolSession`、`Authority` 与 `DrivePort`。新局用 `Simulation::new(setup, seed)`，日终档用 `from_save(slot)`。两者均从暂停开始。调用方自行安排执行线程，根据 `wake_plan()` 唤醒并调用 `drive`。手动 `step` 与 `advance_day` 同样经过共享调度。后者只返回 `CivilBoundary`，把原日界提交交给参与者。

- **输入。** [PlayerInput](../packages/engine/src/session/simulation.rs) 只能为本席 `AccountId(0)` 向共同的 [SharedSessionIngress](../packages/engine/src/session/shared_ingress.rs) 登记指令。入队取得 `InputReceipt`，按市场与 NPC 的实际接收顺序竞争。成功提交的 `ProcessedInputs::includes` 才确认输入已被处理，拒单也会得到确认。传输 ACK、行情 tick 和入队均不能替代处理进度。失败保留未提交的输入。换局或成功挂牌后须重新取得输入句柄。
- **数据范围。** `baseline()` 提供公开行情、证券和公司目录、当日分时及本席账户和在途单。普通批次通过 `MarketCommit::Ticks` 交出原有 `Arc<TickFrame>` 与批末 `PlayerRuntime`。需要本拍账户时，参与者在 `finish_batch` 要求当拍收束。行情、账户和日界按提交顺序接纳，不依赖绘制或传输队列。完整 `SaveSlot` 属于受信任的存档管理端，包含全市场，不能当成公开行情或远程用户视图。
- **本席成交。** `frame.player_trades()` 按 `frame.events()` 的实际顺序迭代，不分配集合，也不按 `seq` 排序。已在处理逐笔事件时可直接用 `event.player_trades(frame.tick)`。两者只给出本地席位的 `PlayerTradeLeg`，自成交先卖后买，沿用 [ADR-0042](decisions/0042-trade-maker-taker-leg-semantics.md)。`tick` 取原帧，收盘成交仍归入批次推进前的交易日。价与未扣费成交额用分，数量用股或份。按需调用 `leg.gross_cents()`，金额溢出返回 `MoneyError`。费用以交割单为准，当前 runtime 的交割单用 `trade_seq()` 关联成交，不能据此推断旧档缺失的时点。
- **日结档查询。** `SaveSlot::trading_day()` 与恢复共用从零开始的交易日序号。仅当 `day_start_tick`、`day_index` 同时存在才取显式日序，旧档缺任一字段按 `snapshot.tick / setup.ticks_per_day` 取整。此查询不代替完整恢复校验。`slot.player_trade_confirmations()` 按存档原序借用本席全部交割单，无记录时返回空切片，读取最近记录可用 `.iter().rev()`。完整档仍限受信任的存档管理端持有。
- **接纳与失败。** 不会失败的调用者可用闭包。需要重试时实现 `MarketParticipant`，先由 `prepare` 校验并准备变化，再由无失败返回的 `apply` 安装。准备失败会暂停、封住输入并保留一次已提交结果。显式 `retry` 只重新接纳这份结果。调用方应在成功后再展示，不重跑撮合。恢复新局先完成校验，提交切代后旧输入失效，旧局清理错误明确返回新代号。
- **挂牌与历史。** `list_stock` 要求已到可挂牌的开盘前边界。验证证券、初始持仓、监控和已有日结档成功后才提交新目录。已入队的次日委托留在原局，不混入日终档。成功后重新取得基线，不重复发行。`recent_trades()` 按回执倒序返回本席最近至多 200 条交割，逐笔保留买卖两腿。同局挂牌保留时间索引，读档后旧记录缺失的成交时点为 `None`。更早记录通过 `player_trade_history` 分页读取。

[Desktop](../apps/desktop/src-tauri/src/actor.rs) 直接连接 engine 与 [native-store](../packages/native-store/src/)。`SessionManager` 管理桌面会话，`SessionHandles` 接收命令，`Delivery` 和 `HostEventSink` 处理观察流与 IPC。Server 的鉴权、REST 和 WebSocket 留在 Server，浏览器的 Worker 和归档留在 Web。三端仍按授权范围交付基线、增量和日界，继续使用现有 ACK、Gap、租约、故障恢复和持久化回执。进程内调用不创建传输观察者。

[公开入口测试](../packages/engine/tests/simulation.rs) · [本席历史和挂牌](../packages/engine/tests/simulation_history.rs) · [失败重试](../packages/engine/tests/participation.rs) · [桌面观察流](../apps/desktop/src-tauri/tests/observation.rs) · [三端边界检查](../scripts/shared-market-runner-boundary.test.mjs)

## 目录和 workspace

```text
apps/
  web/                 React、Redux、宿主适配器和浏览器存储
  web-wasm/            engine 的 wasm-bindgen 绑定
  server/              可选远程服务及 engine actor
  desktop/src-tauri/   Tauri 宿主及 engine actor
packages/
  engine/              游戏核心与 runtime
  libos/               跨目标的线程、时钟、等待与 worker 生命周期设施
  engine-gpu/          GPU 探测和实验管线
  native-store/        Server 和 Desktop 共用的原生 SQLite 存储
```

Rust 包由 Cargo workspace 管理，`apps/web` 由 pnpm workspace 管理。`engine-gpu` 是实验能力，权威计算仍由 CPU 承担。

## 数据流示例

```text
用户提交买入意图
  → React 调用 EngineHost.submitIntent
  → 当前宿主接收命令并交给 engine
  → engine 在市场步进中处理委托和撮合
  → 宿主发布 HostUpdate
  → Redux 更新视图，React 渲染结果
```

边界校验或执行失败时，错误必须携带上下文并由 UI 显示；不能用默认值掩盖错误。错误处理约定见 [error-handling.md](error-handling.md)。
