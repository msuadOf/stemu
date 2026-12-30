#!/bin/bash
# 在已生成 R30 观测与矩阵、完成统计复核之后运行。不覆盖既有复核结果。
set -eu
: "${R:?指定 R30 缓存根目录}"
H=$(cd "$(dirname "$0")";pwd)
cd "$H"
export TMPDIR="$R/trend-tmp"
mkdir -p "$TMPDIR"
out=$(mktemp -d "$TMPDIR/review.XXXXXXXX")
lib=${1:-"$R/target/smoke"}
market=${2:-"$H/../stats/results/market.csv"}
echo "复核工作目录 $out"
(
  cd "$out"
  for name in trend permute; do
      git apply --include=packages/engine/src/session/trend30.rs "$H/$name.patch"
  done
  printf '#[path="packages/engine/src/session/trend30.rs"] mod trend30;\n' > test.rs
)
echo "启动 3 路 rustc，8 线程，16 个代码生成单元"
export RUSTC_BOOTSTRAP=1
flags=(-Zthreads=8 --edition=2021 -Ccodegen-units=16 -Copt-level=1)
engine=(-Ldependency="$lib/deps" --extern "engine=$lib/libengine.rlib")
timeout -k1 80 rustc "${flags[@]}" "${engine[@]}" --test opening.rs -o "$out/opening-test" & a=$!
timeout -k1 80 rustc "${flags[@]}" "${engine[@]}" opening.rs -o "$out/opening" & b=$!
timeout -k1 80 rustc "${flags[@]}" --test "$out/test.rs" -o "$out/trend-test" & c=$!
failed=0
for pid in "$a" "$b" "$c";do wait "$pid" || failed=1;done
((failed==0))
export out
timeout -k1 9 bash -ec '
    jobs=()
    for t in test_contrast test_cooldown test_cycles test_full test_groups test_roster; do
        /usr/bin/python3 -B -m unittest "$t" & jobs+=($!)
    done
    "$out/opening-test" --test-threads 3 & jobs+=($!)
    "$out/trend-test" --test-threads 8 & jobs+=($!)
    "$out/opening" > "$out/opening.csv" & jobs+=($!)
    ruff check --no-cache . & jobs+=($!)
    ruff format --no-cache --check . & jobs+=($!)
    failed=0
    for pid in "${jobs[@]}"; do wait "$pid" || failed=1; done
    exit "$failed"
'
echo "名册 12 路、交易明细 5 路、矩阵 20 路、主线全量 14 路，按顺序单批复验"
for mode in roster detail matrix full;do
    if [[ $mode == roster ]]; then
        args=(roster.py "$R/roster")
    elif [[ $mode == full ]];then
        args=(full.py "$R")
    else
        args=(cycles.py "$mode" "$R")
    fi
    flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "${args[@]}" "$out/$mode"
done
timeout -k1 9 bash -ec '
    /usr/bin/python3 -B cooldown.py "$R" "$out/opening.csv" "$out/detail/events.csv" "$out/cooldown.csv" & a=$!
    /usr/bin/python3 -B contrast.py "$out/contrast.csv" "$1" & b=$!
    /usr/bin/python3 -B groups.py "$out/full/episodes.csv" "$out/matrix/all-events.csv" "$out/groups.csv" "$out/pairs.csv" & c=$!
    wait "$a"
    wait "$b"
    wait "$c"
' -- "$market"
for file in opening cooldown contrast groups pairs roster/roster detail/choices detail/events matrix/cycles matrix/seeds full/full; do
    cmp "$out/$file.csv" "results/${file##*/}.csv"
done
