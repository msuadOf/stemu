# R21 游资换向时避免同户成交

基于本地 `af4e2bbfc`，引擎修复提交 `38ec872d0`。只调整 Real 游资决策层和对应诊断来源。保留 [ADR-0032](../../../../../docs/decisions/0032-session-ingress-receipt-order.md) 的入口顺序和 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 的买卖腿语义。没有修改撮合、撤单窗口、涨跌停、交割、手续费、T+1 或存档。ETF、平准基金和企业经营均关闭。

## 复现与修复

- 旧版 Real 仅用机构 `chain_params` 判定是否登记 `own_limits`。游资缺这一参数，初始挂单和 `AcceptedBatch` 都没有进入本人的价格记录。动量追买检查在途数量并可撤低价买单，但深套自救买入、顺势卖出和反转策略都未统一检查本人反向在簿限价。
- 原价 93 笔同户成交里，9 笔是新买单吃旧卖单，共 35,600 股，84 笔是新卖单打旧买单，共 401,900 股。200 元组对应 1 笔 3,900 股和 24 笔 179,034 股。118 笔的两腿来自不同拍，买卖方均为游资。原价组种子 13 的 300260 占 374,600 股。
- 两种游资当前每股每次决策只选一个方向。利用现有组内受理、终结、部分成交、初始挂单恢复和回滚路径跟踪本人限价。连续竞价只定向撤回同股同户会与新限价交叉的反向单，主单和垫单共享撤单去重集合。新单原价原量进入普通验资、验股和路由。共用同一股票的 FIFO，旧单若已先被别人吃掉，照常处理撤空回执。
- 撤单与下新单不原子。没有提前使用撤单可能释放的资产，若新单后来因资金、可卖量或价格笼子被拒，已撤旧单不会自动恢复。非连续竞价阶段不假定可以撤单，限价退到本人最优反向单前一档，若日涨跌停范围内没有安全价位就等待。即使在开盘早期可撤窗口也采用这一保守策略。策略层按现有固定限价和单方向决策成立，若将来游资引入同股同拍双向策略，还要协调同拍新单。
- 诊断将两类游资都能触发的 `HotConflictCancel` 与原有动量撤低买单区分。两条路径都检查当拍真实观察、身份及股票，原动量路径仍不接受反转观察。

## 同拍成交复核

[原版逐笔](results/base.csv)和[修复逐笔](results/fix.csv)从两个版本的真实 GameSession 重放种子 13 第 8 日第 222 至 225 拍，只保留 300260 的游资申报、主动撤单与全体成交腿。字段依次为日内拍号、事件、账户、订单、申报方向、股数、申报动机。两个成交腿是同一成交的两侧。

- 第 222 拍两版一致。526 户卖 6,100 股，与 48 户成交 2,400 股，还余 3,700 股。528 户另挂卖单 4,600 股。
- 第 223 拍原版 526 户自救买 36,700 股，先打到本人余单，又向 528 户买 4,600 股。修复后，526、528 同为 Momentum 且都换向，两户各自撤掉本人剩余卖单，分别仍申报买 36,700 股、27,700 股。这一拍原来的外部 4,600 股也消失了，因为对方主动撤了单。
- 第 225 拍修复版 526 户先撤本人卖单 6,100 股，仍报买 36,700 股，与 491 户和 479 户分别成交 700 和 100 股。该例验证在簿外部卖盘仍可成交，不能推断全市场异户成交量必然维持不变。

## 同种子市场结果

[逐笔分户核验](results/audit.csv)、[行情汇总](results/metrics.csv)和[同种子配对方向](results/metrics_pairs.csv)均按同一价格组内修复前后比较。每组 3,375 个股票日，双向分钟要求异户主动买、主动卖均发生，CV 度量五股双向分钟数的离散程度。触板按当日真实成交计。

| 指标 | 原价修前 | 原价修后 | 200 元修前 | 200 元修后 |
|---|---:|---:|---:|---:|
| 同户成交笔数 | 93 | 0 | 25 | 0 |
| 同户成交股数 | 437,500 | 0 | 182,934 | 0 |
| 游资参与的异户成交股数 | 19,768,032 | 19,126,374 | 11,753,708 | 11,581,008 |
| 全市场成交股数 | 1,280,847,615 | 1,275,007,041 | 994,020,793 | 993,532,659 |
| 全天零成交股票日 | 3 | 5 | 46 | 46 |
| 连续竞价零成交分钟占比 | 61.847% | 62.040% | 70.084% | 70.087% |
| 双向分钟 | 33,488 | 33,305 | 31,311 | 31,306 |
| CV | 0.13638 | 0.13380 | 0.25211 | 0.25179 |
| 触涨 / 触跌 | 13 / 7 | 13 / 9 | 0 / 2 | 0 / 2 |
| 机构占款万元 / 双向分钟 | 19.057 | 19.302 | 550.411 | 550.547 |
| 机构占款元 / 换手 bp | 15,682 | 15,939 | 545,523 | 545,737 |
| 机构次日退出比例 | 9.693% | 9.633% | 6.611% | 6.612% |

只有基线出现同户成交的六局日线和分时文件发生变化，原价为 13、89、2001、2010，200 元为 2001、2008。其余 48 局两类文件分别逐字节一致。原价新增两个全天零成交股票日，分别是种子 89 的 300260 在 2030-02-07、种子 2001 的 600101 在 2030-02-06。触跌净增加两次也来自种子 89 的 300260。

