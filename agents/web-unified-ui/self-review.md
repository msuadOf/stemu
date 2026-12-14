# 自查记录：Web 统一界面重构（2026-12-14）

> 单 agent 自查，不是独立评审。核对对象：`feat/web-unified-ui` 工作区完整 diff、测试输出与 `evidence/` 原始日志。

## 1. 是否符合大 A 语义，依据是否可靠

- **拆单任务**不新增交易制度：每笔仍提交普通 `PlaceLimit` / `PlaceMarket`，复用快捷委托既有的整手、可卖/T+1、零股、板块单笔上限、含费用资金预检（`QuickTrading.validation` 同一实现，仅新增可选票面参数）。最终受理/撮合/结算以 engine 为准。
- 拆单只接受整数手；零股余额必须一次卖出（沪市《交易规则（2026年修订）》3.3.8，沿用 `docs/trading-rules.md` 上节 2026-10-05 核对依据），因此拆单不支持零股，已登记为“不支持”。
- 进度只统计“已提交”，UI、通知与文档均明确“不等于成交”。
- 拆单不是 ADR-0015 的权威母单，玩家仍不自动获得母单；不写入存档。已在 `docs/trading-rules.md`「拆单任务」登记简化与不支持项。
- 设置中心未改变任何交易参数：运行控制沿用既有宿主接口（暂停偏好、Publisher 投递模式）；新局设置沿用既有三项（开局日期、价格笼子、流通盘分配）。公司系统等六项未接入，如实标注，未提供会静默失效的开关。
- 分时图只换渲染方式，几何坐标与旧 SVG 完全一致（旧几何断言逐条迁移到 `intraday-scene.test.ts`），红涨绿跌、0% 轴居中、竞价参考轴、零成交占位不入价域等语义保持。

## 2. 是否必需、是否最小范围

- 未改 engine / server / desktop Rust 与线协议，未新增依赖。
- `App.tsx` 只改顶栏分组、设置区组合与拆单观察接线；`UserPanel` 拆成四个同标记的子组件（e2e 依赖的类名、区域名、标签保持不变）。
- 旧 CSS 未大面积改写：新增语义 token 层，旧变量改为别名；新视觉层 `terminal-theme.css` 只调颜色/字体/边框，不改面板尺寸与滚动所有权。

## 3. 边界测试、跨层漂移、复杂度

已覆盖：拆单表单边界（非整数、0、每笔>总量、亚秒、超大数）、最后一笔取剩余、预检失败与宿主失败不计进度、暂停行情不下单、等待回执/挂单/未同步三态、冻结价格、暂停/恢复/停止/移除及非法状态转换、会话重置清空；Canvas 层 rAF 合并、DPR、异常交给错误边界、无 2D 上下文显式报错；帧计量窗口、倒退时间戳、同帧多图层只计一帧；设置中心分组与生效范围标注、回调、共享市场无本地读档。

自查中发现并已修复：

1. 主题按钮新增 `aria-label` 改变了可访问名，e2e `shared-chart-state` 依赖 “🌙” → 已回退。
2. 设置组标题“新游戏”与内部区域同名，屏幕阅读器区域重名 → 改为“新游戏设置”。
3. 旧变量别名只在 `:root` 声明时，暗色主题会继承亮色求值结果 → 别名同时声明在 `[data-theme]`。
4. `index.css` 用 `@import` 引入 token，测试以 `addStyleTag` 注入时无法解析 → 改为入口显式导入 `ui/tokens.css`，对比度测试按相同顺序注入（断言未改）。
5. 帧计量把主图+副图两层各算一次，帧率虚高一倍（真实浏览器实测发现 draws/s > rAF/s）→ 以 rAF 帧时间戳去重并补测试。
6. 状态栏时间分组的 `aria-label` 缺少 role → 补 `role="group"`。

## 剩余风险 / 未完成

