# 机构停止申买时，实际进入了哪个决策分支

本地 b4700a68。只在独立工作树应用 [log.patch](log.patch)，观察 GroupState::chain_quote_children 的真实分支与 record_child_fill 后的完成事件。正式 engine 不输出研究日志。每个种子 25 个交易日、5 股、25 家机构，七份日线与 [rqfull](../../loss/README.md) 的 875 个股票日逐字节一致。

## 先核对本人是否还有买入意图

[上一轮分账](../../loss/ledger/README.md)已识别首小时做 T 净买且同股有计划申买的账户证券日。对照第二小时没有再申买计划的子集。按每次本人报价入口观察，以下每一行都按账户证券日计，互斥且完整。

| 第二小时本人观察到的同股状态 | 做 T 首小时亏损 | 做 T 首小时盈利 |
|---|---:|---:|
| 每次都是买计划，因同户同股有在途子单跳过 | 99 | 85 |
| 每次都是卖计划 | 75 | 1 |
| 每次均无活跃计划 | 55 | 20 |
| 上述状态混合 | 9 | 4 |
| 合计 | 238 | 110 |

两组在这个小时内都没有进入买单预算不足、风险暂停或不利选择暂停的报价分支。75 个始终为卖计划的观察覆盖所有七个种子，其中 40 个在 000812、21 个在 600610。这不证明亏损导致反向决策。首小时也可能已经出现卖计划。需进一步区分观点反转、目标修订与旧计划终止后新开卖计划。

## 逐次评估的口径

- 按种子、交易日、账户、股票、时段保留[各分支计数](decisions.csv.gz)。[汇总](summary.csv)中的 samples、only_ 开头的列、Mixed、Unobserved 按账户证券日计，其余为事件次数。连续竞价第 16 至 75、76 至 135、136 至 252 拍分别为 first、second、later。auction 合并开盘前与收盘竞价时段。
- C 表示本人抵达报价入口，Q 表示一个计划在该次评估的唯一分支。逐次校验 Q 总数与 C 的活跃计划数，按同股计划方向区分买方分支和 SellPlan，没有计划时标为 NoPlan。未到报价入口的时刻不推定原因。NoPlan 不解释计划为何消失，SellPlan 不表示卖出成交。InFlight 不保证整个小时都是同一张委托。
- 所有连续竞价时段合计 189134 次买计划评估。InFlight 141630 次，RiskPressure 31622 次，AdverseSelection 422 次，InsufficientBudget、NoGrant 均为零。上游选股、复审和开仓时也会考虑资金，不能据此排除资金对交易的影响。SubmitCross 表示限价触及观察时可见卖一，真正的主动成交仍须查 [Execution.side](../../loss/dip/README.md)。两个小时分别按账户证券日与分账的计划申买有无双向核对。
- F 单独统计真实子单成交后计划直接变为 Completed 的次数，全时段买方 0、卖方 255。计划修订时的 CompleteNow 和主动终止不计入 F，因此不能推断所有买计划都未完成。成交方向和交易规则沿用 [ADR-0042](../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 及[前轮交易所依据](../../dual/README.md)。研究补丁未改变订单、资产、T+1、费用或随机数调用。

## 复算

从本目录运行归档测试。完整复采须在 b4700a68 的独立工作树根目录执行 git apply agents/market-flow/choice/why/log.patch，按前轮方式用 simulation-diagnostics 和 smoke profile 构建 agents/market-emergence/probe.rs。编译使用 Cargo -j12、rustc 8 线程。PROBE 指向该探针，OUT 为新建目录。标准错误专用于补丁记录，遇到异常行明确失败。以下模拟在独占验收锁下启动，7 个进程共享 295 秒上限。运行前核对并发，完成后逐种子比较基线日线。

```bash
timeout 9 python3 -B -m unittest test_why
timeout 9 python3 -B report.py | cmp - summary.csv
export PROBE OUT
flock "$D/lock" timeout -k 2 295 bash -eu -c '
for seed in 7 13 42 89 503 607 709; do
  "$PROBE" "$seed" horizon >"$OUT/$seed.csv" 2>"$OUT/$seed.log" & pids+=($!)
done
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
exit "$rc"'
timeout 9 python3 -B why.py "$OUT"
```

两次七进程重放生成的压缩分表逐字节一致。研究补丁仅用于该组正常结束的独立模拟，日志自身不参与事务回滚。未验证其他配置或完整回归。

## 卖计划出现的时间

[时序重放](turn.csv)从首小时最后一次计划申买开始，定位之后首次观察到卖计划的时刻。亏损停申组中第二小时每次评估都是卖计划的 75 个账户证券日里，74 个在第一小时就已出现卖计划，间隔中位数 4 拍，21 个在两者之间出现过无计划。只有 6 个第二小时有新的计划卖单申报。这里没有跟踪母单 ID，不能认定是同一母单反向或已卖出，亦不能以首小时结束时的亏损解释更早发生的转向。

这 75 个样本全部来自 505、510、515、520、525。该固定配置的机构从 501 开始依次创建，按 [populate_npcs](../../../../packages/engine/src/session.rs) 的序号和 [StrategyFactory](../../../../packages/engine/src/strategy/factory.rs) 的分配规则，五个账户均为 ActiveTrader。其他配置不能直接套用账户编号。可在本目录用七个进程重放原始日志。

```bash
timeout 9 python3 -B turn.py "$OUT" >turn.csv
timeout 9 python3 -B -m unittest test_turn
```
