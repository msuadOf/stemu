# R30 实验顺序与复验

本机缓存保留在 /data2/home/baiyifan/.cache/stock_market_game/astra-r30，以下使用 Bash。已有缓存可直接复核，不能在原目录重建矩阵。普通短测分目录并行，长批次共享锁和进程外时限。

```bash
set -euo pipefail
export H="$(git rev-parse --show-toplevel)/agents/market-flow/choice/r30"
export R30_HISTORY=/data2/home/baiyifan/.cache/stock_market_game
export R="$R30_HISTORY/astra-r30"
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
cd "$H"
timeout -k1 9 bash -ec '
pids=()
for d in experiments tape isolate value trend quotes stats charts; do
  (cd "$d" && /usr/bin/python3 -B -m unittest discover -p "test_*.py") & pids+=($!)
done
for f in "$R/base/probe-test" "$R/run/"*-test; do "$f" --test-threads 8 & pids+=($!); done
ruff check --no-cache . & pids+=($!)
ruff format --check --no-cache . & pids+=($!)
rc=0; for p in "${pids[@]}";do wait "$p" || rc=1; done; exit "$rc"'
long_batch() { flock "$R/lock" timeout -k1 294 "$@"; }
long_batch /usr/bin/python3 -B tape/batch.py "$R" original identity stress base review value trend cross permute
for a in 16 316;do long_batch /usr/bin/python3 -B isolate/trial.py "$R" "$a" --verify; done
long_batch /usr/bin/python3 -B isolate/proof.py "$R"
out=$(mktemp -d "$TMPDIR/verify-XXXXXXXX")
long_batch /usr/bin/python3 -B tape/quiet.py "$R" "$out/tape"
long_batch /usr/bin/python3 -B experiments/reentry.py "$R" "$out/reentry"
```

引擎定向验证在无插桩树编译 simulation-diagnostics 的 lib 测试，用 16 线程。原始记录在缓存 log/native 和 log/native-selected。

```bash
cd "$R/src/packages/engine"
timeout -k1 9 "$(cat "$R/tmp/testbin")" --test-threads 16 --skip export_bindings \
'plans::candidates::' 'roots::contrarian::' 'runtime::group::retail_quote_review_tests::' \
'runtime::group::intraday_review_tests::' 'strategy::fundamental::' 'runtime::group::opportunity::' \
'runtime::drive_tests::d3a3_group_first_child_quote_matches_shared_decide_plan_quote'
```

## 空目录重建

沿用上节环境和 long_batch。历史输入只读。主矩阵实跑 270 局，端点另 54 局，同尺度高价另 108 局，共 432 局。R29 ask 的 54 局另行重放。复用的对照、诊断重放和单次干预不另作独立样本。

```bash
cd "$H"
parent=$(mktemp -d "$R30_HISTORY/astra-r30/repeat-XXXXXXXX")
export R="$parent/astra-r30"
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
mkdir -p "$R/tmp" "$R/log"
for n in astra-r28 astra-r29;do ln -s "$R30_HISTORY/$n" "$parent/$n";done
for n in replay-src stress-src edge-probe-src ask-probe-src;do
  git worktree add --detach "$R/$n" 901f37521
done
for stage in base combined second isolate;do
  (cd "$R/replay-src" && bash "$H/experiments/build.sh" "$stage")
done
for stage in stress edge ask;do
  t="$stage-probe-src"; if [[ $stage == stress ]];then t=stress-src;fi
  (cd "$R/$t" && bash "$H/experiments/build.sh" "$stage")
done
unset PROBE
long_batch bash experiments/launch.sh roster base trend
long_batch bash experiments/launch.sh detail base value trend
for v in base value trend;do long_batch bash experiments/launch.sh matrix "$v";done
export PROBE="$R/run/second"
long_batch bash experiments/launch.sh roster permute
long_batch bash experiments/launch.sh detail review cross permute
for v in cross permute;do long_batch bash experiments/launch.sh matrix "$v";done
long_batch bash experiments/stress.sh
bash experiments/summarize.sh value trend cross permute
bash experiments/matched.sh
bash experiments/endpoint.sh
long_batch /usr/bin/python3 -B tape/orders.py "$R" base value trend cross permute
for pair in base:16 base:316 ask:16 ask:316 cross:16 cross:316 value:316;do
  v=${pair%:*}; a=${pair#*:}
  long_batch bash experiments/full.sh "$v" "$a"
  long_batch /usr/bin/python3 -B tape/batch.py "$R" tape "$v" "$a"
done
for a in 16 316;do long_batch /usr/bin/python3 -B isolate/trial.py "$R" "$a"; done
long_batch /usr/bin/python3 -B isolate/proof.py "$R"
long_batch /usr/bin/python3 -B experiments/sensitivity.py "$R" "$R/effects"
```

聚合口径和依赖见[行情复算](../stats/REPLAY.md)、[估值](../value/README.md)、[趋势](../trend/README.md)、[决策](../quotes/README.md)及[图廊](../charts/README.md)。各分析命令应使用新输出目录。旧高价对照与同尺度对照保留不同标签。回补统计中 full_day 排除末日清仓，next_day 截至次日收盘，within_255 表示清仓后 255 拍内，first_eligible 与 first_255 每个账户证券对只计首次符合完整观察期限的清仓。
