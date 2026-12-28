# 日内调试流分析

从仓库根目录执行 `python3 agents/market-microstructure/analyze.py --alerts < trace.jsonl`，也可将调试进程的 stdout 直接接到脚本 stdin。只依赖 Python 3.9+ 标准库。每次接收一个 version 1 的完整运行。stdout 每个股票日一条 JSON，日结即刷出。开启 `--alerts` 后，stderr 在进入双侧空簿、连续 5 个交易分钟没有成交、首次封涨、首次失去封涨队列和首次封涨后低价成交时输出定位信息。告警用于选取断点，不改变市场。

脚本按证券核对 tick 的连续性、日终位置和逐笔成交股数与日 K 的一致性。只接受 start 声明的证券、天数、seed 和每日 255 × ticks_per_minute 拍。结束前的结果只可临时观察，收到 end 且脚本成功退出才代表全流通过这些校验。管道使用 `set -o pipefail` 同时检查采集程序是否成功。分析器不校验每一条原始事实的完整性，不能替代成交回执与策略关闭诊断后的对照。

## 指标口径

- 所有价格以分计，数量以股计。日内只在 Continuous 拍末采样盘口。无成交拍也有权重，最后一拍日结清空不参与。空簿分为 both_empty、bid_only、ask_only，双侧齐全时才计算 spread。depth5 与 levels5 按各侧最优起最多五个非空价位统计股数与档数，缺侧计零。gap_ticks 统计这些档内出现大于一分价差的拍数，适用当前所有股票最小报价单位均为一分的探针。
- volume 包括集合竞价，buy、sell 只计连续竞价的真实主动成交，auction 不分主动方。trades 是笔数，qty 是股数。orders_filled 按每拍真实主动方向对应的订单号去重，sweep_orders 是其中成交价至少两档的订单数。max_sweep_levels 记录单笔主动委托最多成交几个不同价位，未成交为 0。order_facts、cancel_facts、quote_facts 统计全日 Submitted、Terminated、Quote 行数，Terminated 包含日终失效等，不能直接解释成主动撤单。
- best_changed_ticks 比较相邻连续竞价拍末的买一、卖一，含单侧出现或消失。best_changed_without_trade_ticks 只描述同拍未成交。active_after 在**后续** 1、5、30 个交易分钟内寻找首次主动成交，分别报 hit、miss 和样本不足的 censored。若窗口没走完但已成交，仍算命中。拍内顺序未用于判定报价变化与成交的因果。no_trade_ticks 与 max_no_trade_ticks 分别为连续竞价无成交拍数和最长连续无成交拍数。
- impact_mean_bp 为每笔有有效双边中价的连续成交，从 before 到当拍拍末的中价变动基点，主动卖出取反。每笔等权，忽略缺侧、锁价、交叉的前置报价，分母为 impact_samples。该观测包含同拍其他事件的影响。每侧前五档总股数每次下降启动一个恢复样本，之后首次回到下降前股数即恢复，允许多个样本重叠。recovered、recovery_mean_ticks 仅统计已恢复的样本，recovery_censored 为连续竞价结束仍未恢复数。不要求恢复到同一价格。
- first_seal_tick 是首次连续竞价拍末买一等于涨停价且无卖盘，first_queue_loss_tick 是其后首次连续竞价拍末失去该状态，first_below_tick 是其后首次低于涨停价成交。post_seal_upper_qty 统计首次封涨拍结束之后的涨停价成交，含再封与收盘竞价。缺事件或无样本的平均数输出 null。

## 委托与首次失去封单

buy_submitted、sell_submitted 和对应的 _qty 按全日 Submitted 计数、加总申报股数，包含重新挂出的委托。它们不是唯一交易者数量，也不反映未通过风控的意向。prior_upper_bid_qty 是首次失去封单前一拍的涨停买一股数。loss_upper_sell_qty 是失去封单当拍在涨停价主动卖出的股数。loss_terminations 是该拍全部 Terminated 的条数，进一步定性需读原始 reason 和 order。三者只在观察到首次失去封单时有值。

连续撮合的 before 取自本次主动委托到簿前，扫多档时多笔成交共用该盘口。impact_mean_bp 会按分笔次数重复计入，不能解释为每笔独立的瞬时冲击。before 的 bid_depth、ask_depth 为整侧股数。查买一排队量请读 tick.bids[0][1]，先检查该侧非空。
