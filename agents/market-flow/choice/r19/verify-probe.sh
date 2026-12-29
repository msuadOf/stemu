# 原版 Simple、Real 对照 R17 缓存；双账户重跑时另比四份新记录。
set -eu
archive=${1:?指定 R17 缓存目录}
: "${D:?指定 R19 缓存目录}"
pids=()
for s in 7 13 42 89 503 607 709 2001 2002 2003 2004 2005; do
    (
        for ext in csv minute depth flow ledger save; do
            for mode in simple real; do
                old="$archive/$mode/$s.$ext"
                [[ -s "$old" ]] || { echo "旧文件不存在或为空 $old" >&2; exit 1; }
                cmp "$old" "$D/$mode/$s.$ext"
            done
        done
        if [[ -d "$D/dual-repeat" ]]; then
            for ext in csv minute depth flow ledger save open active orders accounts; do
                cmp "$D/dual/$s.$ext" "$D/dual-repeat/$s.$ext"
            done
        fi
    ) &
    pids+=($!)
done
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
if ((rc)); then echo "至少一份对照文件不同" >&2; exit 1; fi
echo "旧 Simple 与 Real 每组 12 种子各 6 份对照按字节一致"
if [[ -d "$D/dual-repeat" ]]; then echo "双账户两次 12 种子各 10 份文件按字节一致"; fi
