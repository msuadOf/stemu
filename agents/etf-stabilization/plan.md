# 宽基 ETF、做市商、平准基金（国家队）与分钟级 Tick 设计与实施计划

> 工作区：`.worktree/etf-stabilization`（分支 `feat/etf-stabilization`）
> 创建日期：2026-12-17
> 领域基线：现行中国大陆 A 股（沪深市场）交易与 ETF 制度；所有游戏简化显式登记至 `docs/trading-rules.md`。

---

## 1. 背景与目标

参考《乌托邦交易所（Utopia Exchange）》中广受好评的模拟盘玩法特性，结合本项目“纯订单簿撮合 + 统一账户守恒 + 大 A 语义优先”的底层架构，引入三项**开局可选、随存档固化**的模拟机制（默认关闭，确保既有局与旧存档行为不变）：

1. **宽基 ETF 与做市商（核心）**：在市场中引入跟踪全市场成份股的宽基股票型 ETF，由独立做市商账户基于实时参考净值（IOPV）提供双边流动性与均值回归锚定，并可选开启成份股联动对冲，打通“ETF ↔ 成份股”价格传导链。
2. **平准基金 / 国家队（核心）**：引入独立平准基金账户，采用**非对称滞回逆周期控制器**（托底为主、过热减仓、库存耗尽即止、高位绝不回补），抑制市场非理性暴跌与过快上涨。
3. **时间步长 / 分钟级 Tick 预设（次要）**：在开局设置中提供时间粒度选项（1 秒/tick 默认、10 秒/tick、1 分钟/tick 快节奏），并校准短 tick 下的 NPC 决策频率与图表投影。

---

## 2. 领域语义与关键问题澄清：为什么平准基金不会陷入“卖空/高位接盘”死循环？

在设计平准基金前，先明确两个经典逻辑陷阱及其在真实大 A（以中央汇金为代表的“类平准基金”）与本游戏中的解法：

### 2.1 陷阱一：单只权重股连续一字涨停、其他股下跌，平准基金天天卖到没筹码怎么办？
- **真实机制（宽基 ETF 载体）**：真实 A 股国家队核心抓手是**宽基 ETF**（如沪深 300 ETF、上证 50 ETF），而非在单只连板股上和游资硬刚。
  - 当单只权重股封死涨停而其他成份股下跌时，**宽基指数/ETF 净值会被其余成份股对冲**，不会误触发“全市场过热”。
  - 即使全市场普涨触发降温，平准基金卖出的是宽基 ETF 份额，通过做市商/套利资金向一篮子成份股均匀传导卖压，而非抽干单只个股筹码。
- **纯多头现货边界（无裸空）**：A 股平准基金是纯多头现货账户，不存在无限融券卖空。**当可卖库存降为 0 时，降温动作自然停止**——库存耗尽本身就是平准基金的物理干预上限，而非逻辑 bug。

### 2.2 陷阱二：高位卖完后稳住了，平准基金为了“恢复仓位”去高位回补，岂不是高位接盘？
- **核心解法：放弃“固定仓位再平衡”，改用“非对称三态滞回状态机 + 现金储备（Dry Powder）”**：
  - 平准基金的职责不是维持“时刻 50% 持仓”，而是**防系统性崩盘（托底）+ 趁过热有序回收流动性（退出）**。
  - **绝不因仓位低而在高位回补买单**！高位卖出换回的现金沉淀为储备资金（Dry Powder），静待下一次危机或深度回调时再入场托底。
  - 三态滞回规则（详见第 4.3 节）：
    - `Support`（托底买入）：仅在指数/ETF 出现**显著急跌或深幅低于中期均价锚**时触发买入。
    - `CoolDown`（降温卖出）：仅在指数/ETF 出现**显著过热上涨且仍有可卖库存**（可选要求高于持仓成本安全垫）时触发分批卖出。
    - `Idle`（静默观望）：正常波动区间、高位横盘期、库存归零后的继续上涨期，一律静默不动。

---

## 3. 大 A 语义与显式简化登记

依据现行沪深交易所《交易规则（2026年修订）》与 ETF 交易及申赎规则（2026-12-17 核对）：

