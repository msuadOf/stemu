# 集合竞价余量及开盘后单侧缺档

[原始观察表](baseline.csv.gz)沿用 [fpositive 原组与复核组](../../relist/README.md)的 14 个种子，每种子 5 只股票、25 日。档案共 1750 个股票日，每日按买卖两侧各记一行。这里只研究既有引擎日志，未改变交易时段、撮合和价格规则。没有真实 A 股样本。

## 竞价余量与首个连续竞价分钟

- 开盘集合竞价撮合后，348 日双侧有量，1394 日普通单侧缺档，8 日双侧均空。普通单侧缺档中，1032 日缺侧的竞价申报全部成交，362 日该侧没有申报。逐侧申报股数扣除拒绝、撤回和成交后，与开盘撮合后该侧是否还有公开报价一致。
- 这 1394 日中，995 日在第一分钟有缺侧申报，按日志顺序第一笔来自 InstitutionIntraday 的有 672 日，InstitutionPlan 222 日，Retail 101 日。首分钟拍末有 809 日原缺侧可见，前五分钟至少一次拍末可见有 1368 日。原缺侧重现不保证双侧同时可见或持续。
- 首分钟拍末 614 日有普通单侧缺档。585 日开盘竞价后同一侧就已空，27 日该侧此前有量，2 日此前双侧均空。585 日中，399 日首分钟没有同侧提交，186 日该侧新提交共 587400 股全部成交，其中 496500 股主动与其他账户成交。这说明单侧申报可能立即吃掉对手盘，双向被动报价实验应分别检查买卖侧留存。
- 前五分钟普通单侧缺档共 1135 分钟，逐种子与 [此前统计](../../relist/gaps.py)核对。竞价后普通单侧缺档的原缺侧贡献 1052 分钟，其中首分钟仍缺同侧的样本贡献 969 分钟。每次仅能观察拍末，不能断言整分钟都为空。

## PreOpen 为什么有 Submitted 和 Aborted

使用当前实现解释 [ADR-0009](../../../../docs/decisions/0009-call-auction-and-intraday-axis.md) 和[交易规则](../../../../docs/trading-rules.md)中 09:25 至 09:30 的不接受申报窗口。阶段对应本实验分钟档第 11 至 15 拍。它是开盘撮合后、连续竞价前的时段。

1. [group/round.rs](../../../../packages/engine/src/runtime/group/round.rs) 的 run_round 对到期者调用 [evaluate_attention](../../../../packages/engine/src/runtime/decision.rs)，先消耗随机流并重排 next_due。散户观察链 [retail_decision.rs](../../../../packages/engine/src/runtime/group/retail_decision.rs) 可以生成意图。[review_retail_quote](../../../../packages/engine/src/runtime/group.rs) 在同股无在途时先返回 Submit，后面的阶段判定针对已有在途单的复核，因此会有盘前提交尝试。
2. [desk.rs](../../../../packages/engine/src/runtime/desk.rs) 按上一收束点的阶段判断，在 PreOpen 返回 PhaseRejected。reject 退回买单预留现金或卖单股份，发送 Closed 和拒单回执。诊断先记录 Submitted，再记录 Rejected。[session/causal.rs](../../../../packages/engine/src/session/causal.rs) 检查账户、委托号和数量匹配后将拒绝映射为 Terminated 的 Aborted。日志里的尝试不代表成功入簿，不能将其当成竞价残单被撤。第 11 至 15 拍两侧的可见状态与第 10 拍相同。
3. 开盘后继续按个人排期和当时行情决定，拒单本身不转成待执行委托。样本中 18961 笔盘前尝试全部 Aborted，16923 笔来源为 Retail。按种子、日期、股票、方向和账户去重后 16088 组，首分钟同股同向再提交有 1217 组（7.56%），前五分钟有 4500 组（27.97%），全部连续竞价有 13299 组（82.66%）。再提交不保证同一动机、受理或成交。上述 399 个首分钟未提交的缺侧，仅 91 个在 PreOpen 有过尝试。因此盘前拒单最多只直接关联这部分样本。

后续可单独比较保留观察但暂不送单、本人记住未执行意图并在开盘重新评估的差别。保持交易部阶段门禁，不直接重放旧委托。

## 字段与复算

- auction、aborted、withdrawn、matched、residual 为该侧集合竞价股数。initial 取 ordinary、limit、empty、present。ordinary 为无同侧报价且对侧最优未到对应涨跌停价，limit 为无卖方且买一涨停或无买方且卖一跌停，empty 为双侧均空。cause 对应扣减后的结果。
- pre_submitted、pre_aborted、pre_retail 为 PreOpen 笔数。pre_accounts、repeat1、repeat5、repeat_day 为该侧去重账户数，累计窗口截至首分钟、第五分钟、连续竞价最后一分钟。
- first 与 return_minute 分别为连续竞价同侧首次提交、首次有该侧拍末报价的分钟编号，从 1 开始，缺失为空。first_kind 取该侧首次 Submitted 的 motive，无法由此确定首次观察时刻。first_minute_orders 是首分钟提交笔数。first_submitted_qty、first_matched_qty、first_active_external_qty 均为首分钟股数，成交双边各记一份，求市场成交量时不能相加。ordinary5 统计前五分钟该侧普通缺档拍数，first_gap 指首分钟该侧普通缺档。
- 在本目录执行下列命令。D 指向完整逐笔样本所在目录。共 14 个进程，重放批次上限 295 秒。候选实验传入对应的分钟日志，单独输出 CSV。

```bash
timeout 9 python3 -B -m unittest test_opening
set -o pipefail
flock "$D/lock" timeout -k 2 295 python3 -B opening.py "$D"/fpositive-{trace,relcheck}/*.jsonl | cmp - <(gzip -dc baseline.csv.gz)
```
