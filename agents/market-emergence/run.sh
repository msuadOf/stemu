#!/usr/bin/env bash
# 在目标版本的仓库根目录运行本文件，输出写入独立目录，拒绝覆盖旧批次。
set -euo pipefail
: "${CARGO_TARGET_DIR:?请为该版本指定独立的 CARGO_TARGET_DIR}"
src="$(cd "$(dirname "$0")" && pwd)"
out="${1:?缺少本批输出目录}"
mode="${2:?需要 holdout、horizon、small、web、fine、second、form 或 multi}"
case "$mode" in
    holdout) seeds='31 59 89'; lines=126 ;;
    horizon) seeds='42 7 13'; lines=126 ;;
    small) seeds='42 7 13 19 73 101'; lines=16 ;;
    multi) seeds='42'; lines=16 ;;
    web|fine|second|form) seeds='42 7 13'; lines=6 ;;
    *) echo '未知实验规模' >&2; exit 2 ;;
esac
repeat="${seeds%% *}"
probe_mode="$mode"
if [[ "$mode" == holdout ]]; then probe_mode=horizon; fi
mkdir "$out"
echo "编译并发 16，模拟并发至多 7，规模 $mode，seed $seeds，另重复 seed $repeat 核对稳定性" >&2
if [[ "$probe_mode" == horizon || "$mode" == second || "$mode" == form || "$mode" == multi ]]; then
    timeout -k 2 295 cargo build --profile smoke --locked -j16 -p engine
    dep="$CARGO_TARGET_DIR/smoke"
else
    CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_CODEGEN_UNITS=16 timeout -k 2 295 cargo build --locked -j16 -p engine
    dep="$CARGO_TARGET_DIR/debug"
fi
timeout -k 2 295 rustc --edition 2021 -Ccodegen-units=16 -Ldependency="$dep/deps" --extern engine="$dep/libengine.rlib" "$src/probe.rs" -o "$out/probe"
export out mode lines seeds repeat probe_mode
timeout -k 2 295 bash -euo pipefail -c '
    printf "%s\n" $seeds "$repeat-repeat" | xargs -P7 -I{} bash -euc '\''"$out/probe" "${1%%-*}" "$probe_mode" > "$out/$1.csv"'\'' _ {}
    cmp "$out/$repeat.csv" "$out/$repeat-repeat.csv"
    for seed in $seeds; do
        test "$(wc -l < "$out/$seed.csv")" = "$lines"
    done
    echo "$mode" > "$out/complete"
'
