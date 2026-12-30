# 从补丁提取实际参与实验的判断，独立检查风险以外的缩量、否决与备选规则。
set -euo pipefail
cd "$(dirname "$0")"
export TMPDIR="${R:?需要 R32 缓存目录}/tmp/keep"
mkdir -p "$TMPDIR"
folder=$(mktemp -d "$TMPDIR/check-XXXXXXXX")
/usr/bin/python3 -B -m unittest test_keep &
a=$!
src=packages/engine/src/behavior/keep.rs
patch="$PWD/keep.patch"
(
    cd "$folder"
    GIT_CEILING_DIRECTORIES="$TMPDIR" git apply --include="$src" "$patch"
    RUSTC_BOOTSTRAP=1 rustc -Zthreads=4 -Ccodegen-units=4 --edition=2021 --test "$src" -o checks
    ./checks --test-threads 4
) &
b=$!
rc=0
wait "$a" || rc=1
wait "$b" || rc=1
exit "$rc"