| 规则项 | 现行大 A 真实规则 | 本项目实现语义 | 性质 |
|---|---|---|---|
| 证券代码 | 沪市 ETF `510xxx` 等，深市 ETF `159xxx` 等 | `StockExchange::from_a_share_code` 显式支持 `510`（沪市）与 `159`（深市）前缀 | 真实规则 |
| 涨跌幅 | 主板宽基股票型 ETF 为 10% | `SecurityCategory::BroadMarketEtf` 涨跌幅 `0.10` | 真实规则 |
| 交易单位 | 买入 100 份（1 手）整数倍，零股可一次卖出 | 复用既有 `lot_size = 100` 与零股卖出校验 | 真实规则 |
| 印花税 | 二级市场买卖 ETF **免征印花税** | `BroadMarketEtf` 卖出印花税强制为 `0` | 真实规则 |
| 过户费与佣金 | 佣金双边；沪市 ETF 涉及少量过户费，深市免 | 沿用本局 `commission_rate/min`；过户费按交易所或统一简化（须在文档标明） | 局部简化 |
| 最小变动价位 | ETF 真实最小变动价位为 **0.001 元（厘）** | 沿用引擎统一 `Money` 单位 **0.01 元（1 分）**（ADR-0031） | **显式游戏简化** |
| T+1 回转 | 股票型 ETF 二级市场实行 **T+1**；做市商可通过一级市场申赎实现日内回转 | 玩家与普通 NPC 买卖 ETF 严格 **T+1**；做市商账户（`EtfMarketMaker`）在 ETF 上支持日内回转（模拟一级市场申赎回转），不凭空增发份额或现金 | **显式游戏简化** |
| 一级市场申赎 | 最小申赎单位一篮子股票↔ETF 份额交换 | 一期采用“做市商二级市场双边报价 + 可选成份股联动对冲”；不凭空印钱（遵守 ADR-0024），严格资金/股份守恒 | **显式游戏简化** |
| 平准基金 | 中央汇金等机构逆周期买卖宽基 ETF | 独立现货账户 `StabilizationFund`，确定性滞回控制器，真实进盘口撮合，严格 T+1 与资金/持仓守恒 | 游戏化模型 |
| 分钟级 Tick | 真实交易所为毫秒/秒级连续撮合 | 复用 `ticks_per_day=255 / auction_ticks=15 / closing_auction_ticks=3`，每 tick 代表 1 分钟 | **显式游戏简化** |

---

## 4. 系统详细拆解

### 第一部分：后端 / 核心引擎（`packages/engine` + 三宿主边界）

#### 4.1 证券与配置契约层（`stock.rs`, `session.rs`, `config.rs`, `account.rs`）

1. **`SecurityCategory` 扩展（`packages/engine/src/session.rs`）**：
   - 新增 `SecurityCategory::BroadMarketEtf`：
     - `limit_pct()` 返回 `0.10`。
     - `max_order_qty(is_market)` 返回 `1_000_000`（与主板一致，玩家仍无单笔上限）。
     - `is_stamp_tax_exempt()` 返回 `true`（普通股票返回 `false`）。
   - `StockExchange::from_a_share_code` 扩展：允许 `"510"` → `Shanghai`、`"159"` → `Shenzhen`，并要求 `BroadMarketEtf` 必须匹配 ETF 代码前缀（普通股票不能用 ETF 代码，ETF 不能用普通股代码，防御式校验）。

2. **`AccountKind` 扩展（`packages/engine/src/account.rs`）**：
   - 新增 `AccountKind::EtfMarketMaker`（ETF 做市商专户）：
     - 隔离普通 NPC 自主决策路径（同 `IssuerRepurchase`，强制不进入散户/机构/游资决策循环）。
     - 仅由 `EtfMarketMakerController` 下单/撤单。
     - 账务与持仓走同一 `AccountBook` 与 runtime purse 守恒模型。
   - 新增 `AccountKind::StabilizationFund`（平准基金/国家队专户）：
     - 隔离普通 NPC 自主决策路径。
     - 仅由 `StabilizationFundController` 下单/撤单。
     - 严格执行 T+1、佣金、过户费与资金/股份守恒。

