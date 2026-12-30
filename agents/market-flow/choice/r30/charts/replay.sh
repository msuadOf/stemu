# 一次只启动一项长验收。批次内按种子、版本或图层并行复核。
set -eu
: "${R:?请指定 R30 数据根目录}" "${NODE_PATH:?请指定已有 Playwright 所在 node_modules}"
cd "$(dirname "$0")"
export TMPDIR="$R/gallery-tmp"
mkdir -p "$TMPDIR"
declare -A titles=(
    [value]='估值同尺度:仅在 200 元档按初始价格换算个人估值。原价档保持相同，用于检验是否误改其他决策。'
    [trend]='独立趋势偏好:ActiveTrader 单独抽取五日趋势的顺势或逆向解释，原有的持仓亏损反应保持不变。'
    [permute]='固定人数重排:每个种子保留 ActiveTrader 的五日逆向人数，在该组内重新分配持有逆向观点的账户。'
    [cross]='方向子单复核:执行节奏为 Normal 的方向计划在排队有竞争、让一档能覆盖全量时，按个人价格保护和当拍信号决定是否撤单，下次观察再报价。'
)
stage=${1:?请传入 detail、collect、index 或 verify}
shift
(( $# > 0 )) || { echo "请至少选择一组实验" >&2; exit 1; }
groups=()
for key in "$@"; do
    case "$key" in value|trend|cross|permute) ;; *) echo "未知实验 $key" >&2; exit 1;; esac
    groups+=("$key:${titles[$key]}")
done
case "$stage" in
    detail|collect)
        for spec in "${groups[@]}"; do
            echo "$(date -Is) $stage ${spec%%:*} 24 路逐笔核对"
            flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B compare.py "$R" "$stage" "$spec"
        done
        ;;
    index)
        echo "$(date -Is) $(( $# + 1 )) 路核对独立日表、极值与典型委托"
        flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B compare.py "$R" index "${groups[@]}"
        ;;
    verify)
        for key in "$@"; do
            echo "$(date -Is) $key 两页并行，各 12 路解包"
            flock "$R/lock" timeout -k1 294 node verify.cjs "$R/gallery" "$key"
        done
        ;;
    *) echo "未知任务 $stage" >&2; exit 1;;
esac
