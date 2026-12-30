# R29 双价分时复核

以 [R20 的五股 Real 探针](../../r20/probe/probe.rs)、[ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 的成交腿语义与 [R26 盘口口径](../../r26/tail/REPLAY.md) 为基础。这里只读模拟输出，不改变交易制度或决策。所有统计均不使用 T+1 盈亏、个人收益、未售盈亏作为筛选条件。

## 输入与复验

先按 [R29 实验](../experiments/) 生成 trial 下四组原始日线和分钟表、metrics-results 的 metrics.csv 与 metrics_seeds.csv，以及 tail 的 groups.csv 与 seeds.csv。arm-16、316 是主线，arm-17、317 是候选。R26 的 both、learn 在此依次代表左组和右组，不表示使用了退出学习。原价和 200 元为两套初始价格，基准股 600610 分别为 7.55 和 200.00 元，另外四股也按相同比例缩放。

从本目录运行。输出目录必须尚未创建。普通短测、格式检查和长验收分开，长验收用 24 路进程按独立组别和种子并发重算。所有临时文件位于缓存目录。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r29
export TMPDIR="$R/metric-tmp"
mkdir -p "$TMPDIR"
timeout -k1 9 bash -ec '
    /usr/bin/python3 -B -m unittest test_market test_idle & a=$!
    ruff check --no-cache . & b=$!
    ruff format --check --no-cache . & c=$!
    wait "$a"
    wait "$b"
    wait "$c"
'
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B market.py "$R/trial" "$TMPDIR/replay"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B idle.py "$R/trial" "$TMPDIR/replay/alerts.csv" "$TMPDIR/replay/idle.csv"
diff -r results "$TMPDIR/replay"
```

## 指标

- [market.csv](results/market.csv) 是每档的全体、逐股及逐种子合计。qty 为全日股数。two 是连续竞价同拍既有异户主动买又有异户主动卖的分钟数，no_two 是整天无任何双向分钟的股票日数。开收盘集合竞价计入日量，但没有连续竞价主动方向。zero 是无成交连续竞价分钟，no_trade 统计包括开收盘的全天零量。touch 和 upper 分别在当日有跌停价、涨停价成交时计数。
- missing_bid 和 both_missing 是连续竞价分钟末缺买一和双边均空的次数，无法推断拍内是否曾有报价。每个股票日 237 个连续竞价拍，full_gap 统计 237 个拍末都没有买一的股票日。bid60 为同一半天至少连续 60 拍末无买一的股票日，frozen60 还要求该段没有成交。每个股票日各指标至多计一次。第 136 拍午后重新累计，不拼接两个半天。
- 跨股 CV 对 5 只股票各自的双向分钟合计计算总体标准差与均值之比。整档先按股汇总所有 27 种子再计算，另给出每个种子内五股的 CV。零均值记为缺值，单股无跨股 CV。低 CV 可能源于五股都缺少交易，且不同种子的偏离可能互相抵消，必须结合双向总量和逐种子分布解读。
- [paired.csv](results/paired.csv) 按同价同种子计算候选减主线，less、same、more 是减、平、增的个数，na 是缺少可比值的个数。median_delta 是先配对再求中位数。median_main 与 median_ask 分别在两个版本内求中位数。
- [transitions.csv](results/transitions.csv) 按同种子、同股、同日同时检查冻结、零成交、全天缺买与触跌。new、lost、kept 分别为仅候选、仅主线、两版都出现的股票日数。[alerts.csv](results/alerts.csv) 给出两版任一命中上述情形的股票日。各类可重叠，不能直接相加。版本间路径独立演化，新增和消失只描述相同日期、证券和种子的状态变化。
- [idle.csv](results/idle.csv) 覆盖所有零成交股票日。minutes、both、one 依次为连续竞价拍数、拍末同时有买卖一、拍末价差恰好一分的拍数。gap_sum 为双边拍价差合计，单位分。B、S 为全天买卖申报笔数，B_qty、S_qty 是对应股数，continuous_B、continuous_S 仅计连续竞价。T、P、R、H 开头的字段分别按机构做 T、机构计划、散户、游资区分连续竞价申报笔数。申报取探针的 O/Submitted，可能包含同拍拒单，无法据此证明某笔成功入簿或保留至拍末。逐日校验 O 无成交，分钟表齐备且与 alerts 对应的缺买次数一致。
