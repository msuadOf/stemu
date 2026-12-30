# R30 个人估值区间的最近端点实验

[edge.patch](edge.patch) 是独立编译的研究变体，仅改 [fundamental_range_signal](../../../../../packages/engine/src/plans/candidates/signals.rs) 中区间外的参考价。有效区间为 [L, H]，个人所见最新成交价为 P，三者单位均为分。区间内含两端仍给 0 分。P < L 时用 L，P > H 时用 H。继续以 P 为分母，先将相对偏差换成 bp 并按半偶规则取最近整数，再按 2,000 bp 归一化并裁到 ±10,000。金额校验、不可用原因、合成权重、估值本身、保护价计算、订单与撮合均未修改。机构与散户共用该评分函数，只有本人使用且具有可用基本面估值时才可能改变其评分。

[ADR-0016](../../../../../docs/decisions/0016-fundamental-factor-model.md) 对接的[原计划](../../../../../docs/superpowers/plans/2026-09-10-company-information-npc-intentions.md) 在 K5a 明定区间外采用中点。原来的 [golden 测试](../../../../../packages/engine/tests/plan_allocation/gold/scoring.rs) 保持原样。其样例在本实验中基本面分会从 5,000 改成 4,500，按原权重合成后从 2,000 改成 1,650。研究补丁不能直接作为现行契约下的生产修复。

## 短测

先在未打补丁的源码副本运行 [boundary.rs](boundary.rs)，3 项通过，5 项按预期失败。补丁后 8 项全部通过。包含原价种子 2008 的 002156 真实观察，价格从 2,667 分到 2,666 分，个人区间 [1,147, 2,666] 分。新分量从 −20 变为 0，原法从 −10,000 变为 0。测试还覆盖上下界、远端点不变性、现价分母、半偶、正负截断、倒置与非正区间、溢出和缺估值。未改变或跳过任何引擎测试断言。

在本目录、未应用补丁的研究工作树中执行。需要已有 R30 smoke 构建提供 Money、ValuationOutcome 与其他辅助类型，使用相同版本的 rustc。脚本在缓存副本单独编译真实 signals.rs、types.rs，每组 8 线程，不修改工作区。第一条预期以 Rust 测试失败码 101 退出，第二条应成功。

```bash
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r30
timeout -k1 9 bash check.sh base
timeout -k1 9 bash check.sh edge
```

## 研究对照

在干净的 901f37521 实验树依次应用 value/matched.patch 与 edge/edge.patch，另存可执行文件。见 [构建脚本](../experiments/build.sh) 的 edge 分支。该补丁本身不加环境开关。原价与原价基线配对。要测同尺度高价，两个可执行文件均设 R30_VALUE=matched，再比较中点与最近端点。若保留旧高价，两边均设 R30_VALUE=main。按各自相同价档、种子、规模与交易日对照。不能拿使用不同估值尺度的两条路径归因于端点选择。

本目录仅提供研究源码与短测。完整模拟与分时验收归入 R30 总实验。没有改动 A 股交易制度、企业经营或 strategy/simple。
