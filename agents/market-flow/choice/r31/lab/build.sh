# 在干净的 R31 探针树完成装配后构建。
set -euo pipefail
cd "$R/probe"
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
export RUSTC_BOOTSTRAP=1 RUSTFLAGS='-Zthreads=8 -Ccodegen-units=32' RUSTC_WRAPPER="$H/../r25/experiments/compiler.sh"
export CARGO_INCREMENTAL=0 TS_RS_LARGE_INT=number
echo "$(date -Is) smoke 16 路，engine 16 线程及 64 个代码生成单元"
flock "$R/lock" timeout -k1 294 cargo build -p engine --locked --offline -j16 --lib --profile smoke --features simulation-diagnostics
cd agents/market-flow/choice/r20/probe
flock "$R/lock" timeout -k1 180 bash link.sh "$CARGO_TARGET_DIR/smoke" "$R/run/${1:-probe}"
