# 外层 timeout -k1 9。每个目录独立进程，Rust 用四个以上代码生成单元。
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(mktemp -d "$TMPDIR/check-XXXXXXXX")
trap 'rm -rf -- "$out"' EXIT
pids=()
for dir in lab follow history hot intent shock tech trade gallery;do
    (cd "$dir" && /usr/bin/python3 -B -m unittest) >"$out/$dir.py.log" 2>&1 &
    pids+=($!)
done
for dir in intent tech shock;do
    bash "$dir/check.sh" >"$out/$dir.rs.log" 2>&1 &
    pids+=($!)
done
rc=0
for p in "${pids[@]}"; do wait "$p" || rc=1;done
cat "$out"/*.log
exit "$rc"