修复消除了本次样本中的无意同户成交。游资参与异户成交量分别下降 3.25% 和 1.47%，不应表述成流动性整体改善。种子 13 第 8 日 222 至 229 拍，两位动量账户仍会同步交替卖出和自救买入。后续应单独验证交易者是否把本人挂单误当成新出现的外部承接，并研究上次自救是否真正吸引异户买盘。此次未调策略信号、频率、价格路径或筹码归属。

## 验证与边界

- TDD 红证为游资恢复第 7 号旧卖单后，查找同价反向委托得到 None，预期 Some(7)。修复后验证旧单恢复、终结、回滚、双向限价、同股同户隔离、撤单去重、集合竞价价格边界和独立诊断来源。
- 启用 `simulation-diagnostics` 的 lib 定向测试 56 项通过。测试二进制采用 `--test-threads=12 ::hot_ d3_observed_npc_source intraday_review_tests runtime::decision_tests`，默认特性去掉诊断过滤项，测试进程均限 9 秒。更宽的 `hot_` 过滤也会命中 `snapshot_`。这组基线 115 通过、1 失败，修复版 118 通过、1 失败。相同失败均为 `accepted_retail_observation_dates_a_fixture_buy_and_decays_only_its_influence`，旧 fixture 的当日完成 tick 1900 超出 0..100 范围。未修改原断言。没有运行全仓回归。
- 默认特性 lib 定向测试 54 项通过，`cargo check --offline --locked -p engine -j16 --lib` 通过。Rust 观测探针 16 项通过，逐笔及重放验收 Python 测试 4 项通过，ruff 通过。Cargo 使用 16 路、rustc 8 线程。首轮 smoke 与默认特性测试编译均达到超时限制，保留日志后独立重编通过。每个长批次限定 294 秒以内，54 局模拟并发耗时 178 秒，指标和逐笔核验各用 24 路，两个版本的真实路径重放并发运行。
- 只改策略协调和诊断，对现有交易制度与订单簿价格时间优先没有改动。针对无意自成交建议独立合入，收益和流动性改善不属于此次验证结论。

## 复验

[原有探针](../../r20/probe/README.md)负责跑局和记录行情，[原有指标](../../r20/metrics/README.md)负责逐种子核对初始资产、成交额、分钟、日线、交割及 T+1。使用 27 个种子、每局 25 日、5 股、500 散户、25 机构和 6 游资。200 元组按 600610 的起始价等比例放大初价和散户现金中位数，不代表五只股票都以 200 元开盘。基线复用 R20 完成修复的 17、317 组原始输出，`git diff 57240b8f6 af4e2bbfc` 为空。复验也可以直接从两版独立构建后重跑。

以下在本目录执行，BASE_LIB 和 FIX_LIB 指向启用 `simulation-diagnostics` 的两版 smoke 库目录，LOCK 为该轮共用的长验收锁。

```bash
set -eu
export D=$(mktemp -d /data2/home/baiyifan/.cache/stock_market_game/r21-hot-check.XXXXXXXX)
export TMPDIR="$D/tmp" RUSTC_BOOTSTRAP=1
mkdir "$TMPDIR"
timeout -k1 9 python3 -B -m unittest test_audit
ruff check --no-cache audit.py test_audit.py
(
  cd ../../r20/probe
  bash link.sh "$BASE_LIB" "$D/base"
  bash link.sh "$FIX_LIB" "$D/fix" --cfg r20_fixed
  PROBE="$D/base" flock "$LOCK" timeout -k1 294 bash batch.sh 16 316
  PROBE="$D/fix" flock "$LOCK" timeout -k1 294 bash batch.sh 17 317
)
flock "$LOCK" timeout -k1 294 python3 -B ../../r20/metrics/metrics.py "$D"
flock "$LOCK" timeout -k1 90 python3 -B audit.py "$D" > "$D/audit.csv"
for variant in base fix; do
  if [[ "$variant" == base ]]; then lib="$BASE_LIB"; else lib="$FIX_LIB"; fi
  timeout -k1 85 rustc -Zthreads=8 -Ccodegen-units=16 --edition=2021 -Copt-level=1 \
    -Ldependency="$lib/deps" --extern engine="$lib/libengine.rlib" witness.rs -o "$D/$variant-witness"
done
flock "$LOCK" timeout -k1 160 bash -ec '
  "$D/base-witness" > "$D/base.csv" & a=$!
  "$D/fix-witness" > "$D/fix.csv" & b=$!
  rc=0
  wait "$a" || rc=1
  wait "$b" || rc=1
  exit "$rc"
'
cmp "$D/audit.csv" results/audit.csv
cmp "$D/base.csv" results/base.csv
cmp "$D/fix.csv" results/fix.csv
```

[逐笔核对](audit.py)独立读取每一局的 O 成交事件，先核对同户及市场总股数与分钟汇总一致。own_count 按每次实际撮合计笔数，own_hot、same_tick 分别计双方均为游资和两腿在同一拍申报的同户成交股数。own_buy、own_sell 按主动方区分，other_hot 对至少一方为游资的异户成交每笔只计一次。原价组为 16 → 17，200 元组为 316 → 317。
