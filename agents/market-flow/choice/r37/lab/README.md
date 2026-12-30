# R37 复算与重建

研究树从 4ae6f81a7 分出。遵循 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 的买卖腿语义，主动方向另取连续竞价 Execution.side。沿用 [R35 价格与账户夹具](../../r35/lab/README.md) 与 [R36](../../r36/lab/README.md) 装配。每个版本、价档与种子一个进程。所有候选都是研究补丁，未接入生产存档和读档，未运行全仓回归。

## 数据分层

- [batch.sh](batch.sh) 明确覆盖所有策略开关。R36_SCORE=1 只增加 B36 诊断，其他 R36 行为开关在基准关闭。每组 Real 500 散户、25 机构、6 游资，ETF 和平准关闭。base 的价格笼子为关，其余主组开启。cage_wide10 提高散户调度频率并使用 10 bp 报价单位。两档用 600610 的初始昨收指代。未变更交易所规则，继承游戏现有简化。
- [首批七种子](seeds)和[追加七种子](confirm)分开运行，旧例 2001 和 2004 只用于行为追踪与确认旧版本，三者不能混算。主表 15 组、210 局，包括 6 组核心对照、wait_adapt、t_queue、3 组游资、2 组风险卖价、2 组 RSI 假设。第二批 7 组、98 局。另有 replica 14 局、旧例 40 局和 42 局重跑。不把重复局当作新证据。
- [analyze.py](analyze.py) 使用 R35 同一套量价、财报、日表、分钟和逐笔核验。保留同股同日同半日的前后两笔，记录 ≥100 bp 的全部跳价，核对数量、主动方向、送达前的盘口和价格。只有组内至少有一次向下 ≥100 bp，才可从截取表确定最大跌幅，缺少证据即报错。R35 的 base、combo 旧种子对照不适用本轮，改由 R36 旧局重放及同组 replica 作证。新种子的 R36 首成核对沿用双腿对账和拒单终态，跳过无对应键的 R35 历史参考行。
- [results.py](results.py) 要求分钟、逐单与反手表的种子集合完全相同，逐种子的分子、分母加总须等于市场表。changes.csv 的 down、same、up 只是七个种子的指标变化方向。相邻两档不解释为同一历史路径。所有文件价格列为分，振幅和价差为 bp，比例列为百分数。
- [history_check.py](history_check.py) 复核 .csv、.plans、.minute 及 O、L、R31、X32、F31、N31、J31 序列。并行交易部 N31/J31 按股稳定分组，保留同股顺序。paths.csv 中 down 计收跌日，run 为最长连跌，max_draw_bp 从首日昨收起算收盘最大回撤。

## 从现有日志复验

在研究树根目录执行。每一长批独占锁，timeout 在拿到锁之后开始计时。普通短测 9 秒整组上限。以下复算不需要重新编译。专项脚本分别见[意图记忆](../intent/README.md)、[首次复核](../follow/README.md)、[技术分](../tech/README.md)、[开局](../history/README.md)、[风险卖价](../shock/README.md)、[做 T](../trade/README.md)、[游资](../hot/README.md)及[图廊](../gallery/README.md)。

```bash
set -euo pipefail
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r37
export H="$PWD/agents/market-flow/choice/r37" TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
work=$(mktemp -d "$TMPDIR/check-XXXXXXXX")
bash "$H/lab/main.sh" "$work/main"
diff -rq "$R/all" "$work/main"
R37_SAMPLE=confirm R="$R/confirm" flock "$R/lock" timeout -k1 294 bash "$H/lab/evaluate.sh" "$work/confirm" base cage_wide10 wait_budget intent_hold tech_div combo cost_combo
diff -rq "$R/confirm/all" "$work/confirm"
```

## 冷启动

仅在没有缓存时用全新 R 根目录，不能覆盖已有局。完整旧局比较要相邻的 astra-r36 缓存。装配与短测需要 probe 工作树，归档后可按以下步骤从头重建。最后的 gallery.py 只选取主六组与 wait_adapt。

```bash
set -euo pipefail
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r37
export H="$PWD/agents/market-flow/choice/r37" TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
mkdir "$R"
mkdir "$R"/{tmp,log,run}
cp "$H/lab/seeds" "$R/log/seeds"
git worktree add --detach "$R/probe" c49cddcd5
bash "$H/lab/prepare.sh"
timeout -k1 9 bash "$H/lab/verify.sh"
bash "$H/lab/build.sh"
timeout -k1 9 bash "$H/lab/check.sh"
bash "$H/lab/run.sh"
bash "$H/lab/retry.sh"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/lab/history_check.py" "$R" replay
bash "$H/lab/main.sh" "$R/all"
bash "$H/lab/confirm.sh"
for name in final fill summary.csv; do ln -s "$R/all/$name" "$R/$name"; done
flock "$R/lock" timeout -k1 150 /usr/bin/python3 -B "$H/gallery/gallery.py" "$R" "$R/gallery" "$R/all"
```

首次实跑分三次编译，主六组使用 intent 和 tech，第二版增加 shock，第三版仅为两组 style 新增 RSI 解释。冷启动脚本一次装配全部补丁。Cargo 离线 16 路，engine 编译 16 线程、64 个代码生成单元。实际批次主样本为 84、70、42、28 路，旧例 40 路，重跑 42 路，追加组因主机有其他计算负载分成 56、42 路。第三批在子进程全部正常退出后，外层脚本因运行期间更新导致读取尾部出错。保留原日志，用固定脚本重新执行三组并比较输出。

实际重跑 42 局与第一次逐局一致。另有 20 局与 R36 中同种子、同价档、同开关的旧样本完全一致，详见[重放计数](../results/replay-old.csv)。本轮只新增研究脚本、补丁及归档，核对了原始主线无引擎改动。复核阶段独立重算主六组全部 2,488,500 个股票分钟，另抽取 12 个最大下跌所在局核对首次复评、逐笔跳价和首成分母。

最终短测 70 项 Python、17 项 Rust 通过，三次候选探针构建各 16 项测试通过。Ruff 通过，所有研究补丁从干净底稿重装后逐字节一致。主样本 210 局全表两次从同一批原始日志生成，逐字节相同。图廊实际采用主六组加 wait_adapt 的预览汇总，14 行和最终主表逐字节一致。已完成两档视口的断网验收。追加组 98 局另做一次全组逐笔复算，未重复模拟。追加路径单独取自 confirm 根，首次短命令因读盘到达 9 秒被终止，在同一时限内重试成功。

```bash
mkdir "$work/cross"
R37_SAMPLE=confirm timeout -k1 9 /usr/bin/python3 -B "$H/lab/history_check.py" "$R/confirm" "$work/cross" base cage_wide10 wait_budget intent_hold tech_div combo cost_combo
cmp "$work/cross/paths.csv" "$H/results/confirm-paths.csv"
```
