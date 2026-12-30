# R35 复验

研究树 nx/r35-src 从 R34 的 c9dd6ef48 继续。临时探针按 R31–R34 的固定底稿 c49cddcd5 装配。生产代码没有进入本轮差异。保留相邻 astra-r34 的 personal、exit_fixed 和 remember 原始局，供回归对账。实际先用 1 bp 版，随后加入剂量和价格笼子开关。control 用后版重放前版 combo 的全部 14 局。两版各过 16 项探针测试。以下重建使用最后一版。

## 仅在全新目录重建

从研究树根执行。目录已存在时 mkdir 会拒绝覆盖。现有结果复验直接使用下一节。

```bash
set -euo pipefail
export H="$PWD/agents/market-flow/choice/r35"
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r35
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
mkdir "$R"
mkdir "$R"/{log,run,tmp}
git worktree add --detach "$R/probe" c49cddcd5
bash "$H/lab/prepare.sh"
timeout -k1 9 bash "$H/lab/verify.sh"
R35_CAGE=0 R35_UNIT=1 H="$H/../r31" bash "$H/../r31/lab/build.sh"
bash "$H/lab/run.sh"
bash "$H/lab/extra.sh"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/lab/measure.py" "$R" "$R/final"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/lab/shocks.py" "$R" "$R/final" "$R/final"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/zeros/silence.py" "$R" "$R/zeros-output" "$R/tmp/zeros-summary"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/zeros/wide.py" "$R" "$R/wide-zeros" "$R/wide.csv"
flock "$R/lock" timeout -k1 100 /usr/bin/python3 -B "$H/gallery/gallery.py" "$R" "$R/gallery"
```

[开关矩阵](batch.sh)显式指定所有实验开关。每局进程隔离，先跑 14 路名册，再按 56、70、42、56、28 路分批，互斥执行。Cargo 16 路，engine 16 线程，64 个代码生成单元。最后一批观察到 28 个探针进程各 7 线程。各批共用批内 294 秒进程树期限。复算每批 14 路，四条专项复查并行共 56 路。

## 使用已有原始局

```bash
set -euo pipefail
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r35
export H="$PWD/agents/market-flow/choice/r35"
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
work=$(mktemp -d "$TMPDIR/verify-XXXXXXXX")
timeout -k1 9 bash "$H/lab/check.sh"
flock "$R/lock" timeout -k1 294 bash "$H/lab/recheck.sh"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/lab/measure.py" "$R" "$work/all"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/lab/shocks.py" "$R" "$work/all" "$work/all"
diff -r "$R/final" "$work/all"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/zeros/wide.py" "$R" "$work/wide" "$work/wide.csv"
diff -r "$R/wide-zeros" "$work/wide"
cmp "$H/results/wide.csv" "$work/wide.csv"
```

[measure.py](measure.py)核对当时本人可得的财报、分时与日表、公开逐笔、同户成交和匹配价格。base 对 personal、combo 对 control 还复查计划和交易回执。两次完整复算的七张表逐字节相同。分股票日的 daily.csv 另存于缓存 final 目录。其余市场表在[研究归档](../results/)。[shocks.py](shocks.py)将相邻跳价按主动订单号拆开。peaks.csv 每局仅取绝对值最大的一次达标跳价，没有达标事件的局不列行。move 为有符号 bp，prior 和 price 为分，qty 为股。wide.csv 来自补充归因，独立于七张市场表。

短测 45 项 Python、29 个 Rust 用例。机构和做 T 的 13 个用例开关各跑一次，共 42 次 Rust 执行。图廊另见[离线复验](../gallery/README.md)。未运行全仓回归。
