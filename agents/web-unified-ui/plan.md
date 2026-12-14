# Web 统一界面重构计划（2026-12-14）

- 分支 / worktree：`feat/web-unified-ui` @ `.worktree/web-unified-ui-20261214`（基于 `main` ab5daf7d）
- 执行方式：单 agent（AGENTS.md「单 agent 工作方式」），TDD，完成后自查完整 diff。
- 关联 ADR：0004（RTK）、0007（三端前端框架 / Blueprint / 红涨绿跌 / 全中文）、0010（统一宿主协议）、
  0015（母单属于权威会话，玩家不自动获得母单）、0047（宿主 CPU 预算）。
- 关联文档：`DESIGN.md`、`UX-CONTRACT.md`、`docs/trading-rules.md`「快捷委托与定时自动（2026-10-05）」。

## 目标

1. **统一视觉语言**：一份 design token（颜色 / 间距 / 字号 / 控件高度 / 圆角 / 层级），桌面与移动共用；
   旧变量名保留为别名，避免一次性改写 1100+ 行旧 CSS 引入回归。
2. **更清晰的桌面终端外壳**：顶部状态栏（游戏时钟、运行状态、运行/暂停、速度分段、实测倍率、渲染帧率、主题、设置），
   左侧导航，统一面板标题样式。保留现有可访问名称（e2e 依赖）。
3. **设置中心**：把「游戏与存档」页重排为分组卡片，并为每个开关标注生效范围：
   - 运行中生效（写入宿主）：收盘后暂停 / 开盘前暂停（`setPausePreferences`）、Publisher 投递模式（push / pull）、速度；
   - 本机显示偏好：主题、指标数据源（前端 / Rust）、帧率显示；
   - 仅新局生效：开局日期、价格笼子、流通盘分配；
   - 存档、诊断、返回启动选择。
   公司系统 / 配股 / 回购 / 税务模式 / 披露频率开关：Web 本地新局目前没有公司系统配置装配入口，
   本批**不接线**，在设置中心如实标注“当前 Web 本地新局不支持”。
4. **高帧率分时图**：分时主图与副图的动态序列（价格线、均价线、竞价点、量柱、MACD/KDJ）改为 Canvas 2D 绘制：
   - 纯函数 `intraday-scene.ts` 产出 0–100 归一化场景（与现 SVG viewBox 完全同坐标，旧几何断言迁移到场景层）；
   - `IntradayCanvasLayer` 按 `requestAnimationFrame` 合并重绘、按 devicePixelRatio 清晰绘制、ResizeObserver 自适应；
   - 网格、0% 基线、百分比/价格刻度、时间轴保留 DOM/SVG（低频、可访问、e2e 依赖）；
   - 记录实际绘制帧率（`data-render-fps`），状态栏可显示；目标 720x / MAX 下桌面个股视图 ≥ 55 fps 绘制。
5. **拆单任务（持续拆单买卖）**：在现有「定时自动」之上新增会话内 Web 拆单任务：
   总量（手）、每笔（手）、间隔（游戏秒）、价格方式（复用快捷委托选价）、“上一笔挂单未完结时等待”选项；
   进度显示“已提交 / 总量”，明确“已提交 ≠ 已成交”；可暂停 / 恢复 / 停止；读档、baseline 重同步、新局时停止。
   每笔仍走 `QuickTrading.submit` 的整手、可卖、T+1、单笔上限、资金预检，最终以 engine 受理为准。
   不是交易所原生委托类型，不写入存档；登记到 `docs/trading-rules.md`。

## 不做（本批）

- 不改 engine / server / desktop Rust 代码与线协议；不新增依赖。
- 不重写 host / protocol / save 层；`App.tsx` 只做外壳拆分。
- 不改变移动端信息结构（仅吃到统一 token）。

## 步骤

| # | 内容 | 验证 |
|---|------|------|
| 1 | token + UI 原语（`src/ui/`） | 原语渲染单测 |
| 2 | `intraday-scene.ts` 纯函数（TDD，迁移旧 SVG 几何断言） | 单测 |
| 3 | Canvas 渲染器 + 帧率采样（mock 2D context 单测） | 单测 |
| 4 | `DesktopIntradayChart` 接入 Canvas | 迁移后的组件单测 + e2e `intraday-reference-axis` |
| 5 | 拆单任务（`split-order.ts` TDD → QuickTrading 集成 → UI） | 单测 + e2e `quick-trading` |
| 6 | 状态栏 + 设置中心 + 外壳样式 | 单测 + e2e `desktop-workspace` / `save-control-labels` / `game-settings-touch` |
| 7 | 文档：trading-rules、DESIGN.md token 映射 | — |
| 8 | 全量：tsc、oxlint、web 单测（多进程）、build、相关 e2e、真实浏览器帧率实测 | 证据写入本目录 |
| 9 | 自查完整 diff（大 A 语义 / 范围 / 测试缺口） | `self-review.md` |
