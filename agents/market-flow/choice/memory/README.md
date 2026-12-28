# 做 T 和投资计划的跨日损益为何相反

## 结果

复用[上一轮做 T 与计划日内分账](../../loss/ledger/README.md)的 rqfull 七个种子，按种子、账户和证券把 25 个交易日接起来。共 869 条至少申报过一类订单的路径，涵盖 13868 个有委托的账户证券日。这里把期初底仓一直拿到期末作为比较基准，不把它分配给任一策略。

- [按种子汇总](summary.csv)中，341 条路径两种策略均有外部成交。208 条期末增量损益一正一负，其中 186 条做 T 为负、计划为正，22 条相反。两者净成交股数方向相反的 202 条路径里，有 185 条损益相反。其余 139 条路径里只有 23 条损益相反。期末仓位方向本身能解释部分差异，不能据此认定策略错误或学习冲突导致亏损。
- 只加总每个交易日当日新成交的盯市损益，会遗漏此前净成交的市值变化。做 T 有外部成交的 693 条路径中，394 条在补上这项后期末盈亏符号反转。计划为 254/454。这些是相对初始持仓的差额，净卖出后错过上涨也会产生负值。不可把它当作账户净值亏损。
- [路径表](paths.csv)按每日收盘相对初始库存统计。做 T 有 266 条路径进入净增持状态，193 条继续加仓，161 条部分减仓，59 条离开净增持状态，18 条再入。计划分别为 266、224、67、56 和 12 条。同一路径可以经历多个动作。再入不一定是清仓后重买，也不代表同一母单恢复。只有日终净额，无法识别日内往返或主观持仓周期。

## 代码中的共享路径

1. [runtime/group.rs](../../../../packages/engine/src/runtime/group.rs) 的机构成交经历更新按真实账户及证券调用 record_institutional_fill_dated，记录费用和是否清仓，入参没有 InstitutionPlan 或 InstitutionIntraday。[record_institutional_fill](../../../../packages/engine/src/experience/position_transition.rs) 更新同一份 last_buy_price 和 last_buy_order_id。新买单重置 adverse_move_recorded，卖出至实际清仓才清除最近买入。
2. 母单复审和底仓交易都经 institution_behavior_at_price 读取真实账户成本。[assess_institution_behavior](../../../../packages/engine/src/session/institutional_behavior.rs) 使用共享的最近买价判断 adverse_selection_pause。做 T 买入可改变下一次计划复核的参考价，计划买入也可改变做 T 低吸条件。emit_institution_intraday_t0_ops 的 rebound_sale 也读取共享最近买价。以上是静态可达路径，归档分账不能证明某个委托具体因此被阻止。
3. 共享现金、库存、在途订单、T+1 和账户总风险应保留。独立学习可以试验给每类策略单列成交后价差、费用及隔夜库存影响，同时保留真实账户上的总约束。需要区分计划的目标仓位与做 T 尚未回补的数量，避免直接按期末盈亏符号调报价。

## 复算边界

[日线](../../loss/daily.csv.gz)和[分账](../../loss/ledger/rqfull/accounts.csv.gz)均用同一组模拟。每个策略从零增量股数开始。每日损益增量等于当日分账 pnl 加上前一日累计净买股数乘今日收盘与昨日收盘的差额。无委托日没有新增成交，仍逐日盯市。份额为股，金额为分，费用按原默认费率估算且仅扣一次。每个交易日独立用合账成交净现金流及持仓市值复核。没有把分红、送配或底仓成本引入增量账，也不适用于有除权除息调整的样本。负增量是卖出持有的筹码，不能理解为游戏允许裸卖空。

paths 中 t_ 和 p_ 对应做 T 和计划。net 是累计外部净买股数，external 是双向外部成交股数合计，day_sum 是逐日分账损益之和，pnl 包含跨日重估。entry 指累计净买由非正变正，add 为正数继续变大，reduce 为正数回落且仍正，exit 为正数变非正，reentry 是首次 entry 以后的再次进入，long_days 统计收盘累计净买为正的天数。summary 的同名动作列只计发生过该动作的路径数。flip 只计两个非零损益异号。

在本目录运行。前者覆盖两张结果表，后者从已提交输入重算比对。

```bash
timeout 9 python3 -B memory.py
timeout 9 python3 -B -m unittest test_memory
```
