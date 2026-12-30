# R25 新增买入的次日风险复核

[逐笔核算](exposure.py)只读 [R20 探针](../../r20/probe/README.md)输出，遵循 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 的买卖腿定义。没有变更撮合、费用、可卖量或交易制度。

## 从受理到真实退出

1. 在 O 记录中跳过受理，只累计成交。区分集合竞价及主动买卖三种合法标记。成交买腿上的 T 是 InstitutionIntraday，P 是 InstitutionPlan。买腿可主动或被动。按交易日、机构、证券分别核对买卖双腿的成交股数与成交毛额，与 L 交割不符即停止。
2. 对第 1–24 日每个机构同股日买入批次观察次日。第 25 日参与退出，不作为新买入日。先用当日卖出冲销往日未售新增库存，取非负余量。次日该户该股卖量先扣此余量，正差和本日买量取小得到 next_sold。这与 [R20](../../r20/metrics/README.md) 的逐批新增 FIFO 一致，原有底仓在所有新增隔夜仓之后归属。交割本身不指定冲销批次，更不能把某次卖出认定为交易者主观上结束某笔策略。
3. next_cost 按买入含费成本占比向上取整到分，next_net 按次日实际净卖出收入占比向下取整到分。用独立批次计算与 R20 各种子、各股和全股的 eligible、next_sold、next_cost、next_net 逐项核对。sold_pct 分母为可观察次日的新增买入。sold_bp 分母为归属给次日已售的成本。分母为零留空。
4. open_cost 为同一新增批次的未售成本，mark 为未售数量乘次日收盘价。open_bp 按两者之差除以未售成本，total_bp 把已售净收入与未售市值合并，再减全部含费成本并除以该成本。三种收益均按汇总金额计算，单位 bp。sold_pnl、open_pnl 和 total_pnl 为对应损益，单位分。没有假设未售部分在收盘价能卖出，不扣假设卖出费用。次日没有成交时沿用收盘价并单列 stale_qty。loss_exposure 统计次日未售市值低于该批次剩余成本的股数。
5. T 和 P 只计实际买入股数，T_mark_bp、P_mark_bp 对所有这类买入用次日收盘比原始成交毛额计算价差，不含费用，均为价格风险指标。按同户同股同日仅发生做 T 买入的批次另记 pure_qty、pure_sold、pure_cost、pure_net 和 pure_bp。后三项只覆盖次日实际已售部分。混合买入批次无法从日交割分离准确的动机费用，故不将这类批次纳入 pure 子集。pure 子集存在选择偏差。
6. 同户同股昨日有做 T 买入，昨日收盘低于该户昨日做 T 成交均价，今日再次做 T 买入且均价更低，计一次 cheaper_rows。若同时满足今日做 T 买量超过昨天且两天各自总买入大于总卖出，计一次 add_rows。cheaper_qty、add_qty 为对应今日做 T 成交股数。采用成交毛额交叉相乘判断严格低价，不用四舍五入后的均价。该标准观察连续加仓，不能代替对每张订单实际动机的判断。

## 样本与反事实边界

[逐股矩阵](audit.py)中 arm 17 为原价，317 为 600610 初价 200 元的放大组。每个版本各 27 个种子、25 日、5 股。all 的 events 为所有具有次日的股票日，每个价格和版本共 3,240 个，包含买入为零、当日或次日全天无成交的股票日。lower、no_trade 是这 24 日中的当日触跌、零成交计数。next_lower、next_empty 对应第 2–25 日。因此表中触跌计数不能代替完整 25 日统计。

- fall 于当日开盘前选出此前三个交易日均有成交且连续收跌的股票日。滚动窗口可能重叠。common 限定配对两版都满足这个前提的同种子、股票和日期，分母不会因当天有没有买到、有无触跌、是否反弹或次日是否成交而改变。
- broken 和 next_broken 分别统计当天或次日实际成交最低价严格低于那三个交易日的最低价。无成交不记破位。all 也只在已有连跌的日期计算破位，解读时用 fall 的事件数作分母。次日破位可与当日破位重叠，两者不能相加。
- 表中 left、right 为对照和候选，version 为该行观察对象。groups.csv 为逐股和全市场汇总，signs.csv 为配对种子计数，seeds.csv 为全市场分种子结果。less、same、more 指候选相对对照的方向，未定义收益或退出率记 missing。common 保留日期可比性，但两侧成交历史、资产和价格路径可能已经分化，不能据此推出单笔因果或真实市场发生概率。

## 执行

根目录 R 下四个版本为 uniform、pace、decay、both，均须含 arm-17、arm-317 和 metrics-results/metrics_seeds.csv。前两项分别引用 R22 统一和 R24 仅进度的已验收轨迹。使用新输出目录，脚本拒绝覆盖。可用 --control 仅核验前两组并输出 loss-control。

```bash
cd agents/market-flow/choice/r25/loss
timeout -k1 9 bash -ec 'python3 -B -m unittest test_exposure & a=$!; python3 -B -m unittest test_matrix & b=$!; wait "$a"; wait "$b"'
ruff check --no-cache .
flock "$R/lock" timeout -k1 294 python3 -B audit.py "$R"
```

四组完整核验启动 24 个 worker，结果写入 R 下的 loss 目录。无新增依赖。

## 延长组

[延长核验](follow.py)另外读取 long/{uniform,decay,pace,both}/2001 各自独立的 40 日日线和逐笔。只展示 200 元组的 000812。四个进程并行，前 25 日保留用于更新余额和原有批次，单独跟踪第 26–39 日买入的新增批次。第 40 日买入不纳入新增批次，只反映在实际总持仓中。不得把延长结果与 27 种子矩阵合并。

- long.csv 逐户及全体对比。holding25、holding40 是账户该股第 25、40 日实际收盘数量，包含旧仓。按首日收盘名册倒推开局、逐日核对卖出未超过隔夜持仓。次日退出每个批次只计一次。open_bp 按各自不同的次日收盘价计未售部分的浮动收益。
- sold_final、sold_basis、net_final 累积窗口批次至第 40 日的实际冲销。每次部分冲销沿用同样的按股分摊和取整。end_qty、end_cost 为第 40 日仍未售的这部分新增仓位和剩余含费成本。end_pnl 以期末收盘价估算其浮动损益。lifetime_pnl 还计入此前售出这些批次的实际净收入与成本之差，lifetime_bp 为这组损益对窗口批次全部含费成本之比。它只衡量这段时间的新增仓位，未包括旧仓市值变化。
- long_days.csv 分列第 26–39 日全体和 512 户的逐日批次。holding、day_sell 是当日总持仓和全部卖出股数，不能把卖出旧仓算作新增仓位的退出。所有价格、成本、损益均用分，股数保留零股。

```bash
timeout -k1 9 python3 -B -m unittest test_long
flock "$R/lock" timeout -k1 294 python3 -B follow.py "$R"
```
