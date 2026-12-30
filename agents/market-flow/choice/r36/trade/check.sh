# 调用方提供 9 秒进程树期限。
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d "${TMPDIR:?}/queue-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
sed "s/r36_wait/r36_t_wait/g" trade.patch | (cd "$tmp";git apply --include="packages/engine/src/runtime/group/r36_t_wait.rs" -)
(cd "$tmp";git apply --include="packages/engine/src/runtime/group/r36_t_wait.rs" -) < split.patch
cat "$tmp/packages/engine/src/runtime/group/r36_t_wait.rs" tests.rs split_tests.rs > "$tmp/check.rs"
rustc --edition=2021 --test -Ccodegen-units=4 "$tmp/check.rs" -o "$tmp/run"
pids=()
for mode in 0 1 2 3; do
    filter=()
    if ((mode != 2)); then filter=(--exact explicit_switch_distinguishes_experiments); fi
    R36_T="$mode" "$tmp/run" --test-threads=4 "${filter[@]}" >"$tmp/$mode.log" 2>&1 &
    pids+=($!)
done
rc=0
for p in "${pids[@]}"; do wait "$p" || rc=1; done
cat "$tmp"/*.log
exit "$rc"
