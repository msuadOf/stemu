# 测试策略 (Testing)

> TDD 是本项目的铁律。本文档说明**怎么做** TDD，以及不同层级的测试边界。
> 配套：[`principles.md`](principles.md) 原则 1、[`architecture.md`](architecture.md)。

---

## 1. TDD 工作循环

```
┌─────────────────────────────────────────────────┐
│  红 (Red)                                        │
│  写一个测试，描述目标行为。运行它，确认它失败。   │
│  关键：要确认它因"正确的原因"失败（而非编译错）。 │
└─────────────────────────────────────────────────┘
                      │
                      ▼
┌─────────────────────────────────────────────────┐
│  绿 (Green)                                      │
│  写最少的实现代码，让测试通过。不多做、不预判。   │
└─────────────────────────────────────────────────┘
                      │
                      ▼
┌─────────────────────────────────────────────────┐
│  重构 (Refactor)                                 │
│  在测试保护下清理代码。测试必须保持全绿。         │
└─────────────────────────────────────────────────┘
                      │
                      ▼
        一个红绿循环 = 一个 git 提交
```

### 红灯要问自己的三个问题

1. 它失败了吗？（如果直接通过，说明测试没意义或实现已存在。）
2. 它因**正确的原因**失败吗？（断言没过，而非编译错误 / import 错误。）
3. 这个测试真的描述了**期望行为**，还是在描述"我刚好写的实现"？

## 2. 测试金字塔


```
            ┌──────────┐
            │   E2E    │   少量：真实用户流程（开浏览器跑完整游戏流程）
            └──────────┘
          ┌──────────────┐
          │ Integration  │   适中：多个模块协作（engine + 存储层）
          └──────────────┘
       ┌────────────────────┐
       │      Unit          │   大量：纯函数、核心逻辑（撮合、价格模型）
       └────────────────────┘
```

**比例目标：** 单元 ≫ 集成 > E2E。核心 engine 层应有接近 100% 的单元覆盖。

## 3. 按层级的测试约定

| 层 | 测试重点 | 工具（建议） | 备注 |
|----|----------|--------------|------|
| `engine`（核心逻辑） | 规则正确性、边界、不变量 | Rust `cargo test` | **重中之重**，纯逻辑与状态机测试 |
| `web`（前端） | 输入规则、宿主契约、状态流转 | Vitest + React Testing Library | 测行为与协议，不用源码快照替代行为测试 |
| `web`（浏览器 E2E） | 桌面/移动真实交互、可访问性、存读档 | Playwright + Chromium | production preview，少量关键旅程 |
| `server`（后端，可选） | API 契约、并发、错误响应 | Rust 集成测试 + Tokio | router、actor 与真实 WebSocket 链路 |
| `desktop`（Tauri） | 壳与核心的集成 | Rust 测试 + 前端宿主契约测试 | 薄壳，重点测桥接与存档原子性 |

当前草稿阶段集中验证单局市场。服务端固定容纳两局以保留独立会话结构，但不安排多局容量、隔离或压力测试；
删除仅验证旧请求数、挂单数配额的测试。单局交易规则、控制响应、凭据检查与保存恢复仍需验证。
用独立实例比较保存前后行为属于单局恢复测试。详见 [ADR-0019](decisions/0019-draft-market-scope-and-capacity.md)。

完整回归从仓库根目录运行：

```bash
bash scripts/corepack-pnpm.sh test
bash scripts/corepack-pnpm.sh lint
bash scripts/corepack-pnpm.sh build
```

Rust 单独验证可用 `cargo test --workspace`；前端单独验证可用
`bash scripts/corepack-pnpm.sh --filter web test`、
`bash scripts/corepack-pnpm.sh --filter web lint` 和
`bash scripts/corepack-pnpm.sh --filter web build`。该帮助脚本只调用仓库 `packageManager`
固定版本的 Corepack pnpm；若 Node 或 Corepack 缺失，会明确说明需要修复的前置条件，绝不回退到
其他包管理器。普通开发命令统一使用跨平台的 `corepack pnpm`；若本机 Node 版本不明，可使用该
POSIX 帮助脚本进行 `.nvmrc` 诊断。CI 或隔离环境可将 `NODE_BIN` 设置为 Node 安装目录或其
`node` 可执行文件的绝对路径。Rust serde 边界变化后运行 `bash scripts/corepack-pnpm.sh types:generate`；
`bash scripts/corepack-pnpm.sh types:check` 会生成并检查
`apps/web/src/types/generated/` 是否与仓库一致。

### Web 单元、组件和接口测试

用 `corepack pnpm --filter web test` 运行全部 Vitest 用例。默认使用 Node 环境，React 交互测试在文件首行声明 `// @vitest-environment jsdom`，用 React Testing Library 的 `render` 或 `renderHook`，并用 `afterEach(cleanup)` 隔离用例。需要真实尺寸、绘制或浏览器原生交互时使用 Playwright。构建工具自身的 `scripts/**/*.test.mjs` 继续用 Node Test。

- 先说清输入、可观察结果和禁止的副作用。例如输入越界时保留原文、关联错误提示，失焦不能提交，修正后允许提交。优先按可访问名称定位，避免依赖 React 私有字段。
- 协议测试直接检查请求、单位、时序、错误和资源释放。固定期望值需来自独立规则、边界或跨语言约定。不能把运行结果复制成期望值，也不以 fixture 文件摘要代替语义断言。
- 需要自定义 `registerHooks` 的 Worker 用例通过 `import-worker.test-support.ts` 调用 Node 原生加载器。普通 React 测试直接导入组件，只有需要验证特定构建配置时才另起 Vite。
- WASM、Server + Browser 和 Desktop 共用 `validateDayEndArchive`。对已经解码的存档，格式与日终状态检查须在 100 ms 内完成，不能重新遍历历史行情。计时不含存储读取、解压、JSON 解码和 Rust 恢复。用例见 `apps/web/src/save/archive-compatibility.test.ts`。

### Web 浏览器验收

