# 复用已逐笔核对的主线历史轨迹。新候选每组 27 路，两档同时执行。
set -eu
export PROBE="$R/base/probe" D="$R/trial" R29_ASK=ask R29_TRACE=0
cd "$H/../r20/probe"
for a in 16 316; do
    ref="$R/../astra-r26/bug/arm-$a"
    test -s "$ref/2001.csv"
    ln -s "$ref" "$D/arm-$a"
done
flock "$R/lock" timeout -k1 294 bash batch.sh 17 317 > "$D/batch.log" 2>&1
tail -2 "$D/batch.log"
echo "$(date -Is) 24 路逐笔和分钟复核"
for key in metrics risk tail; do
    case "$key" in
        metrics) args=("$H/../r20/metrics/metrics.py" "$D");;
        risk) args=("$H/../r22/risk/risk.py" "$D");;
        tail) args=("$H/../r26/tail/tail.py" matrix "$D" "$D/tail");;
    esac
    flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "${args[@]}" > "$D/$key.log" 2>&1
    touch "$D/$key.done"
    echo "$(date -Is) $key 核对完成"
done
