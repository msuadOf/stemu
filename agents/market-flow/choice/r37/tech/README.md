# R37　为什么同一批散户看到了完全相同的技术分

[散户候选分析](../../../../../packages/engine/src/session/decision_chain/retail_analysis.rs)给每个账户调用相同的 [technical_signal](../../../../../packages/engine/src/plans/candidates/signals.rs)。短、长均线之差除以长均线，按 500 bp 对应一万分。RSI14 低于 50 视为超卖，偏离 20 对应一万分。两项各自在正负一万分内截断，再按 7 比 3 合成。账户已有不同的 [AnalysisWeights](../../../../../packages/engine/src/strategy/factory_profiles.rs)，但其中的 technical_bp 只改变技术分在综合评分中的占比。相同的输入自然会产生相同的技术分。这个现象属于模型选择，现有证据不支持以程序错误名义直接合入。

## 两个单变量实验

[tech.patch](tech.patch) 在 R37_TECH=1 时用本人的 trend_bp 和 technical_bp 作为均线、RSI 两项的相对权重。前者代表看重方向，后者作为看重超买超卖的代理。工厂中 Momentum 两者的默认比例为 4500 比 2000，DipBuyer 为 1000 比 1500，账户另有一次性独立采样。权重没有重新抽签。两项都为零时，原有技术诊断仍保留，综合评分忽略技术项。沿用缺项剔除、可用权重归一和半偶舍入。外层综合权重、均线与 RSI 的窗口都不改动。对应 wait_budget → tech_div 和 intent_hold → combo。

[style.patch](style.patch) 是追加探索。在前一实验之上，R37_STYLE=1 且本人 trend_bp 大于 technical_bp 时，RSI 高于 50 解读为强势延续，低于 50 解读为弱势延续。其他人仍按超买、超卖理解，包括二者权重相等的人。均线项不变。对应 tech_div → style 和 combo → style_combo。按个人权重判别允许相同风格的人作不同解读，但接近分界线时会有突变。个人偏好固定，尚未验证市场状态变化时如何切换解释。这两个实验均不改变机构、游资、Simple、企业经营、价格约束、账户资金、持股及撮合规则。

## 固定原始决策重算

以 [R36 的 21 次复核](../../r36/flip/results/case.csv)为输入。高价旧种子 2004、wide10、第 14 日、600101，SMA20 为 308.31 元，SMA60 为 312.84 元，RSI14 为 59。均线 −2900 分和 RSI −4500 分都偏空。基线 13 户全部读到 −3380 分，技术项在 14 次复核中贡献了最大的负分。仅改变相对权重后出现 13 档技术分，介于 −4022 至 −3205。全部 21 次综合分仍然为负，主导项也没有改变。

改变 RSI 的解读后，8 次综合分转正，13 次仍为负，其中技术项主导 4 次，量价项主导 9 次。转正的 8 次来自 4 户，Noise 3 户 7 次、DipBuyer 1 户 1 次。5 名 Momentum 的 8 次技术分虽都提高，综合分依然为负。[逐次计算](results/cases.csv)只替换当次技术分，其余分项、行情和账户状态均固定。综合分转正不能直接换算为新增的委托或成交。重新运行一个完整市场后，其他人的早期行为也会改变，单独列在[旧种子复跑](results/old.csv)中。

## 七个新种子的结果

每档 3,710 个同拍同股抽样组。wait_budget 使用公共技术分，没有组内分歧。加入 tech_div 后，低价组有 98.30% 出现不同技术分，69.06% 同时存在正负分。高价组分别为 96.68% 和 63.83%。限定同一风格，低价 23.78%、高价 22.27% 的组里也有正负两种读法。权重差异确实进入了个人判断。

但在高价组，技术项主导的同股反手占初选买入的比例从 11.29% 降至 8.44%，全部同股反手却从 21.56% 升至 23.46%，七个种子有五个上升。低价则从 17.83% 升至 23.62%，七个种子全部上升。固定 intent_hold 后再开技术权重差异，分别有六个高价种子、全部低价种子的同股反手率上升。按初选次数统计的反手率没有稳定改善。旧高价种子 2004 在 wide10 中复现 21 次初选全部反手，wide_tech 中初选只有 17 次，仍全部反手且全由技术项主导。新种子六个主组均未出现初选至少十次且全部同股反手的股票日，无法据此断言旧问题消失。

## 统计与复现

- [逐种子](results/seeds.csv)与[汇总](results/totals.csv)分离旧样本。每组每价七局，共 25 个交易日 × 5 股 × 7 局。汇总以事件数合并，分母随交易者行为变化。
- T37 每 60 拍抽样，限定技术权重非零且均线、RSI 均有观测。eligible 是至少两位散户观察同股的拍数，跨股票分别计数。sampled 累加人数，distinct 累加各组不同技术分的个数，diverse 计有不同技术分的组，split 要求同组同时存在正分和负分。within_eligible 进一步按风格分组后仍有至少两人，within_mixed 指组内两种趋势偏好都存在，within_split 要求组内技术分同时有正有负。抽样包含候选股，不能解作提交订单。
- R31 与 B36 按局、拍和账户关联。buys 为连续竞价初选买入，same_flip 为其中同一次复核改为卖出同一股的次数，包含 T1Locked。tech_lead 是其中技术项主导，decisive 是去除该项后不再为负，intent 指技术项主导且实际提出卖单。same_flip_pct、tech_lead_pct 的分母都是 buys，与成交后 15 拍同理由转卖的跨时点口径分开。busy_days 是初选买入至少 10 次的股票日，full_reversal 是其中全部反手的股票日。day14 各列仅取第 14 日 600101。
- 在本目录运行下列命令。R 指向已装配 R37 探针并完成模拟的缓存目录，TMPDIR 指向其 tmp 子目录。Rust 测试读取实际探针文件，依次装配 tech.patch、style.patch 后运行。

```bash
timeout -k1 8 bash check.sh
timeout -k1 8 /usr/bin/python3 -B test_analysis.py
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B analysis.py "$R" results
```