首次安装、查看 HTML 报告和单独复现用例见 [Web 验证](../apps/web/README.md#验证)。
Playwright Test 使用 2 个 worker，每批共享 300000ms 外部时限。浏览器使用 Vite preview 和 Chromium，Tauri 直接嵌入同一份 production 前端。

- `corepack pnpm test:smoke` 从正式首页启动，每项限时 10 秒，不重试。`apps/web/e2e-smoke/player.spec.ts` 由 `wasm` 和 `remote` 两个 project 原样执行。新增浏览器联调用例写在这里。`session.ts` 负责启动本地 Worker，或连接真实 Server、匿名登录、确认创建共享市场并检查 WebSocket。非法地址切回本地的用例只跑一次。
- `trading-workflows.spec.ts` 还用 30 tick 的小规模市场检查两次日结。逐次解压 IndexedDB 中的快速槽，确认存档停在 tick 30、60，刷新后读回第二份并推进到 tick 61。
- 在 `apps/web` 运行 `corepack pnpm test:days` 进行长验收。两个 Chromium 实例分别启动正式 WASM 和真实 Server，使用同一份 `two-days.spec.ts`，以默认规模和 MAX 速度从首日推进至第三日。启动时采样 500 毫秒的主机 CPU 占用。通常每项最多 240 秒，含采样、构建和清理的整批上限为 300 秒。仅 `test:days` 在 CPU 占用达到 80% 时使用每项 720 秒、整批 780 秒的预算，命令会打印采样值和选用的时限。刷新恢复沿用用例剩余预算，超过 5 秒记录性能警告。其他验收入口的时限不变。需要显示浏览器窗口时追加 `--headed`，无显示器的 Linux 可用 `xvfb-run -a`。长验收默认保留失败截图，可用 `PLAYWRIGHT_TRACE=on` 开启全程 trace。运行前按构建说明生成当前源码的 WASM 包。页面错误、存档失败、局次替换、时钟倒退或超时均失败。WASM 还须显示快速槽写入成功提示，确认两个不同交易日的日终写入回执（排除 tick 0 的休市归档），并在刷新后从快速槽恢复到第三个交易日。
- `corepack pnpm test:smoke:all` 增加 Tauri 真实窗口。三端共有的桌面操作和断言放在 `market.ts`，通过 `MarketControls` 操作页面。浏览器使用 Playwright，三种操作系统的 Tauri 共用 `desktop.spec.ts`，通过 HTTP 调用[内嵌 WebDriver](https://v2.tauri.app/develop/tests/webdriver/)。驱动依赖 Tauri WebView，无法直接控制独立 Chromium。
- `apps/desktop/ui-smoke` 独立锁定 Tauri 2.10.3 和 `tauri-plugin-wdio-webdriver` 1.4.0，复用正式应用命令和初始化流程，使用单独存档。正式应用保留 Tauri 2.9.5，不引入驱动。此项验收不覆盖发行安装包。
- `bash scripts/corepack-pnpm.sh test:e2e` 使用 e2e 模式，自动进入 WASM。需要精确推进 tick、构造交易场景或控制归档时序的用例放在 `apps/web/e2e/`。

### 运行时限与并行约束

- 普通自动化测试的单命令、单 case 硬上限都是 10 秒；超过时必须缩小代表性 fixture、拆分测试或去掉重复准备工作。
- Node 普通测试同时使用 `--test-timeout=10000` 的 case 门禁和
  `scripts/run-with-deadline.mjs 10000 -- <command>` 的整命令进程树门禁；不允许通过参数把这一上限调大。
- Web 测试聚合属于长验收，由 `scripts/run-web-tests.mjs` 直接启动满足 `>=24.18.0` 的 Node，并由进程外 300000ms supervisor 约束。runner 递归发现 `apps/web/src` 和 `apps/web/config` 中的 `*.test.ts`、`*.test.tsx`、`*.test.mjs`，拒绝零测试或重复路径。每个文件独立进程执行，使用 10000ms case 和进程树门禁；等待队列只消耗长验收共享期限。文件进程并发不超过 CPU 预算和 4，失败即取消在途进程并停止队列。`apps/web` 的 package `test` script 与完整回归共用该入口。
  完整回归保留 TypeScript 编译器先独立执行，以及启动页 SSR、两个 complete-save-schema 和浏览器对比度测试独立批次；其余文件按稳定顺序分为八批。每个文件恰好执行一次，所有批次共享完整回归执行期限。
- 确有必要的长测试，其每个 child 进程和整个批次 wall-clock 均设 300000ms 硬上限；批次截止时间覆盖结果校验、manifest 发布、进程树终止与临时文件清理，不能只给 child 设置 timeout。`simulation-acceptance` 固定把前 299000ms 用于执行/校验/发布，最后 1000ms 只用于 kill、等待 close 和删除 staged 文件。runner 内部第二截止负责异步清理收敛；正式命令同时由进程外 deadline supervisor 约束总 wall，不能只依赖被测 Node 进程自己的事件循环计时器。
- 可并行测试必须使用真实多进程或多线程，资源预算需显式记录并避免超卖；长测试不得单核串跑。
- 构建耗时与测试执行耗时分开记录。冷编译超过 10 秒不应伪装成测试耗时；必要构建同样使用多核并受 5 分钟硬上限约束。
- 根目录完整回归是明确的两阶段长验收。`scripts/run-full-regression.mjs build --inventory <workspace-.tmp-path>`
  在独立 300000ms 硬期限内运行多核 Cargo 构建，从 Cargo JSON 取得测试标签和可执行文件相对路径，将清单原子写入 workspace 的 `.tmp`。
  构建实时输出 Cargo stderr，并记录阶段、累计耗时、配置的 CPU jobs 及每 30 秒的编译进度；
  `last_completed_target` 仅表示最近完成的目标，不代表正在阻塞的 crate 或实际活跃线程数。
  超时前已输出的进度保留在 CI 日志中，用于定位后续瓶颈；增加诊断本身不表示 Windows 构建超时已经解决。
  完整回归不扫描源码或读取二进制内容来判断是否需要重建。修改 Rust 代码后，请重新运行 build，或直接运行 all 让 Cargo 判断增量编译范围。
  LibOS README 的 Rust 示例由 workspace doctest 编译并执行。
- `scripts/run-full-regression.mjs execute --inventory <workspace-.tmp-path>` 另起独立 300000ms
  硬期限，检查清单格式、工作目录和测试文件路径，再按 `os.availableParallelism()`
  的可用 CPU 预算最多并发 8 个预构建 Rust test binaries 的 case 清单查询；分别读取完整清单与 ignored 清单，取差集，不运行 ignored 普通 case。
  每个普通 case 用独立进程执行 `--exact --test-threads=1`，进程外 watchdog 为 `min(10000ms, 批次剩余时间)`；
  `ts-rs` 自动导出 case 各用独立的 `TS_RS_EXPORT_DIR`，目录由 case 进程按需创建并受十秒 watchdog 约束；每批的 export root 在 Linux 上位于 tmpfs `/dev/shm/rust-export-*`，其他平台位于系统临时目录，以隔离共享慢盘上的逐文件 `sync_all` 争用；`/dev/shm` 不可用时批次显式失败，不静默回退到共享工作区磁盘。批次结束前由独立清理进程删除该 export root，清理最多使用剩余期限中的 1000ms，失败会使批次显式失败并报告可能残留的目录。失败收尾会按 case token 清理所有仍登记 case（包括 watchdog 已判定过期者），覆盖已 detach 的孙进程。扫描对列举到的每个 PID 都读取 environ：`execve` 不改变 starttime，旧进程也可能在 launcher 启动后 exec 到带精确 token 的新映像，因此不能按出生时间跳过；归属仍由同 birth 内双读 environ 确认，environ 的 EACCES/EPERM 必须显式失败；但若同 birth 的进程已释放地址空间（`/proc/<pid>/statm` 全 0）且尚未确认 token，则按同 birth 等待 Z/X/消失（受共享期限约束），不把单次快照当作终态；地址空间恢复且 environ 仍 EACCES 时回到显式失败，environ 恢复可读时按原 token 流程处理。整机扫描按 32 项分批并让出事件循环，避免一次发起全部 `/proc` 读取。若整个阶段被外层 supervisor 强制终止，进程无法执行清理，残留目录只会在该批次 export root 或 `TMPDIR` 下，不会进入源码或正式生成目录。正式类型生成仍使用 `types:generate`。
  case 并发数为 `min(case 数量, max(1, min(32, floor(CPU 数量 / 2))))`；`session::calendar_nonzero_plan_parity_tests` 和 `session::calendar_final_boundary_tests` 与三个 `extreme_phase_geometry` 测试共用一个串行队列，其余 case 同时并发，降低日历重 fixture 互相争用。`actor_market_goes_live_produces_trade_events` 的测试自身限定两秒，以及完整 Q1 合并报表逐日发布的 `mixed_group_closes_then_publishes_distinct_consolidated_public_report`，先各自独立运行，再启动其余 case；每个 case 分配一个 harness thread
  与其全部 CPU 预算（批 9 A7 起 Rayon threads 分量退役——引擎内部线程模型，
  不再按环境变量切分预算；单核时仍至少 1 线程，不宣称未超卖）。
  独立执行的必跑 ignored 长用例使用 1 个 harness thread。execute 阶段的 workspace
  doctest 固定 `CARGO_BUILD_JOBS=1` 与 `--test-threads=1`，以降低 rustdoc snippet
  compilation 的内存峰值；该固定值不改变普通 case 的并发预算。doctest 保留 rustdoc
  固有的 snippet compilation，不冒充预构建 binary 执行。
  执行开始即记录清单查询、普通 case 和长用例的预算；任一查询或 case 失败即终止在途 siblings，停止启动排队 case。多核时 Rust 完整链（普通 case、长用例、doctest）与 Web 后接 scripts 的链并行，共享执行期限和失败取消，等待两侧清理后汇总；单核时串行。CPU 分配给 Web 链 `max(1, floor(CPU / 4))`，其余给 Rust；单核两链各用 1 核但不同时运行。Rust 的隔离前缀仅相对其他 Rust case 隔离。真实 Chromium 的 `mobile-color-contrast.test.ts` 独立为一个 Web 批次，避免与其他 Web 文件进程争用；所有 13 批仍共享执行阶段剩余期限。Web 文件 child 各受 10000ms 门禁。执行结束再次验证源码未漂移。
- 根回归的 Web 测试完成后在同一执行期限内递归发现并执行 `scripts/**/*.test.mjs`，包括 runner 自身的
  短测。正式入口是 `scripts/run-script-tests.mjs`；复用原任务验证工具的完整发现方式，
  不从 `agents/` 加载生产测试执行器，也不通过 `pnpm test` 再次启动根回归。
  每文件使用独立 Node 进程、`--test-isolation=none`、`--test-concurrency=1` 和
  `--test-timeout=10000`，整文件进程树仍受 `min(10000ms, 执行阶段剩余时间)` 门禁。
  按 `os.availableParallelism()` 最多并发 4 个文件 worker，文件清单排序、拒绝空集、
  重复路径和 symbolic link；失败立即停止队列、取消在途 siblings，等待清理并汇总
  实际失败，不用强制退出掩盖泄漏。执行时重新发现 `scripts/` 下的测试文件。
  `corepack pnpm test:scripts` 是独立开发入口：聚合属于长验收，整批由进程外
  300000ms supervisor 约束，每文件和 case 的 10000ms 上限不变。
  手动开发 CI 通过现有 `execute` 阶段纳入同一入口，无需另起一批测试；
  普通 commit、产品编译和标签发布仍不运行测试。
- 无参数的 `scripts/run-full-regression.mjs` 仅为便利编排，依次启动 build 与 execute
  两个阶段。正式验收必须分别运行两个独立 300000ms 批次：先
  `build --inventory <workspace-.tmp-path>`，再 `execute --inventory <workspace-.tmp-path>`。
  不得用单个 300000ms supervisor 包住冷构建后的无参数 `all`；那会把两个本应独立的
  5 分钟预算错误压缩为共享预算。便利编排不改变任何普通 case 10000ms 或长批次
  300000ms 的硬上限。
- 完整回归默认强制使用 common workspace 的 `.tmp/build-cache/full-regression`，不接受环境变量
  `CARGO_TARGET_DIR` 改写。需要复用外置 Cargo 缓存时，可为两个正式批次分别显式运行
  `node scripts/run-long-validation.mjs 300000 -- node scripts/run-full-regression.mjs build --inventory <workspace-.tmp-path> --target-dir <absolute-existing-real-dir>`
  与
  `node scripts/run-long-validation.mjs 300000 -- node scripts/run-full-regression.mjs execute --inventory <workspace-.tmp-path> --target-dir <absolute-existing-real-dir>`。
  指定目录必须已存在、可写，目标与祖先均不得为 symbolic link；不会自动创建。build 与
  execute 必须指定同一 canonical target，漏传或改换目录会因 inventory 绑定不符而拒绝；
  可执行文件须位于指定的 Cargo target 内，process TMP 与 inventory 仍位于原
  workspace `.tmp`。两个进程外 supervisor 各自只约束对应的 build 或 execute 批次。
- 模拟验收的 `before` 语料已密封，只保留明确用于历史证据读取的解析层；它不属于当前游戏存档兼容；CLI 明确拒绝重跑，不将它当作当前长验收。
- 当前模拟验收先在独立 300000ms 构建 deadline 内构建一次 fixture，再由 after/sensitivity 在各自的 300000ms 总 deadline 内直接执行预构建二进制；每个模拟验收批次遵循 299000ms 执行/发布 + 1000ms 收尾预留。二进制哈希和编译时嵌入的源指纹必须与当前密封源一致，否则在启动矩阵前失败。
- 模拟验收的自由 rerun 分别保存并校验原始证据，不要求不同 worker、执行扰动或恢复后的自由继续运行产生相同整局字节。
  `determinism.checkpoint.json` 的 `simulation-determinism-receipt`（工具 `schema_version=2`）同时绑定首份 `seed-<seed>.json` 和 `rerun.json` 的 SHA-256，并如实记录 `identical`；复用与独立 root verifier 均验证两份原始数据的来源、配置及业务覆盖。
  Escrow 每次 capture 仍独立验证每 tick 的收据重放、守恒及失败负控，立即保存/恢复的状态等价不变；这里不把自由 rerun 当作固定受理事实重放。
  事件身份按 ADR-0017 的真实域校验：`Account/Sealed` 允许稀疏操作索引和独立 `QuoteExpiry` 预留段，检查 JS-safe 范围、变体映射及键唯一；Stock、PriceTick、DayEnd 和共享 Session 域仍要求各自连续，不重编号真实 producer 身份。
- 正式长验收的单阶段进程外门禁统一使用 `scripts/run-long-validation.mjs 300000 -- <command>` 或等价的 runner 内进程外门禁；普通测试不得借此放宽 10 秒门禁。

### 完整回归的 Cargo 独立构建预算

`STOCK_GAME_FULL_REGRESSION_CARGO_BUILD_JOBS` 控制 Rust test build 的
`CARGO_BUILD_JOBS`。构建未设置时沿用全部可用 CPU；显式值必须是无前导零、空白或符号的
ASCII 正整数字符串，且为 safe integer、不超过可用 CPU 数；非法值明确报错，不截断或回退。
doctest 步骤虽由同一配置初始化，但 execute 阶段明确覆盖为 `CARGO_BUILD_JOBS=1` 和
`--test-threads=1`，以降低 rustdoc 内存峰值；这不是普通 Rust case 的并发设置。
执行阶段的 Rust case、Web shards 与 scripts workers
使用各自链的 CPU 预算。

POSIX shell 可分别为两个正式批次设置同一配置：

```bash
STOCK_GAME_FULL_REGRESSION_CARGO_BUILD_JOBS=8 node scripts/run-long-validation.mjs 300000 -- node scripts/run-full-regression.mjs build --inventory .tmp/full-regression/artifact-inventory.json
STOCK_GAME_FULL_REGRESSION_CARGO_BUILD_JOBS=8 node scripts/run-long-validation.mjs 300000 -- node scripts/run-full-regression.mjs execute --inventory .tmp/full-regression/artifact-inventory.json
```

PowerShell 使用当前会话的环境变量；以下示例在结束后恢复原值：

```powershell
$previousCargoBuildJobs = $env:STOCK_GAME_FULL_REGRESSION_CARGO_BUILD_JOBS
try {
  $env:STOCK_GAME_FULL_REGRESSION_CARGO_BUILD_JOBS = '8'
  node scripts/run-long-validation.mjs 300000 -- node scripts/run-full-regression.mjs build --inventory .tmp/full-regression/artifact-inventory.json
  if ($LASTEXITCODE -ne 0) { throw "full-regression build failed" }
  node scripts/run-long-validation.mjs 300000 -- node scripts/run-full-regression.mjs execute --inventory .tmp/full-regression/artifact-inventory.json
} finally {
  $env:STOCK_GAME_FULL_REGRESSION_CARGO_BUILD_JOBS = $previousCargoBuildJobs
}
```

两个命令各有一个进程外 supervisor，分别约束 build 与 execute 的 300000ms 期限；不得
合并为单个 supervisor 下的冷构建 `all`。runner 直接读取环境配置，不依赖 shell。`8` 是
资源选择示例，不代表最优值，也不承诺吞吐收益或 300 秒内通过。预热必须单独记录，
不能当作正式验收。

Linux 的 `runBoundedCommand` 为每次真实命令分配独立的随机环境归属项。
命令退出成功、失败或超时时，均在原共享 deadline 内核对继承该项的后代，
以 PID 出生身份夹验后终止，并重新扫描新增身份，避免 root 提前退出或
后代脱离进程组造成残留；嵌套命令保留外层归属项。原退出码与 stderr 仍保留。
这不是任意进程的强隔离：后代主动清空环境、改变权限或通过外部 daemon
创建不继承环境的进程，仍可能超出识别范围。超时仍必须报告清理是否确认，
不能凭 root 的 close 事件宣称整棵进程树都已终止。


### GitHub CI 构建与类型门禁

`ci.yml` 仅通过 `workflow_dispatch` 手动运行开发诊断，产品构建和标签发布不调用
该工作流，也不运行测试、lint、Clippy 或 smoke。以下测试和类型门禁仍由独立 CI
执行；生产构建继续进行 TypeScript 编译与制品完整性校验。

2026-10-02 标签冷启动实测中，Windows 四核原生依赖和测试二进制的合并冷编译
触及原 300000ms 上限，编译持续推进且未报告 compiler error。Windows CI 因此在
恢复 Cargo 缓存后增加独立的原生 workspace 库预编译阶段：默认生产 features、
同一 target-dir、同一工具链与 DEBUG0，并显式使用 CPU jobs；外部进程树上限仍为
300000ms。测试额外启用的 dev features 不强塞进生产库，不保证完整 feature 图
命中，也不把预编译库直接放入 inventory。

随后测试构建和执行阶段各保留 300000ms 上限，全部测试、
Clippy 与 E2E 均不减少。Windows 总编译预算确实增加一个独立阶段，不宣称冷编译
总时限仍为五分钟；根目录 runner 的 build/execute 两阶段契约本身不改变。
预编译与测试构建串行使用同一 Cargo 目录，避免互相争用；每阶段内部仍为多核。
预编译失败停止后续测试，仅保存已存在的编译进度，不冒充验收通过。

workspace 的 test profile 默认省略调试符号，以减少本地完整回归的链接开销；
测试断言、溢出检查和测试范围保持不变。Windows / Ubuntu CI 省略 native dev/test 调试符号（`CARGO_PROFILE_DEV_DEBUG=0`、
`CARGO_PROFILE_TEST_DEBUG=0`），减少测试二进制链接与缓存开销；调试断言、溢出检查和测试范围保持不变。
所有 Cargo 构建显式使用 runner 的可用 CPU 数，WASM、Clippy 和服务端 release 构建各受
300000ms 进程外期限约束；长命令在此期限内预留 1000ms 终止和清理进程树。
Cargo 缓存优先匹配当前 manifest，再回退到同系统/架构的构建缓存；Cargo 仍实际
检查并重建失效产物，不缓存或复用验收结果。
ts-rs 格式化器仅作为 engine 测试依赖启用；WASM 和服务端生产构建保留 derives，
不编译只供类型导出使用的格式化器。Rust 测试执行时才导出类型，因此生成目录检查必须
放在完整回归执行之后。
`scripts/ci-workflow.test.mjs` 检查这几个工作流约束，不能替代双平台实际 Actions 验收。

Windows Tauri 的库测试同样需要 Common Controls v6 activation manifest：dialog 插件调用
`TaskDialogIndirect`，缺失 manifest 时程序在进入测试前以 `0xC0000139` 退出。
桌面 build script 使用已有传递依赖 `embed-resource` 作为 Windows 专属直接构建依赖，
将与 Tauri 默认内容相同的 manifest 链接到全部目标；Tauri 继续负责图标和版本资源，
并关闭其仅链接到 bin 的默认 manifest，避免重复资源。完整回归实际运行桌面测试验证此启动契约。
构建脚本同时跟踪生成的 `gen/schemas`；干净检出恢复 Cargo 缓存但缺少 ACL 文件时，
Cargo 必须重新执行脚本生成权限契约，不得让缓存命中掩盖缺失构建输出。

## 4. 什么必须有测试

测试优先覆盖关键行为与冒烟，复用现有工具和夹具；输入未变化时，不无理由重复运行相同测试。完整验收仍遵守仓库门禁。

- ✅ 任何公共函数 / API
- ✅ 核心业务规则：撮合、价格波动、组合盈亏、手续费、熔断
- ✅ 边界情况：资金为 0、持仓为空、价格为负（应被拒绝）、整数溢出
- ✅ 错误路径：存档损坏、网络失败、非法输入
- ✅ 不变量：资产守恒（钱不会凭空产生/消失，除非按规则）

## 5. 什么可以不写测试（或少写）

- 纯展示组件的无逻辑样式（视觉回归可另用工具）
- 第三方库的包装（除非包装里有逻辑）
- 配置文件、类型定义

> 但要警惕"这不用测"成为逃避测试的借口。当犹豫时，**写测试**。

## 6. 测试代码本身的质量

- **Arrange-Act-Assert** 结构清晰。
- 一个测试只断言一件事（一个概念）。
- 测试名描述行为：`it('拒绝负数的买入数量', ...)` 而非 `it('test1', ...)`。
- 避免测试间共享可变状态。
- **测试里的魔法数字要有名字**：`const INITIAL_CASH = 100_000` 而非裸 `100000`。

## 7. 测试与"诚实反馈"原则

- 测试失败 = 诚实信号。**绝不为让它通过而弱化断言、删测试、或改测试去迁就错误实现。**
- 如果发现需求本身错了（测试写错了），明确说明并修正测试——但要说明 **why**。
- CI 必须要求测试全绿才能合并。

### 并发受理与重放的覆盖边界

[ADR-0017 的 2026-09-25 修订](decisions/0017-escrow-parallel-tick.md)与
[ADR-0018 §11.2.3](decisions/0018-long-running-immutable-timeline.md)规定：同股按实际受理先后撮合，
seed 不包含并发任务的实际到达轨迹。两次自由调度可以产生不同同价排队先后、成交账户和后续计划，
不能通过按账户/来源排序或比较整局字节强行要求它们相同。
因此删除 `company_decision_session::gold::same_seed_replays_the_whole_chain_bit_identically`
中失效的三项跨运行字节比较；其余公司链用例保留。现行约束由以下已有测试覆盖：

- 纯输入确定性：同套件的 `cpu_compute_backend_serves_the_common_market_view_deterministically`；
  `tests/extraction_replay.rs` 的活动用例覆盖单次生产运行的权威存档往返，以及 seed/事件顺序扰动；跨运行字节锚按并发政策 ignore，仅作为历史留档。
- 实际受理与价格时间优先：`pipeline/continuous_matching_tests.rs` 的
  `stock_worker_assigns_time_priority_from_supplied_order_not_sealed_identity`、`tests/orderbook.rs` 的价格优先/FIFO用例，
  以及 `pipeline/local_admission.rs` 的账户资源收据顺序和撤单→新申报依赖用例。
- 多 worker 与真实成交：`pipeline/executor_perturbation_tests.rs` 在 1/2/4 worker 和不同调度扰动下检查成交量、持仓及正常提交；
  公司链其余用例继续检查获知、信念、计划、真实订单、日结/月结、未读稳定和无对手盘零成交。
- 已发生事实的重放与恢复：`pipeline/commit_evidence_tests.rs` 检查实际收据重放并拒绝缺失/篡改，
  `tests/company_scenarios/restore.rs` 保留存档恢复字节检查。上述 Rust 路径均相对 `packages/engine`，`pipeline` 位于 `src/session`。

### 多项非法条件与拒绝原子性

当一个委托同时违反多个条件时，当前契约不规定跨 AccountValidation、StockProcessing 或 OrderBook 的拒绝原因优先级；测试只应要求明确产生一个适用的业务拒绝，不应把某个检查顺序写成交易规则。测试仍须核对被拒委托没有部分进入订单簿、没有产生成交或扣减现金/股份；StockProcessing 阶段拒绝消耗已预分配 `OrderId` 的边界按 [ADR-0017](decisions/0017-escrow-parallel-tick.md) 单独断言。

NPC 策略的现金/股份估算只用于减少无效候选，不能替代 T 时的 AccountValidation 和股票处理校验。受理必须使用当前 tick 的 `DecisionResourceSnapshot`、资源竞争结果及实际股票状态；不得因策略预检通过而跳过校验，也不得把合法零费用或非正净成本当成非法交易。

## 8. 后续质量工作

- [ ] 覆盖率门槛（建议 engine ≥ 90%，整体 ≥ 70%，仅作信号不作强约束）
- [x] 引入浏览器 E2E，覆盖桌面/移动关键交互和本地 WASM 存读档
- [ ] 扩展浏览器 E2E 到远程/Tauri 宿主与需要跨交易日的撤单、恢复旅程
- [x] 将移动显示剩余源码守卫迁移为 SSR、回调与图表数据行为测试（2026-09-30）；完整 App 生命周期及真实浏览器旅程仍由 E2E 待办覆盖，不把 SSR 当浏览器验收

## 9. LibOS 跨宿主验收的证据边界

- 正常路径：手动 CI 的 `Compare Native Server and Browser product facts` 使用独立的 `host-parity` Server 制品及正式 shared-memory WASM 包，通过实际 API/WS 与 `createWorkerHost` 驱动同一 World。普通产品默认仍为一个 Group；对照 Server 由进程参数 `STOCK_GAME_PARITY_GROUPS=2` 显式选择双组，Browser 仅允许 E2E 装配传入数字 `2`，不新增 WASM 导出。执行拓扑不进入游戏设置或存档；同一对照宿主恢复时保持原拓扑。只有核对两次构造均存在两组两部、能用已成交 NPC 身份证明每组有活动、并核对权威游标、成交、撤单和日终恢复事实，才可报告双组对照通过。该验收用 Server 制品不用于分发。
- 自由恢复与固定收据重放分别验证。对照夹具的显式 `--contract free-restart` 模式核对已完成的日终存档、恢复前后同宿主存档/游标，以及不间断、恢复两臂各自合法的闭市日界和双 Desk 集合竞价首拍。它分别保留两端的原始事实，核对每批全覆盖 seq、唯一 EventStableKey、真实撤单和成交；不把独立自由调度的订单、成交或终点 seq 当作同一批受理事实。现有默认 `strict-diagnostic` 的字节诊断仍保留，不把它当作固定事实重放的证明。
- `--contract fixed-accepted-facts` 在缺少完整生产 World 受理收据的捕获与原序重放入口时显式失败，不生成通过报告；旧 Escrow 验证路径不能代替产品路径。独立的 `protocol_civil::restored_closed_day_continues_civil_fact_identity_at_same_tick` 用连续闭市日控制输入，先核对相同日期/游标/载荷，再严格核对 EventStableKey，不允许自由调度解释同一已定自然日事实的身份漂移。
- 关停与恢复：`verify-wasm-thread-combo.mjs --browser` 将正式包运行和独立 `verification-harness` 证据分开。后者包含部分构造、提前停止、重复释放及私有候选回收检查；通用协议测试与诊断单测不能替代两端逐阶段的端到端关停证明。对每项验收分别记录已提交市场事实与确已回收的资源；离开调用不代表一定已 join，也不代表所有应发布事实均已发布。
- 性能：见 [`scripts/performance/README.md`](../scripts/performance/README.md)。采集器在同一平台交错运行前后两份制品；比较器只读取已采集记录，不拿 Native 与 Browser 的绝对速度互相比。采集与比较脚本的单测通过，不代表性能达标。

### 2026-12-10 当前证据状态（最终门禁通过）

2026-12-10，LibOS 收尾分支已合并到本地 `main`，WS2 combo/reuse 已通过；CPU v2 分宿主
绝对预算与 5% boundary 已正式通过。最终正式性能
[Action `48607394677`](https://github.com/msuadOf/stock_market_game/actions/runs/48607394677)
状态为 `success`，`pass=true`、`failures=[]`。Native CPU/tick `3.04166667ms ≤ 5ms`，
Browser CPU/tick `10.29166667ms ≤ 20ms`。Native CPU 指 server 进程 CPU，Browser CPU 指
Chromium 进程组 CPU，两者都不是 WASM engine-only CPU；跨宿主 CPU 百分比仅作诊断。
历史失败、`not-asserted` 与 `inconclusive` 记录保留原样，不由最终成功追溯改写。详见
[work-status.md 最终章节](work-status.md#2026-12-10-libos-收尾合并与最终门禁状态cpu-v2-与-5-boundary-正式通过)。

### 2026-12-08 历史证据快照（BLOCKED / 不可收口）

> 历史快照：以下内容截至 2026-12-08，保留当时的失败与未验收记录；当前结论以
> 2026-12-10 最终正式 Action `48607394677` 及 CPU v2 / 5% boundary 通过结果为准。

当前文档基准为 `main` / `4251fa5c`，另加**尚未提交的 WS2 工作树改动**。WS2、
规范完整回归与聚合 lint 均已通过 2026-12-08 最终当前树验证；仅剩性能 30% 正式
Action 未重跑与 5% boundary `not-asserted` 两个外部红门：

- WS2 已通过：B1 compile、B2 package、C combo/reuse 退出码均为 0，耗时分别为
  151484ms、83346ms、171467ms。`frontendDistReuse=true`、
  `frontendRebuild=false`、`browserComboGreen=true`、`comboGreen=true`、
  `red=[]`、`skipped=[]`、`fullHostPassed=true`。8448 个冻结源码路径复核
  `identityMismatches=0`，运行前后 `git diff --binary` SHA256 均为
  `aaa640625055dc90f3aa2ab778dd3453d052239069693448919eb5a7b2af2133`。
  B1 raw WASM SHA-256 为
  `b906612cc4a1c99763c02e678f8d3a3539c3b2674800b05d9fbe12e1b8bd412d`；
  B2 最终 WASM SHA-256 为
  `8e03a791b2e980d307a431aa9c47aff00456633898c09c1a74f8ef417e6b5d33`，
  glue SHA-256 为
  `01fa4d9f35da2fff3ec0b0e4098e97a05a04059f93aed6df23bfa60dd64c1d4f`。
  原始证据见最终当前树目录（`agents/libos-closure-20261204/ws2-resume-20261207/final-current-tree-20261208/`）、
  身份复核（`agents/libos-closure-20261204/ws2-resume-20261207/final-current-tree-20261208/identity-after/compare.json`）、
  combo/reuse 断言（`agents/libos-closure-20261204/ws2-resume-20261207/final-current-tree-20261208/C-combo-reuse/assertions.json`）、
  B1 制品哈希（`agents/libos-closure-20261204/ws2-resume-20261207/final-current-tree-20261208/B1-compile/artifact-hashes.txt`）、
  B2 最终 WASM/glue 哈希（`agents/libos-closure-20261204/ws2-resume-20261207/final-current-tree-20261208/B2-package/final-wasm-glue.sha256`）
  与独立复核（`agents/libos-closure-20261204/ws2-resume-20261207/final-current-tree-20261208/final-review/review.json`）。
  B2 evidence manifest 自引用已修复，39/39 OK；C SHA256SUMS 30/30 OK。最终当前树
  独立复核 PASS；**WS2 改动仍在工作树，尚未 commit/push。** 旧
  current-tree-rerun-20261208（`agents/libos-closure-20261204/ws2-resume-20261207/current-tree-rerun-20261208/`）
  与final-acceptance-formatted（`agents/libos-closure-20261204/ws2-resume-20261207/final-acceptance-formatted/`）
  仅保留为历史记录，已被 final-current-tree-20261208 取代。
- 证据边界：`fullHostPassed=true` 表示独立 `verification-harness` 的 `full-host.mjs`
  在 browser-combo 成功后串行执行并通过，故障注入覆盖
  `failurePending` → `failure` → `terminal/unknown` 收尾链，不能外推为产品包同链注入。
- 规范完整回归最终 r2 已通过：build 与 execute 是两个独立 300000ms 批次，退出码均为 0；
  build 耗时 20383ms 并发布 122 artifacts，execute 耗时 164119ms，5524 个 Rust case、
  1 个 required long validation、workspace doctests、Web 2310 tests 与 scripts 926 tests
  全部通过；Node 合计 3236 tests 为 Web 与 scripts 之和。scripts 926 tests 由 1 个隔离
  文件与 90 个批次文件构成，共 91 个测试文件。证据见build 目录（`agents/libos-closure-20261204/remaining-gates-20261208/final-full-regression-current-tree-r2/build/`）
  与execute 目录（`agents/libos-closure-20261204/remaining-gates-20261208/final-full-regression-current-tree-r2/execute/`）。
  build/execute 前后 `git diff --binary` SHA256 均为
  `ce5fc476994619ed3dc73318efce2e35be9857dc13d15abcddbf42ab0b9d88d4`，见
  build 运行结果（`agents/libos-closure-20261204/remaining-gates-20261208/final-full-regression-current-tree-r2/build/run-result.json`）
  与execute 后核对（`agents/libos-closure-20261204/remaining-gates-20261208/final-full-regression-current-tree-r2/execute/postflight-checks.txt`）。
  当时的回归工具不扫描 `docs/`。该次非 docs
  源码与 WS2/lint 快照
  `aaa640625055dc90f3aa2ab778dd3453d052239069693448919eb5a7b2af2133` 逐项一致。
  独立复核（`agents/libos-closure-20261204/remaining-gates-20261208/final-full-regression-current-tree-r2/independent-review.md`） PASS。execute doctest 固定 `CARGO_BUILD_JOBS=1` 与 `--test-threads=1`，
  普通 case 10000ms 与长批次 300000ms 硬上限不变。旧
  full-regression-rebuild-after-direct-token-test-fix（`agents/libos-closure-20261204/remaining-gates-20261208/full-regression-rebuild-after-direct-token-test-fix/`）
  与full-regression-execute-after-direct-token-test-fix（`agents/libos-closure-20261204/remaining-gates-20261208/full-regression-execute-after-direct-token-test-fix/`）
  仅保留为历史记录，已被最终 r2 取代。
- 最终聚合 lint 已通过：cargo fmt、workspace/all-targets Clippy 与 Web lint 全绿，
  退出码 0，耗时 14087ms；证据见
  最终聚合 lint 目录（`agents/libos-closure-20261204/remaining-gates-20261208/final-aggregate-lint-r2/`）
  与独立复核（`agents/libos-closure-20261204/remaining-gates-20261208/final-aggregate-lint-r2/independent-review.md`）。
  独立复核 PASS。Quickfix 的 `frontend-build.test.mjs` 11/11、Web lint 与 Clippy 已在
  提交 `6f668d50` 通过；2026-12-08 全仓 `cargo fmt --all --check` 退出码为 0，23 个
  新增变化经逐文件重建检查均为纯 rustfmt。
- E2E/runtime 修复后完整 E2E 73/73、V1 测试环境 6/6、5 个 runtime 聚焦用例与
  `deferred_drop` 并行 8/8 通过。合并后的 WASM/dist 重建、quick-load 2/2 与新游戏
  1/1 通过，旧 WASM 胶水不兼容问题已消除。
- 最终 `types:check` 已在 Node `v24.18.0`、`CARGO_BUILD_JOBS=32`、
  `RUST_TEST_THREADS=32`、`TS_RS_EXPORT_DIR=/dev/shm/...` 下通过：退出码 0，
  耗时 208.557 秒，185 个 `export_bindings` 用例通过，6 个 generated 文件无漂移，
  最终 stale/untracked 检查无输出。证据见结果（`agents/libos-closure-20261204/final-types-check/node24-download/types-check-20261207T052217Z.result.json`）、
  日志（`agents/libos-closure-20261204/final-types-check/node24-download/types-check-20261207T052217Z.log`）
  与元数据（`agents/libos-closure-20261204/final-types-check/node24-download/types-check-20261207T052217Z.meta.txt`）。
- engine lib 全量并行已在 partial-Start 测试隔离修复后通过：**3541 passed、0 failed、
  14 ignored**，退出码 0，耗时 50156ms。修复仅涉及测试隔离与 `cfg(test)` 的 per-World
  同步门，生产 `broadcast_start` 路径与交易语义不变；真实 panic 传输与 calendar
  同构用例均通过独立复核。证据见全量结果（`agents/libos-closure-20261204/engine-parallel-isolation-20261208/full-lib-after-partial-start-fix/result.txt`）、
  完整日志（`agents/libos-closure-20261204/engine-parallel-isolation-20261208/full-lib-after-partial-start-fix/full.log`）
  与同步门修复记录（`agents/libos-closure-20261204/engine-parallel-isolation-20261208/partial-start-sync/result.md`）。
  该红门已关闭，但改动仍在工作树，**尚未提交**。Rust workspace 与规范完整回归
  已在上述最终当前树批次通过。
- 2026-12-08 actionlint `v1.7.7` 全仓检查退出码为 0，stdout/stderr 均为空；仅对已确认的
  GitHub 官方 `concurrency.queue` 与 YAML `steps` alias 误报使用路径限定、精确匹配的
  ignore，其他诊断仍按错误处理。未来工具升级支持这些官方语法后应移除对应 ignore。
  `ci.yml` 的 SC2086 已通过为 `$GITHUB_OUTPUT` 加引号修复。证据见
  版本（`agents/libos-closure-20261204/static-gates-20261208/actionlint-current/version.stdout.txt`）、
  全仓退出码（`agents/libos-closure-20261204/static-gates-20261208/actionlint-fix/actionlint-after.exit-code.txt`）、
  精确 ignore 配置（`agents/libos-closure-20261204/static-gates-20261208/actionlint-fix/actionlint-config-after.patch`）
  与工作流补丁（`agents/libos-closure-20261204/static-gates-20261208/actionlint-fix/ci-workflow-after.patch`）。
  `cargo fmt` 证据见格式检查（`agents/libos-closure-20261204/static-gates-20261208/cargo-fmt/fmt-check.txt`）、
  逐文件重建检查（`agents/libos-closure-20261204/static-gates-20261208/cargo-fmt/rustfmt-reconstruction-check.txt`）
  与纯格式变化补丁（`agents/libos-closure-20261204/static-gates-20261208/cargo-fmt/fmt-only-delta.patch`）。
- scripts 全套较早独立运行已于 2026-12-08 通过：**91 个测试文件、911 个用例，退出码 0，
  耗时 32201ms，残留 Node 测试进程 0**，该红门已关闭。该 911-case 结果为较早历史证据，
  不是最终 r2 的 scripts 926 tests 计数。证据见
  summary.json（`agents/libos-closure-20261204/static-gates-20261208/scripts-full/after-baseline-finalizer-fix/summary.json`）、
  summary.txt（`agents/libos-closure-20261204/static-gates-20261208/scripts-full/after-baseline-finalizer-fix/summary.txt`）、
  validation.log（`agents/libos-closure-20261204/static-gates-20261208/scripts-full/after-baseline-finalizer-fix/validation.log`）
  与退出码（`agents/libos-closure-20261204/static-gates-20261208/scripts-full/after-baseline-finalizer-fix/exit-code.txt`）。
  release-policy 已修正性能 workflow 的过时分类并保留发布禁令；simulation integrity
  测试层仅复用一次真实 fingerprint 采集，production 默认构建前后两次 fingerprint
  校验不变；baseline finalizer 测试改为顺序无关契约；测试 collector 使用独立、调用级
  deadline，避免污染后续 capture。修复仍在工作树，**尚未提交**。

性能报告**已经产生**，不是证据缺失。[Actions `47638427299`](https://github.com/msuadOf/stock_market_game/actions/runs/47638427299)
已运行并以 `completed/failure` 结束；`comparison.json` 的 `pass=false`。30% 门槛中，
`throughputLossPct=39.8814%`、`p50RisePct=141.3183%`、
`cpuPerTickRisePct=1606.2500%` 失败，只有 `p95RisePct=-23.4987%` 通过。
Native 与 Browser boundary 虽已采集，两者 `budgetEvaluation.verdict` 均为
`not-asserted`；没有经批准的 `libos-boundary-budget-v1`，不能宣称 5% 达标。详见
性能归档摘要（`agents/libos-closure-20261204/perf-action-47638427299/summary.md`）。
该 Actions 的 30% 失败继续作为**历史基线**保留；当前工作树 smoke 不覆盖、不重写这次失败。

#### 2026-12-08 当前工作树性能分段诊断与 Node24 combo（单次 smoke）

WS2 通过后，当前未提交工作树继续完成性能分段诊断与 engine step 去克隆。证据见
perf-step-clone-benchmark-20261208（`agents/libos-closure-20261204/perf-step-clone-benchmark-20261208/`）、
source-binding.json（`agents/libos-closure-20261204/perf-step-clone-benchmark-20261208/source-binding.json`）
与compare.json（`agents/libos-closure-20261204/perf-step-clone-benchmark-20261208/compare.json`）。
后者明确这是 nearest-rank 分位数的**单次诊断 smoke**：8 个 warmup tick、52 个测量 tick，
**不是正式配对性能门禁**。前后观测为：

| 宿主与指标 | 基线 → 当前 | 降幅 |
| --- | ---: | ---: |
| Native tick p50 | 12.869021ms → 2.866783ms | 77.723379% |
| Native tick p95 | 15.878569ms → 14.014855ms | 11.737292% |
| Native elapsed | 754.591029ms → 484.763344ms | 35.758136% |
| Native server process CPU | 200ms → 130ms | 35% |
| Browser tick p50 | 8.395ms → 6.685ms | 20.369267% |
| Browser tick p95 | 11.805ms → 10.455ms | 11.435832% |
| Browser elapsed | 1040.485ms → 852.325ms | 18.083874% |
| Browser Chromium process group CPU | 3340ms → 2650ms | 20.658683% |

CPU 数字分别标注为 **Native=server process CPU**、**Browser=Chromium process group CPU**，
不是 WASM engine CPU。Browser 分段 p50 为 `workerStepNs` 7.305ms → 5.780ms、
`stepRequestNs` 7.955ms → 6.230ms、`stateNs` 7.285ms → 5.375ms；不能据此把进程组
CPU 归因给单一 engine 阶段。字段与证据完整性检查见
field-checks.json（`agents/libos-closure-20261204/perf-step-clone-benchmark-20261208/field-checks.json`）
和最终验证（`agents/libos-closure-20261204/perf-step-clone-benchmark-20261208/final-validation.json`）。

两侧各自的 authority `trace`、`checkpoint`、`freeRestart` 摘要均与对应基线一致；当前
Native/Browser 的 `trace` 与 `freeRestart` 一致。`checkpoint` 跨 host 差异在基线中已存在
（`checkpointCrossHostDifferencePreExisting=true`），不是本批新增漂移。初次 browser-package
的 TypeScript TS2339 失败保留在 `compare.json`；随后
type-fix 记录（`agents/libos-closure-20261204/perf-step-clone-benchmark-20261208/type-fix/result.json`）
在不弱化原断言的前提下修复类型，并重新完成 compile、package 与 combo/reuse。

修复后的正式 Node24 combo 在进程外 300000ms 监督下退出码为 0，真实记录
`[combo/frontend-dist] reuse`，没有 rebuild 或 `GATE_RED`，`browser-combo` 为 green。
`fullHostFailure=true` 是独立 `verification-harness` 的预期故障注入，不是产品链失败，
也不能外推为产品包同链注入。证据见
Node24 combo 验证（`agents/libos-closure-20261204/perf-step-clone-benchmark-20261208/assertion-fix/node24-combo/final-validation.json`）、
combo.log（`agents/libos-closure-20261204/perf-step-clone-benchmark-20261208/assertion-fix/node24-combo/combo.log`）
与关键证据检查（`agents/libos-closure-20261204/perf-step-clone-benchmark-20261208/assertion-fix/node24-combo/key-evidence-check.log`）。

正式 30% Action **尚未重跑**，本次 smoke 不宣称 30% 达标；5% boundary 仍为
`not-asserted`。engine lib 全量并行、scripts 全套、规范完整回归与聚合 lint 均已
复验通过；仅剩上述两个外部性能红门，整体仍为 **BLOCKED / 不可收口**。上述性能诊断、
去克隆、Node24 combo、静态门禁修复与测试隔离修复对应 `main` / `4251fa5c` 加当前
工作树，**尚未提交**；`source-binding.json` 记录性能诊断批次未做 Git 状态变更。

以下 WS2 记录均为**历史失败，不再代表当前状态**：dataPort 初始化修复后的 full-host
曾出现真实 primary panic 与 `WASM_WORKER_DEATH` `failurePending`，但 4000ms 内未进入
页面错误码和 `failure` / `terminal` 的 unknown 释放收尾；该次退出 1，combo 未运行。
此前正式构建重试也曾在 300000ms 截止且未发布 receipt。历史路径保留为
WS2 最终验收 brief（`agents/libos-closure-20261204/ws2-combo-reuse-final-brief.md`）、
重试结果（`agents/libos-closure-20261204/ws2-final-acceptance-retry/result.json`）、
dataPort 修复摘要（`agents/libos-closure-20261204/ws2-final-integration/dataport-fix/summary.md`）、
full-host 日志（`agents/libos-closure-20261204/ws2-final-integration/dataport-fix/07-full-host.log`）
与未提交补丁（`agents/libos-closure-20261204/ws2-final-integration/dataport-fix/uncommitted.patch`）；
当前通过状态以本节 WS2 已通过证据为准。

上述后续证据见
Quickfix 复核（`agents/libos-closure-20261204/final-gate-quickfix/review.md`）、
E2E/runtime 复核修复复审（`agents/libos-closure-20261204/final-e2e-runtime-fix/review-fix/review.md`）、
V1 复核（`agents/libos-closure-20261204/final-e2e-runtime-fix/gate-fix/v1-review.md`）
和合并后重建验证（`agents/libos-closure-20261204/final-e2e-runtime-fix/post-merge-rebuild/validation.md`）；
预审原文见最终门禁预审（`agents/libos-closure-20261204/final-gate-preaudit.md`）。
当前结论仍为 **BLOCKED / 不可收口**；Stage 进度不等于发布验收。规范完整回归与聚合
lint 已通过并完成独立复核，剩余红门仅为性能 30% 正式 Action 未重跑与 5% boundary
`not-asserted`；当前工作树**尚未提交**。

### Web 运行异常定位

在启动选择页或游戏管理的“运行日志与调试”中打开详细输出。Edge 按 F12 打开 Console，启用“保留日志”，搜索 `[游戏运行]`。启动过程搜索 `[游戏启动]`。详细模式逐批输出行情，复现后可关闭，开关会保留到下次打开。

默认每 5 秒在行情更新时采样交易日、tick、seq 和浏览器提供的 JS 堆用量。日切、快速槽写入结果和异常即时记录。JS 堆用量不代表整个标签页或 WASM 的内存。详细模式下行情记录最多每 2 秒写一次。页面保留最近 60 条记录及最近一次异常，不写入游戏存档。多个标签页共用同一站点的本地日志，复现时建议只开一局。

页面仍能运行时，异常提示提供可复制的日志。发布包保留 Source Map，DevTools 可据此对应 TypeScript 源码。WASM 位置可能只有函数编号和指令偏移。若 Edge 已终止渲染进程，重新打开同一站点，在启动选择页展开“运行日志与调试”，复制“上次保存的运行记录”。进程终止后无法补写最后的事件，记录只能表明最后一次成功写入时的状态。
