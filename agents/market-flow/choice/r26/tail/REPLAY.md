# 退出学习的盘口与隔夜库存复核

[脚本](tail.py)只读模拟的日线、分钟、逐笔和交割，不将事后数据传回交易者。使用 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 的买卖腿口径和 [R25 的新增库存算法](../../r25/loss/REPLAY.md)。没有改变交易制度或引擎行为。

## 复跑

从本目录执行。R 指向仓库外的 R26 缓存根目录。两个输出目录须不存在，避免混入旧结果。Python 使用标准库，脚本复用同一工作树中的 R20 与 R25 工具。

```bash
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r26
timeout -k1 9 bash -ec 'python3 -B -m unittest test_tail & a=$!; ruff check --no-cache . & b=$!; wait "$b"; wait "$a"'
flock "$R/lock" timeout -k1 294 python3 -B tail.py long "$R/long" "$R/tail-long"
flock "$R/lock" timeout -k1 294 python3 -B tail.py matrix "$R/learn" "$R/tail"
```

- long 用两个进程核验 200 元组 seed 2001 的两条独立 40 日路径。输入为 long/{both,learn}/2001 的 .csv、.minute、.log。
- matrix 用 24 个进程复算 108 局。输入为 learn/arm-{16,17,316,317} 下各 seed 的同名三种文件，以及 [R20 汇总](../../r20/metrics/README.md)产生的 learn/metrics-results/metrics_seeds.csv。16、316 为 R25 组合对照 both，17、317 为退出学习 learn。original 和 200 分别表示原价和 600610 初价 200 元。检查种子、日历、日线与分时量、逐笔与交割，以及 648 个种子分组的成交、次日退出数量和金额。
- 40 日路径不并入 25 日矩阵。金额和价格单位为分，数量为股，百分比列后缀为 pct，收益率另用 bp。分母为零时比例留空。

## 分时指标

每股票日使用第 16–252 拍共 237 个连续竞价分钟，午后从第 136 拍重新计时。two 要求同分钟有主动买和主动卖成交，zero 为无成交分钟。qty、no_trade、touch 分别为含集合竞价的总成交股数、全天无成交股票日、跌停价有成交的股票日。T_all 为全日全部机构做 T 买入成交股数。

- missing_bid 为拍末没有买一的分钟数，由只有卖一的 ask_only 和两边都空的 both_missing 组成。bid60 为同一半日至少连续 60 拍没有买一的股票日，frozen60 还要求这连续 60 拍均无成交。每项每股票日最多记一次。
- starts15 取每半日首次缺买一或有买一后转为缺买一的首拍，要求此时有卖一且同半日剩余至少 15 拍。观察随后的 15 拍，忽略观察窗内的新起点。rebid15 为出现过买一的次数，traded15 为有过成交的次数，两者允许重叠。stalled15 为两者都没有的次数。这里的次数均以观察窗为单位。
- 分钟末截面不能说明拍内一直缺单，也不含买一挂量或多档深度。两个版本各自形成的缺档次数和结构可能不同，恢复比例只能作为路径诊断。

## 结果表

- groups.csv 分价格、股票和窗口。all 含完整 25 个交易日。gap 和 thin 限定同种子同股同日的两版本均在前一日出现过缺买一或连续 60 拍缺买一。fall 限定两版此前三日均有成交且连续收跌，沿用 R25 有次日观察的第 1–24 日样本。窗口可以重叠，不能相加。共同前提有助于配对，但无法让两条资产与价格路径完全相同。
- days 是当前窗口股票日数，events 只统计其中有次日的股票日。lower、T、P、eligible、next_sold 和收益列均基于 events。touch、no_trade 和其他分时列基于 days。次日退出来自同户同股实际卖出成交，先冲销较早的新增隔夜批次，原有底仓最后归属。sold_pct 为次日退出股数占新增买入的比例，sold_bp 仅计次日已售部分的含费收益，total_bp 另按次日收盘价估算未售部分。详细费用和剩余字段见 R25。
- seeds.csv 为全市场逐种子汇总。pairs.csv 的 less、same、more、missing 分别为 learn 相对 both 减少、持平、增加和比例不可比较的种子数。changes.csv 的 new 和 lost 为配对后出现和消失的股票日数。如有任一版本触跌，touches.csv 同时保留两版当天的盘口和成交。
- long.csv 按账户及合计列出 000812 第 26–39 日新增买入批次至第 40 日的退出与浮盈亏。all_sales 为第 26–40 日全部卖出股数，可能包含更早买入的股票。long_days.csv 保留第 1–40 日全体机构和 512 的轨迹。市场列在这两行重复，勿加总。holding、day_sell 为该账户当日总持仓、卖出量，new_T、new_P、next_sold 只对有次日的买入日定义。期末列跟踪各日买入批次，包括第 40 日买入，汇总新增窗口时只用第 26–39 日。期末未售库存按收盘价估值，不保证能以此价退出。