- **60fps 未能在本机严格证实**：宿主负载均值 100–160（128 核），引擎实际只有 18–157 tick/s（720x 理论 720 tick/s）。实测见 `evidence/fps-*.json`：一轮中 MAX 下 Canvas 实际绘制 54 帧/s、rAF 60/s、P95 16.7ms、无长任务；另一轮新版 rAF 降到 40–46/s（同轮基线 59/s），无法区分是宿主抖动还是新版主线程开销，需在空闲机器复测。
- 分时数据仍经 React 状态逐批传入，Canvas 只消除了 SVG 节点重建；若需进一步保证高倍率帧率，下一步应让行情投影绕过 React 直接推送给 Canvas（frame bus）。
- 移动端分时图仍为 SVG，本批未改。
- 桌面红/绿取值与 DESIGN.md 图形色尚未统一（已在 DESIGN.md 登记）。
- 单测官方运行器中 `workspace-grid-types.test.ts`（整程序 tsc 类型检查）在高负载下超过 10s 单条上限；其导入图不含本批改动文件，单独运行 6–9s 通过；用 vitest 直接全量运行 333 文件 / 2184 用例全部通过。
- e2e：UI 相关 9 个 spec（28 用例）在本分支全部通过；`trading-workflows` 日终存档类与部分 `quick-trading` 用例在本机失败，未改动的 `main` 基线在同一环境下同样失败（基线 11 失败 ⊇ 本分支同组失败），报 `DAY_END_ARCHIVE_FAILED` / `WASM_WORKER_DEATH`，判断为环境问题，但未能在本机获得这些用例的通过证据。

---

# 第二批自查（2026-12-14 晚）：红绿统一、分时行情绕过 React、移动分时 Canvas、新局高级设置

## 改了什么

1. **红绿统一**：`--color-rise` / `--color-fall` 改为 DESIGN.md `riseGraphic` / `fallGraphic`（#EF3F49 / #009B22），只作图形；文字改用 `--color-rise-text` / `--color-fall-text`，白字按钮/价签底色改用新增的 `--color-rise-label` / `--color-fall-label`，移动标题栏改用 `--color-brand`。新增 `ui/tokens-contrast.test.ts`：取值与 DESIGN.md 一致、亮暗主题 AA 对比度、并扫描全部 CSS 禁止“图形色作文字色 / 白字叠在图形色底上”（审计发现 19 处，全部修正）。
2. **分时行情帧通道 `IntradayFeed`**：协议批次同步写入最新分钟序列，Canvas 订阅后在下一动画帧直接读取绘制；React 的 `chartData` 只在结构变化（换股、新分钟、新竞价点、基线、重置）时更新。桌面分时图 `React.memo` + 实时数据源，同一分钟内的价量变化不再重渲染图表组件（`desktop-intraday-live.test.ts` 用 Profiler 证明无提交），只有刻度/说明文字变化时才更新 React 状态。
3. **移动分时改 Canvas**：主图与分时量改为 Canvas（上涨红色空心、下跌绿色实心、0.5px 槽宽与原 SVG 一致），网格/竞价带/刻度/时间轴保留 DOM/SVG；渲染与 Canvas 都从行情帧通道读最新序列。
4. **新局高级设置**：默认收起的“高级设置”，摘要显示当前选择；接入财报公开频率（季度默认 = 字段缺席，与此前新局完全一致；月度必须选排期，未选时新局显式拒绝）。

## 自查发现并修复

- 实时读取最初直接读全局 `store` 单例，组件测试用独立 Provider store 时报“快照缺少证券”——改为 `useStore()` 取所在 Provider 的 store。
- 行情帧尚未发布当前证券（快照直接安装、尚无协议批次）时最初直接抛错会让整页崩溃——改为使用 React 状态里**同一证券**的已提交序列；绝不使用另一只证券的帧；快照缺少该证券仍显式失败。
- 实时帧比指标结果多出正在形成的新分钟时 MACD/KDJ 会长度不一致——指标 x 位置改用与结果同长度的已提交分钟点（`indicatorPoints`）。
- `FrameSceneCache` 依赖数组 lint 警告——缓存与数据源绑定，数据源变化即换新缓存。

## 语义与边界

