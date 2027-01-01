# 量价诊断报告

## 量价与 causal 同批诊断

默认使用 `engine::run_combined_diagnostics` 或 `price_volume_baseline` 示例运行默认模式。
每个 seed 只创建一个 `GameSession` 并步进一次；量价 collector 消费该 session 的权威 `Trade`
receipt，causal collector 读取同一 session 产生的执行事实。两份报告通过同一 `run_id` 配对，来源元数据
记录交易日、tick 数，以及两侧成交笔数、股数、成交额的对账摘要。摘要不替代逐笔事实，也不改变交易。

示例加 `--independent` 会分别运行两个 session。报告明确标记 `independent_sessions`，并为 causal
运行使用不同的 `run_id`；相同 seed 只代表 RNG seed 相同，不代表自由调度下的 Trade/receipt 轨迹相同。
独立模式适用于需要比较两次运行的场景，不能将其结果解释为同批成交的两个视角。

`engine::run_price_volume_baseline` 是策略变更前后的确定性离线回归工具。它只推进游戏 tick，
不读取墙钟、不经过 UI 或 Publisher，也不消耗诊断专用随机数。因此相同 `SessionSetup`、seed
列表和交易日数必须逐字段得到相同报告。

## 运行

```bash
cargo run -p engine --release --features simulation-diagnostics --example price_volume_baseline -- stock-game-save.json 30 1,2,3,4,5
```

输入文件仍是完整存档，但工具只读取其中的 `SessionSetup` 并创建新会话；不会恢复或改写原会话。
seed 顺序会保留在 `runs` 中。所有可能超过 JavaScript 安全整数的 `u64` 都编码为十进制字符串。

## 逐 seed、逐股票指标

- 活跃度：成交日、零成交日、最长连续零成交日、最长连续竞价无成交 tick、日均成交量和日均换手率。
- 日内节奏：集合竞价与连续竞价成交占比，且集合竞价在逐 seed 股票报告中显式分为
  `opening_auction_volume` 与 `closing_auction_volume`；连续竞价按市场时间等分为十个成交量区间。
  09:25–09:30 的盘前静默阶段属于 `auction_ticks` 窗口，但不会归入连续竞价区间；该阶段若出现
  成交，诊断直接报错。
- 价格分布：日收益、均值、标准差、普通收益一阶相关、绝对收益一阶相关、超额峰度、最大回撤。
- 量价关系：成交量与绝对日收益的同期相关。
- 盘口：有双边报价时的中点点差（基点）、每个连续竞价采样的买卖前五档总深度、非空盘口的
  绝对失衡度。
- 委托：进入订单簿的剩余委托数、全部取消数和全部取消 / 接受比。当前 `OrderCanceled` 事件尚未
  区分策略主动撤单、改单与日终自动失效，因此字段明确命名为
  `all_cancellations_including_day_expiry`，不能解释成参与者主动撤单率。该比率也不是全部申报成交率，
  因为立即成交且无剩余的委托不会产生 `OrderAccepted`。
- 散户判断：每个 seed 的 `retail_behavior` 只汇总真实进入 B02/B03 散户判断路径的目标仓位样本，
  包含动作/主要理由计数、完整期望增减股数与经 T+1、库存限制后的可执行增减股数。它明确区分
  “目标仓位”“可执行子单空间”和后续实际委托/成交，不能把目标股数当作成交量。该聚合是 session
  的瞬时诊断缓存，既不进入存档，也不被策略读取或消耗额外随机数。
- 散户执行：`retail_execution` 按真实 order-ID 生命周期跟踪申报尝试、成交、撤销和仍在簿中的股数。
  `Submitted` 表示真实取号后的申报尝试，不等于 `OrderAccepted`；`submitted_shares` 与成交比例分母
  包含这类尝试。stock 层取号后拒绝时，以原股数 `Submitted`、同 ID 的 `Aborted` 闭合尝试，同时
  按 `rejection_reason_counts` 计一次 `Rejected`；两个指标分别描述股数与拒绝次数，不是重复成交。
  group 预校验尚无 desk ID，只计 `Rejected`，不补造 `Submitted`、`Aborted` 或订单身份。
  `aborted_shares` 不属于仍在簿中或已成交的股数；整拍失败不发布任何候选生命周期。
  撤销、未成交挂单分别列出，不能把“无承接/未成交”改写为成交。集合竞价成交、可撤阶段撤单和
  转入连续竞价的余单沿同一订单身份对账。两个默认 Retail Vec 仅在最近一次市场批次成功后替换；
  失败保留前批，成功空 Tick 清空，成功 manual Drain 发布本批事件并清空无新 observe 的 decisions。
