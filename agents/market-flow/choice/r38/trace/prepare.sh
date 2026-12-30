# 仅开启四处实际做 T 报价的分支日志。避免全量输出观察和跳过明细。
set -euo pipefail
file=${1:?需要装配后的 runtime/group.rs}
prefix='if gap { eprintln!("TO34,{tick},{stock_idx},{who},'
for branch in rise dip ask bid; do
    if [[ $(grep -Fc "$prefix$branch," "$file") != 1 ]]; then
        echo "做 T 报价分支不唯一或已装配 $branch" >&2
        exit 1
    fi
done
test "$(grep -Fc "$prefix" "$file")" = 4
sed -i 's/if gap { eprintln!("TO34,/{ eprintln!("TO34,/' "$file"
