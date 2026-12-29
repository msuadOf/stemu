# 从未修订 79c89d9f9 生成的 base 对照逐文件按原始字节比较，含未重排、未归一化的完整日终存档。
set -eu
(( $# > 0 )) || { echo "请指定比较组，如 base-repeat real" >&2; exit 1; }
pids=()
for s in 7 13 42 89 503 607 709 2001 2002 2003 2004 2005; do
    (
        for ext in csv minute depth flow ledger save; do
            base="$D/base/$s.$ext"
            [[ -s "$base" ]] || { echo "基线文件为空或缺失 $base" >&2; exit 1; }
            for group in "$@"; do
                cmp "$base" "$D/$group/$s.$ext"
            done
        done
    ) &
    pids+=($!)
done
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
if ((rc)); then echo "Real 与基线不一致 $*" >&2; exit 1; fi
echo "基线与 $* 的 12 组种子各 6 项逐字节比较全部通过"