3. **`SessionSetup` 新增可选配置（`packages/engine/src/session.rs`）**：
   - 所有新字段均使用 `#[serde(default, skip_serializing_if = "Option::is_none")]`，缺席表示关闭，与既有局 100% 兼容：
     ```rust
     /// 宽基 ETF 与做市商配置（可选；None 表示不启用）。
     pub etf_market: Option<EtfMarketConfig>,
     /// 平准基金（国家队）配置（可选；None 表示不启用）。
     pub stabilization_fund: Option<StabilizationFundConfig>,
     ```
   - `EtfMarketConfig` 字段：
     - `etf_code: StockCode`（例如 `"510300"`，必须存在于 `setup.stocks` 且为 `BroadMarketEtf`）
     - `constituents: Vec<EtfConstituentWeight>`（`code: StockCode`, `weight_bp: u32`，权重之和必须严格等于 `10_000` bp，且成份股不能包含 ETF 自身）
     - `half_spread_bp: u32`（做市商双边半点差，如 `15` bp = 0.15%，范围 `1..=500`）
     - `quote_order_qty: u32`（每档做市挂单份数，100 的整数倍）
     - `inventory_skew_bp: u32`（库存偏移灵敏度，按当前持仓相对初始底仓的偏离度微调报价）
     - `hedging_enabled: bool`（是否开启成份股联动对冲：ETF 明显溢价/折价且做市商库存偏离时，反向买卖成份股传导价格）
     - `market_maker_initial_cash: Money`（做市商初始现金，必须 > 0）
     - `market_maker_initial_etf_shares: u32`（做市商初始 ETF 底仓份数，100 整数倍，且不超过该 ETF 的 `float_shares`）
   - `StabilizationFundConfig` 字段：
     - `target_code: StockCode`（操作标的，优先指向已启用的宽基 ETF；也可显式校验存在性）
     - `initial_cash: Money`（平准基金初始现金储备）
     - `initial_shares: u32`（平准基金初始底仓份数，可为 0 或适量底仓）
     - `preset: StabilizationPreset`（`Mild` / `Standard` / `Strong` / `Custom`）
     - `intraday_drop_trigger_bp: i32`（日内急跌托底阈值，如 `-250` bp = -2.5%）
     - `anchor_drop_trigger_bp: i32`（相对中期锚定均价超跌阈值，如 `-600` bp = -6.0%）
     - `intraday_surge_trigger_bp: i32`（日内过快上涨降温阈值，如 `+300` bp = +3.0%）
     - `anchor_surge_trigger_bp: i32`（相对中期锚定均价过热阈值，如 `+800` bp = +8.0%）
     - `hysteresis_exit_bp: u32`（滞回退出缓冲带，如 `80` bp，防止阈值边界抖动反复横跳）
     - `max_daily_budget_bp: u32`（单日最大干预预算占比，防止一天打光全部子弹，如 `2000` bp = 20%）
     - `protect_cost_on_sell: bool`（降温卖出时是否要求现价 ≥ 持仓均价，默认 `true`，防亏本砸盘）
   - **防御式校验（铁律二）**：
     - 非法权重和、引用不存在的股票、ETF 初始分配超过流通盘、触发阈值正负号错误或与滞回带冲突、开启平准基金但目标代码非法等，在 `SessionSetup::validate()` 中立即返回明确错误码，绝不静默修正。

#### 4.2 宽基 ETF 的 IOPV 与做市商控制器（新模块 `packages/engine/src/etf/`）

- **纯函数 IOPV 计算（`etf/iopv.rs`）**：
  - 开局记录每只成份股的基期价格 `base_price[i]` 与 ETF 初始净值 `base_nav`（即 `etf.initial_price`）。
  - 实时 IOPV 公式（全整数 `i128` 计算，最终四舍五入到分 `Money`，绝不用浮点存金额）：
    $$\text{IOPV}_t = \text{round}\left( \text{base\_nav} \times \sum_{i} \frac{w_i}{10000} \cdot \frac{P_{i,t}}{P_{i,0}} \right)$$
  - 当某成份股当日尚无成交时，取该股前收盘价 `prev_close`（符合真实 IOPV 计算规则）。
  - 实时折溢价率（bp）：`premium_bp = (etf_last_price - iopv) * 10000 / iopv`。