- 新分钟、新竞价点仍即时进入 React（结构键变化）；同一分钟内被跳过的只有 React 层：MACD/KDJ 的最后一个点、Rust 分时均价曲线的最后一点最多滞后到本分钟结束（前端均价线、价格线、量柱、刻度均实时）。
- 公司系统、配股/增发、回购、分红税务、面值 5 项：Web 本地没有经确认的公司系统默认配置（现有只有引擎测试夹具：零扰动、固定期初），**未接入**，在高级设置中如实列出；需要先定产品默认值。

## 验证

- tsc、oxlint 0 警告、生产构建通过；vitest 全量 339 文件 / 2204 用例通过。
- e2e UI 相关 8 个 spec 39 用例中 38 通过；失败 1 个为日终存档 `WASM_WORKER_DEATH`，与此前 `main` 基线在本机的同类失败一致。
- 帧率（`evidence/fps-live-*.png`，负载均值约 110）：720x 下 Canvas 每秒绘制 47.7–50.3 次，几乎等于浏览器每秒刷新回调 48.5–50.3 次，即每一显示帧都重绘；MAX 下 44–48 次/秒。刷新回调本身受宿主负载限制未到 60，**60fps 仍未在本机证实**，但图表已不再是瓶颈（上一批 MAX 下 54 次/秒、720x 下仅 13–18 次/秒）。注意：本批脚本的 `chartDataCommitsPerSecond` 统计的是 `data-signature` 变化，现由 Canvas 每帧直接写入，不再等于 React 提交次数。

---

# 第三批自查（2026-12-15）：公司系统默认预设接入新局高级设置

## 改了什么

- `config/company-default-preset.ts`：默认预设 `web-default-2026-12-15`（五家 Industrial 虚构发行人、季度结算、8 季度前史、增值税 13% / 所得税 25% / 亏损结转 5 年、期初实收资本 = 面值 × 总股本、无分红偏好）与 `applyCompanyDraft` / `companyDraftOf`。
- 新局高级设置（默认收起）：启用公司系统开关、税务模式（ADR-0040 三层，复用 `TaxModeInput`）、每股面值（复用 `ParValueInput`）、预设参数表。默认关闭，关闭时新局与此前完全一致。
- 登记：`docs/trading-rules.md`「Web 本地新局公司系统默认预设（2026-12-15）」，含依据（《企业所得税法》第十八条、《增值税法》基本税率，国家税务总局公开法规，核对 2026-12-15）、简化与不支持项。

## 验证与发现

- 引擎原生探针（`company-preset-probe/`，独立 crate，不进产品 workspace）：简税、大 A 方式、不扣税 + 面值 2 元、关闭、原默认 5 个变体全部 `GameSession::new` 成功（含 8 季度前史），小规模下前 3 个交易日日结通过。
- **发现 1（已规避）**：开启配股／增发后 runtime 首个日结失败“资本行为尚未接通：runtime authority 的配股结算需要真实账户静点”。Web 新局不提供配股／回购开关，`applyCompanyDraft` 对 true 显式拒绝，读旧局时不沿用。
- **发现 2（已提示）**：大 A 方式开局装配耗时随散户数约平方增长（2000→0.57s、4000→2.15s，原生 release）；默认 2 万散户时创建可能需数分钟。界面选中该模式时显式提示，未擅自禁用 ADR-0040 的一层。
- 真实 WASM：新增 e2e `company-new-game.spec.ts`——高级设置开启公司系统后创建新局成功，公司资料出现“公司共同契约能力面”（旧经营模式不显示）。
- 生产预览下的同页“创建新游戏”在本机多次出现 `HOST_PREVIOUS_RELEASE_FAILED`（归档 Worker 未证明释放共享内存），关闭公司系统的普通新局同样出现（4 次中 3 次），判断为本机环境/既有宿主释放问题，与本批无关；e2e 构建下同流程稳定通过。
- **未验证**：跨周末与季度末的公司结算未在原生驱动跑通（探针驱动无法处理休市日）；真实浏览器下也未运行到首个季度末。

---

# 第四批自查（2026-12-15）：宿主功能支持声明（`NewGameFeatureSupport`）动态控制前端禁用态

## 改了什么

