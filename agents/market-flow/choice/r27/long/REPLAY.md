# 复核 000812 的八条高价路径

仅研究 Real 模式种子 2001 的 000812，600610 初始价格为 200 元，000812 同比例缩放为 75.50 元。每版一次 40 日连续模拟。八条路径从同一套开局状态独立演化，不能把多天截面当成独立重复实验。八版的首日收盘持仓减实际买入再加实际卖出，必须逐户恢复为相同的开局持仓。带 New 后缀的版本另与 J27 原始记录一致。

| 基线 | 调整做 T 低吸数量后的版本 | 基线含义 |
|---|---|---|
| both | baseNew | R25 精细等待与买价重评组合 |
| learn | learnNew | R25 组合加 R26 退出学习 |
| main | mainNew | 本地 main |
| visible | visibleNew | main 加 R26 首笔前可见价风控 |

## 复验

在本目录执行。只使用标准库和仓库现有工具。参数依次为八版轨迹的共同目录和待创建的输出目录，后者不得已存在。每版目录下需有 2001.csv、2001.minute 和 2001.log。八进程并行，每个进程独立解析一版。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r27
export TMPDIR="$R/long-tmp"
mkdir -p "$TMPDIR"
timeout -k1 9 bash -ec 'python3 -B -m unittest test_stress & a=$!; ruff check --no-cache . & b=$!; wait "$a"; wait "$b"'
flock "$R/lock" timeout -k1 294 python3 -B stress.py "$R/long" "$R/long-check"
```

## 三张表的口径

依据 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md)，先按成交买腿判断做 T 动机。复用 [R26 受理与成交](../../r26/concentration.py)和[日线、盘口与交割](../../r26/tail/REPLAY.md)，同户做 T 买入自成交、同一账户同股同一拍重复受理、成交大于受理、成交与交割量价不齐均报错。金额和价格单位为分，数量为股，百分比后缀为 pct。分母为零的比例留空，实际成交为零仍记录 0。

- days.csv 每版 40 行。每行保留当天盘口和收盘、全体机构做 T 买单、最大买方和 512 号的受理、实际买入、收盘总持仓。mine 开头的列指 512 号。机构数量、订单量和成交量不混用。
- markets.csv 按第 1–40、21–25、26–39 和 26–40 日分别汇总。窗口有重叠，不可相加。origin 为窗口前收盘，首日用 75.50 元，drawdown_pct 按此价和后续收盘滚动峰值计算最大收盘回撤。up 和 down 按各日收盘对前收判断。收平或上涨中断连跌。无成交日中断连续触跌，收平但盘中曾在跌停价成交仍计触跌。streak 指最长连续触跌日数，no_bid_ticket_streak 专指最长连续没有机构做 T 买单受理的日数。触跌要求跌停价实际成交。missing_bid 为 237 个连续竞价分钟里拍末缺买一的次数，bid60 指同半日连续至少 60 分钟末缺买一的股票日，frozen60 还要求这段时间完全无成交。拍末样本不代表拍内始终无买单。two 是同分钟内既有异户主动买又有异户主动卖的分钟数。
- owners.csv 每版列出 25 户及合计。opening、holding20 为开局和第 20 日收盘持股。early 和 middle 分别统计第 1–20 日和第 21–25 日的做 T 买入、计划买入与全部卖出。tickets、accepted、filled、active、passive、auction 仅统计第 26–39 日做 T 买腿，分别表示受理笔数、受理股数、实际成交股数及其中主动、被动、集合竞价各自的成交股数。avg_size 为受理量除以受理笔数，fill_pct 为成交量除以受理量。T 与 P 分别统计做 T 和方向计划实际买入股数，eligible 为两者之和。做 T 包括低吸和窄幅报价，成交动机无法仅由价格反推。

buyers 为窗口内至少一次做 T 实际买入的机构数。leader 为累计做 T 买入最多者，并列以加号相连。top_pct 和 share512_pct 按全体机构同期做 T 实买股数计算，分母不含方向性买入。hhi 为逐户做 T 实买份额平方之和，范围 0 至 1，越接近 1 越集中。若没有机构做 T 实买，则最大买方、份额与 hhi 均为空。

## 区分退出和风险

- owners.csv 的 next_sold、sold_final 和 end_qty 只跟踪第 26–39 日新增买入，分别为下一交易日退出、到第 40 日退出及未售的股数。按 [R25 成本与隔夜归属](../../r25/loss/REPLAY.md)逐户冲销更早的新增批次，初始底仓最后冲销。FIFO 是估算归属的规则。真实交割只证明卖出数量。min_next、max_next、min_exit 和 max_exit 为逐户 T+1 限制下可以归属至新增批次的上下界，之后加总，另一户的卖出不得计入。all_sales 统计第 26–40 日的全部真实卖出，可能来自更早的批次。
- end_pnl 按第 40 日收盘估计该窗口剩余库存浮盈亏，lifetime_pnl 加上该批次已售含费损益，lifetime_bp 按整个批次含费支出计算。第 40 日新买无法观测次日，另以 bought_through40、pnl_through40、open_pnl_through40 报告把这一天也计入后的累计买入、已售加未售损益及未售浮盈亏。
- holding25 和 holding40 为两日收盘实际总库存。position_pnl 为该股第 40 日持仓市值减第 25 日持仓市值，再加期间实际卖出净额、减期间实际买入含费成本。它计入此前持仓在第 26–40 日的市值变动，与新增批次损益有重叠，不能相加。无成交日沿用行情收盘，收盘估值不代表按此价可卖。此项只看该股交易和持仓，未统计其他股票、分红或资金收益。