- **做市商控制器（`etf/market_maker.rs`）**：
  - 状态（可序列化进 `SaveSlot`）：
    - `target_inventory: u32`（初始目标底仓）
    - `active_bid_order: Option<OrderId>`、`active_ask_order: Option<OrderId>`
    - `last_quoted_iopv: Option<Money>`
  - 每个连续竞价 tick（以及开盘集合竞价首拍）逻辑：
    1. 计算当前 `iopv` 与库存偏离比 `skew = (current_shares - target_inventory) / target_inventory`（裁剪到 `[-1, 1]`）。
    2. 计算公允偏移中心价 `mid = iopv * (1 - skew * inventory_skew_bp / 10000)`。
    3. 计算双边目标价：`bid = floor_tick(mid * (1 - half_spread_bp))`，`ask = ceil_tick(mid * (1 + half_spread_bp))`，严格裁剪至 ETF 当日涨跌停区间且保证 `bid < ask`。
    4. 若当前在簿报价偏离目标价超过阈值（或单边已成交），撤掉过期挂单并按新目标价重挂（买单受可用现金约束，卖单受可卖份额约束）。
    5. **成份股联动对冲（当 `hedging_enabled == true`）**：当做市商 ETF 库存偏离目标超过一定阈值（说明市场单边买爆或卖爆了 ETF），做市商按成份股权重向对应个股发出同向对冲限价单（例如：国家队大买 ETF → 做市商卖给国家队导致 ETF 库存下降、现金增加 → 做市商按权重买入成份股，把买盘真实传导到个股！）。若某成份股已封死涨停无卖盘，该股对冲单自然无法成交或跳过，不强行制造流动性。

#### 4.3 平准基金（国家队）控制器（新模块 `packages/engine/src/stabilization/`）

- **持久化状态 `StabilizationState`（写入 `SaveSlot`）**：
  - `mode: StabilizationMode`（`Idle` / `Support` / `CoolDown`）
  - `anchor_price: Money`（中期滚动基准价，如 20 日收盘 EMA，日终更新）
  - `daily_buy_spent: Money`、`daily_sell_proceeds: Money`（当日已用额度，日终清零）
  - `cooldown_ticks_remaining: u32`（下单节拍间隔，避免每 tick 疯狂刷单）
  - `total_buy_amount: Money`、`total_sell_amount: Money`（累计统计，供 UI 展示）
- **状态迁移逻辑（纯函数，易于 TDD 全覆盖）**：
  1. **观测基准**：以目标标的的实时 `iopv`（若为 ETF）或 `last_price` 作为观察价 `obs`，同时计算：
     - 日内涨跌幅 `intraday_bp = (obs - prev_close) * 10000 / prev_close`
     - 相对中期锚偏离 `anchor_bp = (obs - anchor_price) * 10000 / anchor_price`
  2. **进入/退出 `Support`（托底）**：
     - 进入条件：`intraday_bp <= intraday_drop_trigger_bp || anchor_bp <= anchor_drop_trigger_bp` 且 `available_cash > 0` 且当日买入额未超上限。
     - 退出条件：`intraday_bp >= intraday_drop_trigger_bp + hysteresis_exit_bp && anchor_bp >= anchor_drop_trigger_bp + hysteresis_exit_bp`（或现金/日预算耗尽）。
     - 下单行为：按超跌深度计算档位规模，在买一与 `iopv` 之间分批挂限价买单（深度恐慌时可贴卖一承接），消耗真实账户现金。
  3. **进入/退出 `CoolDown`（降温减仓）**：
     - 进入条件：`intraday_bp >= intraday_surge_trigger_bp || anchor_bp >= anchor_surge_trigger_bp` 且 `sellable_shares > 0` 且（若 `protect_cost_on_sell` 为真，则 `obs >= avg_cost`）且当日卖出额未超上限。
     - 退出条件：`intraday_bp <= intraday_surge_trigger_bp - hysteresis_exit_bp && anchor_bp <= anchor_surge_trigger_bp - hysteresis_exit_bp`（或可卖库存为 0 / 日预算耗尽）。
     - 下单行为：在卖一与 `iopv` 之间分批挂限价卖单，**库存卖完即自然转回 `Idle`，绝不借券卖空**。
  4. **高位绝不回补铁律**：
     - 在 `Idle` 状态下，**没有任何“按目标仓位补仓”的分支**。无论平准基金持仓是 100% 还是 0%，只要没有触发 `Support` 跌幅条件，绝不产生买单。

#### 4.4 分钟级 Tick 预设与频率校准（`session.rs` + `strategy/`）

