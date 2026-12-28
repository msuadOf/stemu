# 首笔成交的委托来源与开盘缺口

[逐股票日记录](first.csv)使用 07274a49 的 500 人、分钟档、五股、25 交易日基线。每个 seed 独立从完整 [intraday_trace](../market-microstructure/README.md) 读取，不做股票过滤。输入先按 analyze.py 和 control.py 核验。复算示例为 `python3 -B agents/market-flow/first.py < 42.jsonl > 42.csv`，42、7、89 三个进程可并行。

同一股票日的首笔 Trade 按 buy_order 和 sell_order 各自关联原始 Submitted，校验方向、账户、日 K 开盘价和零成交日。reference 为首拍结束时的未成交观察价，单位为分。脚本遇首拍已成交时拒绝采用拍末价。price、tick、phase 和 active 记录首笔成交价、拍、阶段和主动方向，集合竞价主动方向留空，零成交日不填任何成交字段。buy 和 sell 为两腿来源，buy_phase 和 sell_phase 为各自申报阶段。risk_buy 和 risk_sell 是开盘集合竞价中散户 PositionRisk 受理笔数，含同人多笔和未成交单。

| 600101 的 seed | 成交日 | 首笔低于参考价 | 开盘集合竞价有成交 | risk_buy | risk_sell |
|---|---:|---:|---:|---:|---:|
| 42 | 24 | 23 | 9 | 16 | 84 |
| 7 | 25 | 24 | 11 | 18 | 315 |
| 89 | 25 | 25 | 10 | 12 | 320 |

74 个成交日中 72 个首笔已低于参考价。30 个开盘集合竞价有成交的交易日里，29 个首笔两腿都为散户 PositionRisk。44 个连续竞价首笔中，机构底仓为买方的有 41 个，其中 21 个由机构计划主动卖出，16 个由散户 PositionRisk 主动卖出。机构计划和底仓的方向需分开统计。这一现象说明风险意愿值得单独研究，不能由受理笔数判断这些账户的最终卖量或推断因果。
