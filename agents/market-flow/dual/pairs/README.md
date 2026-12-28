# 机构日内双边挂单观察

在本目录对每分钟一拍的完整逐笔日志运行。每个文件一个种子，最多七个进程。只统计连续竞价申报的 InstitutionIntraday 委托及其连续竞价成交，每个种子、证券一行，跨日求和。开盘申报仅用于识别同主成交另一腿的动机，收盘成交仅补足整单费用分摊的分母，不另计配对。

```bash
timeout 9 python3 -B -m unittest test_pairs
timeout -k 2 295 python3 -B pairs.py "$TRACE"/*.jsonl
```

- orders 为连续竞价提交记录数（包含随后被拒的尝试）。按股票、日期、账户独立维护买卖在途委托和剩余股数。overlap_orders 为曾与对侧余单同时在途的不同订单数。申报当拍立即成交前也可能发生重叠。dual_accounts 为曾重叠的账户证券日数，dual_minutes 为拍末仍双侧有余单的账户证券分钟数。两侧都有委托不能证明一开始就打算成对报价，也不能据此推断原始委托限价或挂在最优档。
- buy_qty、sell_qty 分别为日内委托与其他账户成交的股数。self_trades、self_qty 为同账户买卖且至少一侧为日内委托的成交笔数、股数，每笔只计一次。与[按主动方分类](../../slippage/README.md)的同主统计口径不同。同主成交消耗真实余量，但排除在两腿配对之外。
- 每笔外部成交先按时间顺序匹配此前对侧尚未用掉的外部成交，仅允许匹配此前那笔成交发生时已经在途的本侧委托号。余量只留给当前仍在途的对侧委托号。同日先卖后买和先买后卖均可，分笔成交只消耗配到的数量。新单不能回溯配对早先成交，未配成的单腿当日结束即停止统计。没有额外构造交易，也不推断特定持仓批次。
- paired_accounts 为至少配到一股的账户证券日数，paired_qty 为配对股数（单边计算），等于 positive_qty、flat_qty、negative_qty 之和。spread_cents 为逐段的卖出成交价减买入成交价乘配对股数后相加，单位分。只度量成功配对部分的毛差，不含费用、未配数量的持仓风险和资金占用，不能代表策略净收益。

## 同主方向与费用估算

- self_intraday_plan_qty、self_plan_intraday_qty、self_intraday_intraday_qty 按主动方在前、被动方在后，分别为日内对计划、计划对日内、日内对日内。其他动机组合计入 self_other_qty。四项合计等于 self_qty。
- 仅适用于本次 [五只股票配置](../../../market-emergence/setup.rs) 的 [intraday_trace](../../../../packages/engine/examples/intraday_trace.rs)。配置使用 [GameConfig::proposed_defaults](../../../../packages/engine/src/config.rs)，只关闭价格笼子，未改费率。按双边佣金 0.025%（每单每侧最低 500 分）、卖出印花税 0.05%、双边过户费 0.001% 估算。日志不包含费率和清算回报，不能用于自定义费率或 ETF。未变动交易制度。
- 整张日内委托实际成交金额以分计，含同主成交及该单延续到收盘集合竞价的成交。依 [Money::apply_rate](../../../../packages/engine/src/money.rs) 对各费种按累计成交额与浮点费率的乘积取最近整数分，恰好半分取偶数。依[引擎费用口径](../../../../packages/engine/src/runtime/fees.rs) 每次按累计名义费用减此前实收计算，卖出腿当次实收以当笔成交额封顶，欠额由后续成交补收。无成交不计最低佣金。
- 每张订单的估计实收费用乘以该单已配对的外部成交金额占总成交金额的比例，以精确分数计算，再按最近偶数分规则舍入。买卖单分摊之和为 paired_fee_cents，分别列入 paired_buy_fee_cents 和 paired_sell_fee_cents。paired_after_fee_cents 为已配对毛差减上述费用的估算值。按比例分摊是研究假设，不能替代真实清算或全部持仓的收益计算。

four_orders 计数同一账户同一股票同拍恰好两买两卖的日内申报组。four_both_filled 表示该组买卖各至少有一笔在连续竞价与外部成交，未要求完全成交或成交量相等。four_external_buy、four_external_sell 为该组各侧全部外部成交股数。日志无原始限价，不能仅凭四笔申报验证具体档距。