- 现有引擎已支持 `ticks_per_day / auction_ticks / closing_auction_ticks`，需要核查并校准三处：
  1. **标准预设常量与校验**：
     - 1 秒/tick（默认）：`ticks_per_day = 15300, auction_ticks = 900, closing_auction_ticks = 180`
     - 10 秒/tick：`ticks_per_day = 1530, auction_ticks = 90, closing_auction_ticks = 18`
     - 1 分钟/tick：`ticks_per_day = 255, auction_ticks = 15, closing_auction_ticks = 3`（前 10 tick 集合竞价申报 09:15–09:25，后 5 tick PreOpen 09:25–09:30，237 tick 连续竞价，3 tick 收盘集合竞价）
  2. **NPC 决策密度缩放审计**：
     - 核查 `packages/engine/src/runtime/group.rs` 与 `strategy/` 中散户 `arrival_rate`、机构计划复审间隔 `due` 是否假设 `ticks_per_day = 15300`。
     - 在 1 分钟/tick 下，按 `scale = 15300 / ticks_per_day` 合理调整每 tick 的活跃抽样/单笔触发密度（保持单日总换手率处于合理区间，不因 tick 数变少 60 倍而变成死水一潭）。
  3. **时钟与分时聚合校验**：
     - 确认 `observation_civil_instant` 与 `MinuteBarFact` 在 `ticks_per_day = 255` 时每 1 tick 精确落入 1 个分钟槽，无越界或空洞错误。

#### 4.5 Runtime 集成、快照视图与三宿主边界

- **Runtime 集成（`packages/engine/src/runtime/`）**：
  - 在 `World` / `Group` 架构中，为 `EtfMarketMaker` 与 `StabilizationFund` 分配专属调度入口（在既有 group tick 决策阶段运行，与普通 NPC 策略逻辑解耦，继续通过标准 `desk` 通道提交限价单/撤单，保留并行撮合与 purse 守恒）。
  - 股票费用结算（`runtime/fees.rs` & `config.rs`）：传入证券的 `SecurityCategory`，对 `BroadMarketEtf` 免收印花税。
  - 日终结算：
    - `EtfMarketMaker` 在 ETF 上的持仓日内免 T+1 锁（显式按 `AccountKind::EtfMarketMaker && category == BroadMarketEtf` 放行，其他全部账户与证券严格 T+1）。
    - `StabilizationFund` 日终更新 `anchor_price`（EMA）、清零日预算计数，持仓正常 T+1 解锁。
- **Snapshot / Wire / SaveSlot 扩展**：
  - `Snapshot` 新增可选只读视图：
    - `etf_snapshots: Vec<EtfMarketView>`（`code`, `iopv`, `premium_bp`, `market_maker_inventory`, `hedging_enabled`）
    - `stabilization_view: Option<StabilizationFundView>`（`mode`, `target_code`, `anchor_price`, `cash`, `shares`, `avg_cost`, `daily_buy_amount`, `daily_sell_amount`, `total_buy_amount`, `total_sell_amount`）
  - `SaveSlot` 持久化 `EtfMarketRuntimeState` 与 `StabilizationState`；恢复时严格校验与 `setup` 一致（缺席或不一致显式拒绝）。
  - 重新运行 `ts-rs` 导出，更新 `apps/web/src/types/generated/`，并在 `apps/web-wasm`、`apps/server`、`apps/desktop` 核对编译与透传。

---

### 第二部分：前端（`apps/web` React + Redux）

#### 4.6 开局设置 UI（`NewGameSetupFields.tsx`, `new-game-setup.ts`, `config/defaults.ts`）

- 新增独立草稿状态与校验模块：
  - `apps/web/src/components/etf-stabilization-draft.ts`（纯函数 + 单测）：管理 ETF 开关、做市商参数、平准基金开关与强度预设（温和/标准/强力）、时间粒度预设（1 秒 / 10 秒 / 1 分钟）。
  - `apps/web/src/components/EtfStabilizationSetup.tsx`：
    - **宽基 ETF 与做市商**开关：开启时自动向新局 `stocks` 注入默认宽基 ETF（如 `510300`「全市场宽基ETF」，初始价 `4.00` 元，成份股按其余 5 只股票初始流通市值加权），并可切换“成份股联动对冲”开关。
    - **平准基金（国家队）**开关：开启时默认自动勾选宽基 ETF（若关闭 ETF 则显式提示并联动关闭或说明依赖），提供三档预设（温和 / 标准 / 强力），并用简明文案说明核心行为（“大跌托底、过热减仓、卖完即止、高位不回补”）。
    - **时间步长（Tick 粒度）**选择器：`1 秒/tick（默认）` / `10 秒/tick` / `1 分钟/tick（快节奏）`，显式提示时间缩放属于游戏简化。
- 接入 `NewGameSetupFields.tsx` 与 `applyNewGameDrafts()`，确保开局固化进 `SessionSetup`。

#### 4.7 交易终端与观测 UI

