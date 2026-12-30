# 用四棵独立工作树复原探针。正文中的步骤必须顺序执行，不能在主线或归档树执行。
set -euo pipefail
: "${R:?需要本次复跑的绝对缓存目录}" "${H:?需要研究目录}"
stage=${1:?需要构建阶段}
case "$stage" in
    base|combined|second|isolate) tree="$R/replay-src";;
    ask) tree="$R/ask-probe-src";;
    edge) tree="$R/edge-probe-src";;
    stress) tree="$R/stress-src";;
    *) echo "未知构建阶段 $stage" >&2; exit 1;;
esac
if [[ "$PWD" != "$tree" || ! -f .git || "$(git rev-parse --show-toplevel)" != "$tree" ||
    "$(git rev-parse HEAD)" != 901f37521ab4cca29bf4daef63bcac487a6cda96 ]]; then
    echo "请在基于 901f37521 的独立工作树 $tree 下执行" >&2
    exit 1
fi
[[ $# == 1 || ( $# == 2 && $2 == --prepare-only ) ]] || { echo "无效选项" >&2; exit 1; }
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
out="$R/run/$stage"
flags=(--cfg r20_fixed)
if [[ $stage == base ]]; then out="$R/base/probe"; flags=(); fi
if [[ $# == 1 && ( -e $out || -e $out-test ) ]];then echo "已有探针 $out" >&2; exit 1;fi
mkdir -p "$R/run" "$R/base" "$R/tmp"
case "$stage" in
    base|stress|edge|ask)
        [[ -z "$(git status --porcelain -- packages/engine agents/market-flow/choice/r20/probe)" ]] ||
            { echo "起始树有改动" >&2; exit 1; };;
esac
case "$stage" in
    base) ;;
    edge)
        git apply "$H/value/matched.patch"
        git apply "$H/edge/edge.patch";;
    ask)
        /usr/bin/python3 -B "$H/experiments/prepare.py" "$R/tmp/patch"
        git apply "$R/tmp/patch/action.patch"
        git apply "$R/tmp/patch/permute.patch"
        # R29 的 enabled 仅控制 A29 调试输出。沿用本轮的同义诊断开关。
        sed 's/if enabled {/if crate::strategy::r30_quotes() {/' "$H/../r29/experiments/ask.patch" | git apply -
        ;;
    combined)
        mkdir "$R/tmp/patch"
        cp "$H"/{quotes,trend,value}/*.patch "$R/tmp/patch/"
        /usr/bin/python3 -B "$H/experiments/prepare.py" "$R/tmp/patch";;
    second)
        git apply "$R/tmp/patch/action.patch"
        git apply "$R/tmp/patch/permute.patch";;
    isolate) /usr/bin/python3 -B "$H/isolate/focus.py";;
    stress)
        for p in r24/experiments/sell r25/experiments/decay r26/experiments/learn r27/experiments/budget r28/experiments/risk;do
            git apply "$H/../$p.patch"
        done
        git apply "$H/value/value.patch"
        git apply "$H/../r29/plans/plan.patch";;
esac
if [[ $# == 2 ]];then exit 0;fi
export RUSTC_BOOTSTRAP=1 RUSTFLAGS='-Zthreads=8 -Ccodegen-units=32' RUSTC_WRAPPER="$H/../r25/experiments/compiler.sh"
export CARGO_INCREMENTAL=0 TS_RS_LARGE_INT=number CARGO_PROFILE_TEST_DEBUG=0
if [[ $stage == stress ]];then
    export CARGO_TARGET_DIR="$R/stress-target"
    sed 's/-Ccodegen-units=64$/-Ccodegen-units=64 -Copt-level=0/' "$RUSTC_WRAPPER" > "$R/tmp/fastwrap"
    chmod +x "$R/tmp/fastwrap"
    export RUSTC_WRAPPER="$R/tmp/fastwrap"
fi
echo "$(date -Is) $stage 构建 16 路，engine 16 线程、64 个代码生成单元"
flock "$R/lock" timeout -k1 294 cargo build -p engine --locked --offline -j16 --lib --profile smoke --features simulation-diagnostics
cd agents/market-flow/choice/r20/probe
flock "$R/lock" timeout -k1 180 bash link.sh "$CARGO_TARGET_DIR/smoke" "$out" "${flags[@]}"
