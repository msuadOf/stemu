# 原价、旧高价、同尺度高价，分别只替换超出个人估值范围时的参考点。
set -euo pipefail
: "${R:?需要实验根目录}" "${H:?需要研究脚本路径}"
export PROBE="$R/run/edge"
[[ -x $PROBE ]] || { echo "缺少端点探针 $PROBE" >&2; exit 1; }
stats=${R30_STATS:-"$H/stats"}
test -s "$stats/recount.py"
for path in base/arm-16 base/arm-316 value/arm-317;do test -s "$R/$path/2001.minute";done
cd "$H/../r20/probe"
for name in edge matched-edge;do
    export D="$R/$name"
    mkdir "$D"
    ln -s "$R/base/arm-16" "$D/arm-16"
    if [[ $name == edge ]];then
        ln -s "$R/base/arm-316" "$D/arm-316"
        export R30_VALUE=main
        arms=(17 317)
    else
        ln -s "$R/edge/arm-17" "$D/arm-17"
        ln -s "$R/value/arm-317" "$D/arm-316"
        export R30_VALUE=matched
        arms=(317)
    fi
    echo "$(date -Is) $name 每组 27 路 ${arms[*]}"
    flock "$R/lock" timeout -k1 294 bash batch.sh "${arms[@]}" > "$D/batch.log" 2>&1
done
for name in edge matched-edge;do
    D="$R/$name"
    echo "$(date -Is) $name 24 路复算"
    flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/../r20/metrics/metrics.py" "$D" > "$D/metrics.log" 2>&1
    flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/../r26/tail/tail.py" matrix "$D" "$D/tail" > "$D/tail.log" 2>&1
    flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$stats/recount.py" "$D" "$D/verified" "$name" > "$D/check.log" 2>&1
    touch "$D/done"
done
