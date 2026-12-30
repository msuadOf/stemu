# R36 实验复验

研究基线 4f5c5a1bc。沿用 R35 从 c49cddcd5 装配的独立探针，所有实验开关见 [batch.sh](batch.sh)。各次运行风险判断、T+1、资产和交易边界仍由原引擎处理。探针仅用于当次连续回放，新增状态未接入生产存档，也没有验证中途回滚恢复。未运行全仓回归。

## 复算现有局

从研究树根运行。main.sh 在指定的空白目录里生成 final、fill、comparison、paths 及 replay.csv。路径对照按同一模拟日、同股、同拍比较有无成交，new_volume 和 lost_volume 是分钟数。peak_draw_bp 从首日昨收开始，以此前收盘最高值为分母。changes.csv 的 down、same、up 计七种子中原始指标下降、持平、上升的个数，不统一解释为好坏。

```bash
set -euo pipefail
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r36
export H="$PWD/agents/market-flow/choice/r36"
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
timeout -k1 9 bash "$H/lab/check.sh"
work=$(mktemp -d "$TMPDIR/compare-XXXXXXXX")
bash "$H/lab/main.sh" "$work"
diff -r "$R/all" "$work"
```

短测为 73 个 Python、28 个 Rust 用例，Rust 含三个开关重复运行共 31 次。装配补丁逐字节一致。最终两次全量复算共用同一批原始日志，逐字节相同。市场、订单、路径、回放各 14 路，最多 56 路，共用 294 秒进程树上限。首次预览时组合的直接父组 pair_t 尚未跑完，未用当时的路径统计。正式两批使用全部父组。评分日志与关闭诊断的基准、等待实验与拆分后重复组核对日线、计划、分钟、逐笔、交割、R31、X32、F31、N31 和 J31。后两类交易部并行输出按股票拆分，保留同股顺序。没有拒单或外量复核时对应序列可为空。

## 仅在尚无 R36 缓存时重建

需相邻 R34 和 R35 的历史局。本轮新增 350 局，其中 42 局复核评分记录、14 局重复检验，另 294 局为新干预。复用历史 70 局。5 批依次为 70、70、70、84、56 路。每批互斥，294 秒硬期限。实跑中分阶段构建，首版等待组关闭反手诊断，第二版增加 T1Locked 的原始分项，后两版增加等待分拆和价差预算。下列命令从最后版本一次重建。Cargo 16 路，engine 16 线程、64 个代码生成单元，四次 R36 构建各有 16 项探针测试。

```bash
set -euo pipefail
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r36
export H="$PWD/agents/market-flow/choice/r36"
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
mkdir "$R"
mkdir "$R"/{tmp,log,run,all}
for v in base bp_offset wide10 cage_wide10 roster; do ln -s "$R/../astra-r35/$v" "$R/$v";done
ln -s "$R/../astra-r34/remember" "$R/remember"
git worktree add --detach "$R/probe" c49cddcd5
bash "$H/lab/prepare.sh"
timeout -k1 9 bash "$H/lab/verify.sh"
bash "$H/lab/build.sh"
for file in run more extra budget;do bash "$H/lab/$file.sh";done
bash "$H/lab/main.sh" "$R/all"
for name in final fill comparison;do ln -s "$R/all/$name" "$R/$name";done
flock "$R/lock" timeout -k1 160 /usr/bin/python3 -B "$H/gallery/gallery.py" "$R" "$R/gallery" "$H/flip/results/case.csv"
```

散户方向、同股等单、机构做 T、减仓及游资的逐单复查命令分别见 [flip](../flip/README.md)、[wait](../wait/README.md)、[trade](../trade/README.md)、[inst](../inst/README.md)、[hot](../hot/README.md)。界面复验见[图廊](../gallery/README.md)。输出根目录内的 all 保存详细表，研究树 results 保存小表。
