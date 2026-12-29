# 游资旁路只比较两个 Real 二进制，不参与 Simple 图廊或 12 种子口径。
set -eu
bin=${1:?请指定探针程序}
name=${2:?请指定 hot-base 或 hot-real}
case "$name" in hot-base|hot-real) ;; *) echo "非法游资对照组 $name" >&2; exit 1;; esac
mkdir "$D/$name"
echo "$(date -Is) 游资对照 $name，3 个种子各 2 日，3 路并行"
pids=()
for seed in 7 13 42; do
    "$bin" "$name" "$seed" 2 "$D/$name" > "$D/$name/$seed.log" 2>&1 &
    pids+=($!)
done
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
if ((rc)); then echo "模拟失败，请检查 $D/$name/*.log" >&2; exit 1; fi
if [[ $name == hot-real ]]; then
    for seed in 7 13 42; do
        for ext in csv depth minute ledger flow save; do
            cmp "$D/hot-base/$seed.$ext" "$D/$name/$seed.$ext"
        done
    done
    echo "含 6 游资的 Real 基线与新实现 18 份文件逐字节相同"
fi