1. **证券列表与标识（`security-browser-model.ts`, `StockList`）**：
   - 展示 `510300`「全市场宽基ETF」，附带 `ETF` 标签徽标，与个股清晰区分。
2. **ETF 盘口与净值栏（`DesktopTerminal.tsx` / 个股详情头）**：
   - 当选中证券为 ETF 时，在盘口上方展示：**参考净值 (IOPV)**、**折溢价率（红正绿负或按大 A 习惯标注）**、**免印花税**提示。
3. **下单费用预估（`trade-input.ts`, `QuickTradingPanel.tsx`）**：
   - 卖出 ETF 时，前端预估费用同步按免印花税计算（与引擎结算一致，防止预估与实际成交偏差）。
4. **平准基金状态卡片（`StabilizationStatusPanel.tsx`）**：
   - 仅在本局启用平准基金时展示（可置于市场概览区或运行日志面板中）。
   - 显示当前状态徽章（`静默观望` / `托底买入中` / `过热降温中` / `库存已空`）、锚定基准价、平准基金剩余现金储备、当前持仓与成本、当日/累计净买入额。

---

## 5. 分阶段 TDD 实施计划

严格遵循“红测试 → 最小实现 → 重构 → 多核并行验证 → 语义与 diff 自查”节奏：

| 阶段 | 范围 | 核心 TDD 测试用例 |
|---|---|---|
| **M1** | 引擎证券类别、代码校验、ETF 免印花税、IOPV 定点计算、`SessionSetup` 校验 | 1) `510xxx`/`159xxx` 与 `BroadMarketEtf` 双向校验；2) ETF 卖出印花税恒为 0；3) 多成份股加权 IOPV 定点计算与无浮点误差；4) 非法权重和/非法平准阈值显式拒单 |
| **M2** | `EtfMarketMaker` 账户隔离、双边报价、库存倾斜、成份股联动对冲、ETF 做市商日内回转 | 1) 做市商不走普通 NPC 决策；2) 成份股上涨推动 IOPV 上移后做市商自动上移双边报价；3) 资金与股份守恒（零凭空印钱）；4) 联动对冲在大额 ETF 买盘后传导买压至成份股 |
| **M3** | `StabilizationFund` 账户隔离、三态滞回状态机、Archive 序列化与恢复 | 1) 暴跌触发 `Support` 分批托底；2) 过热触发 `CoolDown` 分批减仓；3) **单只权重股连板 + 其他股下跌**时不误触发；4) **连续暴涨卖空库存后**自然停止、绝不裸空；5) **高位横盘零持仓时**绝不回补接盘；6) 日终存档恢复后状态与行为完全一致 |
| **M4** | 分钟级 Tick（`255 ticks/day`）校准与回归 | 1) 15 tick 开盘窗口（10 申报 + 5 静默）+ 3 tick 收盘竞价阶段精确切分；2) `MinuteBarFact` 分钟墙钟对齐；3) 短 tick 下 NPC 成交活性非零且不爆炸 |
| **M5** | 三宿主接线（WASM / Server / Desktop）、`ts-rs` 类型导出、Web 前端 UI 与 E2E | 1) `new-game-setup` 草稿校验与开局固化测试；2) ETF 卖出预估免印花税测试；3) IOPV/折溢价与平准基金状态组件单测；4) 全量 Rust + Web 测试 + WASM 构建验证 + `docs/trading-rules.md` 与 ADR 更新 |

---

## 6. 待用户确认的 3 个关键设计点（实现前拍板）

1. **ETF 最小变动价位**：真实 A 股 ETF 为 `0.001` 元，本引擎 `Money` 底层为 `0.01` 元（分）。是否确认沿用 `0.01` 元并在 `docs/trading-rules.md` 登记为显式游戏简化？（推荐：沿用 `0.01` 元，避免重构全引擎金额类型。）
2. **平准基金操作载体**：开启平准基金时，是否强制/默认以宽基 ETF 为操作载体（依赖 ETF 开关），并通过做市商的成份股联动对冲传导至大盘？（推荐：是，既贴合真实汇金模式，又天然规避单只连板股抽干筹码问题。）
3. **平准基金信息可见度**：在常规交易界面中，平准基金的当前状态与买卖金额是**直接对玩家公开展示**（增强玩法反馈，类似策略面板），还是仅在“运行日志与调试”中查看？（推荐：在市场概览给出轻量状态指示器如“平准基金：托底中 / 观望”，详细现金与成本放调试/详情折叠区。）
