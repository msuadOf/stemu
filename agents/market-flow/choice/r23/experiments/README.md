# R23 异质等待复验

在本分支干净的独立工作树运行。两个补丁均为研究代码，使用同一个基准引擎。先应用 [异质等待](heterogeneous.patch)，它已包含 R22 的执行记忆。另一个独立目录在此基础上再应用 [仅风格](style-only.patch)，保留真实学习过程，把决策倍率中的学习输入固定为初值。不能重复应用 R22 补丁。

对照来自 [R22 四组实验](../../r22/experiments/README.md)，目录 B 需要有原始组、metrics-results 和 risk-results。B 中 16、316 是 main，17、317 是统一等待。R23 两次实验均用自己的 16、316 指向旧 17、317，对照不改写。将 R 指向本轮新的缓存目录，使用 Bash。

```bash
set -eu
export B=/data2/home/baiyifan/.cache/stock_market_game/astra-r22/final
export R=$(mktemp -d /data2/home/baiyifan/.cache/stock_market_game/check-r23.XXXXXXXX)
export TMPDIR="$R/tmp" RUSTC_BOOTSTRAP=1 RUSTFLAGS="-Zthreads=8 -Ccodegen-units=32"
mkdir "$TMPDIR"
H="$PWD/agents/market-flow/choice/r23"
P="$H/../r22"
git apply --check "$H/experiments/heterogeneous.patch"
git apply "$H/experiments/heterogeneous.patch"
for variant in inst style; do
  if [ "$variant" = style ]; then
    git apply "$H/experiments/style-only.patch"
  fi
  export D="$R/$variant" CARGO_TARGET_DIR="$R/$variant-target"
  mkdir "$D"
  ln -s "$B/arm-17" "$D/arm-16"
  ln -s "$B/arm-317" "$D/arm-316"
  timeout -k1 294 cargo build -p engine --locked --offline -j16 --lib --profile smoke --features simulation-diagnostics
  (
    cd "$H/../r20/probe"
    bash link.sh "$CARGO_TARGET_DIR/smoke" "$D/probe" --cfg r20_fixed
    PROBE="$D/probe" flock "$R/lock" timeout -k1 294 bash batch.sh 17 317
  )
  flock "$R/lock" timeout -k1 294 python3 -B "$H/../r20/metrics/metrics.py" "$D"
  flock "$R/lock" timeout -k1 294 python3 -B "$P/risk/risk.py" "$D"
done
git apply -R "$H/experiments/style-only.patch"
git apply -R "$H/experiments/heterogeneous.patch"
cd "$H"
export D="$R/inst"
timeout -k1 9 python3 -B -m unittest test_compare test_sync test_clock
timeout -k1 9 python3 -B compare.py "$R" --r22 "$B"
flock "$R/lock" timeout -k1 294 python3 -B sync.py "$D"
flock "$R/lock" timeout -k1 294 python3 -B "$P/trace_memory.py" "$D"
flock "$R/lock" timeout -k1 294 python3 -B learning/learning.py "$D"
flock "$R/lock" timeout -k1 294 python3 -B clock_check.py "$D"
flock "$R/lock" timeout -k1 294 python3 -B compare.py "$R" --gallery
flock "$R/lock" timeout -k1 294 node verify-gallery.cjs "$D/charts"
```

最后一步依赖 Web 工程现有的 Playwright 和 Chromium，需让 NODE_PATH 包含对应 node_modules。完整验收同时打开两页，每页每批解压 12 对股票日，验证交互和内嵌分时与 daily.csv 一致。图廊底层沿用 R22 的 base、memory 字段名，画面中的 R22 统一和 R23 异质分别对应这两列。仅风格组不进入图廊和 Y 学习核对。

[逐单核对](../learning/README.md)列出学习公式和样本边界。[触跌复盘](../fall/README.md)另用 R22 原始两组重放。原始大文件只在缓存中保留。