1. **Engine 权威声明**：新增 `packages/engine/src/features.rs`（`FeatureSupport` / `NewGameFeatureSupport` / `RUNTIME_RIGHTS_OFFERING_SETTLEMENT_SUPPORTED = false` / `new_game_feature_support()`），并接入 `packages/engine/src/session.rs` 与 `packages/engine/src/session/civil_cash_distributions.rs` 的运行时配股结算守卫。通过 `ts-rs` 导出 `apps/web/src/types/generated/FeatureSupport.ts` 与 `NewGameFeatureSupport.ts`。
2. **三端宿主透传**：
   - WASM：`apps/web-wasm/src/lib.rs` -> `apps/web/src/host/wasm-worker.ts` -> `apps/web/src/host/worker-host.ts`
   - Server/Remote：`apps/server/src/routes.rs`（`api_host_capabilities`）-> `apps/web/src/host/remote-host.ts`
   - Desktop/Tauri：`apps/desktop/src-tauri/src/lib.rs` -> `apps/web/src/host/tauri-host.ts`
3. **前端动态禁用与显式报错**：
   - 新增 `apps/web/src/host/new-game-features.ts`（`parseNewGameFeatureSupport` / `undeclaredNewGameFeatures` / `unsupportedReason`），格式不符时显式拒绝。
   - 新增通用禁用开关 `ToggleSwitch`（`apps/web/src/ui/primitives.tsx` + `primitives.css`），更新 `TaxModeInput.tsx`、`ReportFrequencyInput.tsx`、`SettingsCenter.tsx`（`NewGameAdvancedSettings`），将 `company_system_simple`、`company_system_simulation`、`rights_offering`、`issuer_repurchase`、`monthly_reports` 与三层税务全部接入，未支持项置灰禁用并展示宿主返回的 `reason`。
   - `App.tsx` 在 `declaredNewGameFeatures !== undefined` 后自动执行 `sanitizeCompanyDraft`，防止禁用项保留旧勾选；宿主尚未就绪（`declaredNewGameFeatures === undefined`）时不误清草稿。

## 自查发现并修复

1. **E2E 真实 WASM 暴露的时序问题**：新建游戏点击“创建新游戏”触发 `setReady(false)` 时，`declaredNewGameFeatures` 暂为 `undefined`，原 `useEffect` 用 `undeclaredNewGameFeatures` 占位把 `companyDraft.enabled` 清为 `false`，导致新局就绪后摘要误显示“公司系统关闭”。改为仅在 `declaredNewGameFeatures !== undefined` 时才调用 `sanitizeCompanyDraft`，重跑 E2E 通过。
2. **`cargo fmt` 检查**：调整 `packages/engine/src/lib.rs` 与 `features.rs` 格式并通过 `cargo fmt -p engine -p web-wasm -p stock-market-game -- --check`。

## 验证证据（均在最后一次代码改动后执行）

- Rust：`cargo check --offline -p engine -p server -p stock-market-game -p web-wasm --tests -j 64`、`cargo test --offline -p engine --lib -j 64 -- features::`（5 passed）、`cargo test --offline -p engine --lib -j 64 -- rights_offering`（33 passed）、`cargo test --offline -p server --lib -j 64`（67 passed）、`cargo fmt -p engine -p web-wasm -p stock-market-game -- --check` 全部通过。
- WASM 与前端构建：`node scripts/frontend-build.mjs --package-manager corepack --phase compile` 与 `--phase package` 以及 `corepack pnpm build`（含 `check-web-release-wasm.mjs`）通过。
- Web 静态检查与单测：`npx tsc -b --pretty false`、`npx oxlint --deny-warnings`（0 警告 0 错误）、`node ../../scripts/run-long-validation.mjs 300000 -- npx vitest run --maxWorkers=16`（341 文件 / 2215 用例全部通过）。
- Playwright 真实 WASM E2E：`e2e/company-new-game.spec.ts`、`e2e/company-information.spec.ts`、`e2e/save-control-labels.spec.ts` 共 11 用例全部通过（含验证 `公司系统 Simulation 模式`、`配股／增发` 为 disabled，而 `发行人回购` 为 enabled）。
- 说明：按 `AGENTS.md` 单 agent 规范，未调用 flash subagent，全部实现、自查与测试均由当前 agent 直接完成。
