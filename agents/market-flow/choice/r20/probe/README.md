# R20 双价格计划观测

只在外部读取 `GameSession`。沿用 R18 实验分支 `a28e7affc` 的原始五股、金额缩放、名册和成交归因。
16、316 是基线，17、317 是修复版，编号加 300 表示以 600610 开局价 200 元等比放大价格和散户现金中位数。
基线与修复分别链接对应提交的生产库。无 R18 其他策略和实验接线。两组只用 Real，含 500 散户、25 机构、6 游资。
不启用 ETF、平准基金、企业经营或价格笼子，保留原有涨跌幅、费用、股数、最小变动价位和 T+1。

## 复验

从本目录以 Bash 执行。BASE_LIB 与 FIX_LIB 指向两个独立构建的 smoke 目录，都启用 simulation-diagnostics。
本轮基线使用 `2bc850d64` 的库，已核对该提交与本地 `fac916885` 文件树一致，并逐字节比较了 R18 基线的 108 份日线与分时文件。
使用新缓存目录，禁止在已有组目录上覆盖计算。链接时根据库指定组别，组别与探针标识不一致会拒绝启动。

```bash
set -eu
export D=$(mktemp -d /data2/home/baiyifan/.cache/stock_market_game/check-r20.XXXXXXXX)
export TMPDIR="$D/tmp"
mkdir "$TMPDIR"
timeout -k1 9 python3 -B -m unittest test_plans
ruff check --no-cache plans.py test_plans.py
bash link.sh "$BASE_LIB" "$D/base-probe"
bash link.sh "$FIX_LIB" "$D/fix-probe" --cfg r20_fixed
PROBE="$D/base-probe" flock "$D/lock" timeout -k1 294 bash batch.sh 16 316
PROBE="$D/fix-probe" flock "$D/lock" timeout -k1 294 bash batch.sh 17 317
flock "$D/lock" timeout -k1 150 python3 -B plans.py "$D" "$D/plan-results"
```

每批 54 局并发，每局独立进程、固定种子、25 个交易日。每个种子的 .csv 记录日线，.minute 记录实际分钟成交价量和本拍买卖一档。
.log 沿用 R18 的 I（首日结束时名册）、L（逐日分户分股交割）、A（活跃分钟）、O（受理与成交）、J（计划买入受理）、K（计划买入成交）等。
J、K 使用从 1 开始的全局拍号，O 与 .plans 使用从 1 开始的交易日和日内拍号。

## 计划字段和边界

.plans 按拍末计划投影输出变化行。账户与账户内序号唯一识别计划，stock 是从 0 开始的 StockId。
style 读取账户策略身份。version、side、target、filled、status 为实存字段，held 是账户实际总持股，含其他策略变动。
核实剩余查询与整数检查减法一致。remaining 展示非负未完成量，终止时若累计量超目标则列 0，必须同时看目标与累计量。
Paused 汇总多个暂停原因，Terminated 按终止原因展开。已是终态的计划不会因账户后来另有成交而重复输出。
没有记录拍内的中间版本，也没有补写未变化的拍。

- plans.csv、plans_seeds.csv 分别按组及种子、风格和买卖方向统计。legs 以同一计划的连续同方向为一段，改向计前段 reversed，最后未结束计 open_at_end。
  with_fill 为段末累计成交大于零的段数。fill_shares 是各段最后可见累计量之和，不含同拍改向前可能未投影的额外变化，不替代交割记录。
- forward_after_fill 为相邻变化行同方向升版、前一行已有成交的次数。review_below 要求累计量未增加，现目标小于累计量且为 Cancelled。
  review_equal 要求累计量未增加，目标等于累计量且为 Completed。review_below_or_equal 合并这两类异常迹象。
  它不包含信号撤回但目标仍高于累计量的普通取消、真实成交完成、改向或期限到期。
- same_fill_review 为上述同向升版时累计量增加的次数，timely_fill_reviews 再要求同日直接相邻两拍。
  twice_drop 要求新增量为 q，持股净变化为同向 q，目标减少 q，未完成量减少 2q。twice_shares 汇总这些 q。
  这类现象也可能由独立的持仓目标调整产生，不能单凭快照认定仍有重复扣减。sub_lot_left 为同向升版后仍 Active 且余量 1 至 99 股的次数。
- account510.csv 单列种子 2004 首日 600610 账户 510 在第 190 至 205 拍间的变化，覆盖 13:58 至 14:06 的第 194 至 202 拍。
  比较起始条件相同的两组时，允许交易路径、计划身份和当时持仓发生分化。