- 参与归因：`participant_execution` 只从权威 `Trade` 事件读取 maker 与 taker，并按 `player` 或
  NPC 的具体公开策略档案（例如 `retail_panic`、`institution_deep_value`）统计参与股数。每笔成交会
  在 maker、taker 两端各记一次，因此 `two_sided_participant_shares` 必须精确等于市场逐笔成交量的两倍；
  它不是单边成交量，不能与日 K 成交量直接比较。归因不读取或发布 NPC 私有现金、库存、成本或参数。
- 对账：逐笔 `Trade` 的成交量和成交额必须分别等于权威日 K 累计量额；不一致、缺字段或整数
  溢出均使报告失败。

## 只读全市场账户调试快照

单进程宿主可调用 `Simulation::market_debug_snapshot()` 获取 `MarketDebugSnapshot`（`schema = 1`）：

- 只读导出 `AccountId` 升序的全量账户（玩家与全部 NPC）的 `kind`、`profile`、`cash`（权威
  `Account::cash`，未扣减在途买单预留）与真实 `Position` 字段（`qty`、`sellable`、`t1_locked`、
  `cost_price`、`invested_cents`、`recovered_cents`）。JSON 序列化沿用 `js_safe_u64` 与
  `cents_decimal` 约定。
- 策略内部观察状态通过 `#[non_exhaustive]` 枚举 `StrategyDebugState` 暴露：默认特征下对拥有可用
  个人每股估值条目的账户返回 `Beliefs(Vec<BeliefDebugView>)`，其余返回 `NotExposed`，为后续策略重构
  保留扩展变体空间。
- 严格不改变任何会话状态、随机数或存档内容；`DayEnd` 与 `OnDemand` 仅允许在
  `is_at_pre_open_boundary()` 为真时读取，其余阶段显式返回
  `SessionError::SyncPolicyViolation`（`context[0]`：`1=DayEnd`、`2=OnDemand`），不返回滞后账户。

无定义的统计量使用 `null`，例如全程无成交时的集合竞价占比、没有双边盘口时的点差、常量序列
的相关系数。不能用 0 掩盖“无样本”和“零值”的差异。

## 跨 seed 汇总

`stocks` 保留每只股票的跨 seed 摘要：最小值、P05、P25、中位数、P75、P95、最大值、均值与
均值 95% 区间。分位数使用有序样本的线性插值；区间使用
`mean ± 1.96 × sample_stddev / sqrt(n)`，用途是版本间回归比较，不声称它是经历史数据校准后的
总体置信区间。只有一个 seed 时区间退化为该样本值。

重复 seed 会被拒绝，避免把同一路径伪装成多个独立样本并压窄区间。`extreme_cases` 为每只股票明确保留三类可复现 seed：最高零成交日占比、最大绝对终值收益、最大
回撤。汇总不会替代 `runs` 中的完整逐 seed 数据，避免中位数隐藏失败路径。

## 使用边界

这些指标描述游戏输出，不证明参数符合真实 A 股。2026-09-30 用户确认不使用真实市场数据，
真实市场校准 不在产品范围，不能再列为“等待授权”，也不能用虚拟前史冒充真实数据拟合。
开局前生成虚拟历史，首个游戏交易日起由实际撮合生成运行记录；虚拟输入的统计回归、极端样本
与量额对账仍保留，见 [ADR-0023](decisions/0023-synthetic-history-and-matching-only.md)。
最长无成交指标只在连续竞价阶段累计，并在集合竞价、09:25–09:30
盘前静默和日界重置；集合竞价等待由集合竞价成交占比单独观察。不得把制度性不可成交时间或隔夜
休市误解释为连续竞价流动性中断。
