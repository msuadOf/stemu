# 高价稳健性检查。左端只换算估值，每个右端再独立改变一个决策。
# 原价组复用已经逐笔核对的轨迹，便于 R20 / R26 四组统计器复算。
set -euo pipefail
: "${R:?需要实验根目录}" "${H:?需要研究脚本路径}"
export R30_VALUE=matched R30_DETAIL=0 R29_TRACE=0 R30_ROSTER=0 PROBE="$R/run/second"
cd "$H/../r20/probe"
for name in trend permute cross; do
    export R30_TREND=main R30_CROSS=main
    case "$name" in
        cross) export R30_CROSS=action;;
        trend) export R30_TREND=split;;
        permute) export R30_TREND=permute;;
    esac
    export D="$R/matched-$name"
    mkdir "$D"
    for a in 16 17; do ln -s "$R/$name/arm-$a" "$D/arm-$a"; done
    ln -s "$R/value/arm-317" "$D/arm-316"
    echo "$(date -Is) 估值换算对照 $name 高价 27 路"
    flock "$R/lock" timeout -k1 294 bash batch.sh 317 > "$D/batch.log" 2>&1
    echo "$(date -Is) $name 24 路复算"
    flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/../r20/metrics/metrics.py" "$D" > "$D/metrics.log" 2>&1
    flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/../r26/tail/tail.py" matrix "$D" "$D/tail" > "$D/tail.log" 2>&1
    stats=${R30_STATS:-"$H/stats"}
    flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$stats/recount.py" "$D" "$D/verified" "matched-$name" > "$D/check.log" 2>&1
    touch "$D/done"
done
