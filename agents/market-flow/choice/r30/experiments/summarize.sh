# 输入沿用 R20 四个 arm，统计器均各自创建新结果目录，拒绝覆盖旧表。
set -eu
for v in "$@"; do
    D="$R/$v"
    test -s "$D/arm-317/2001.minute"
    for key in metrics risk tail; do
        case "$key" in
            metrics) args=("$H/../r20/metrics/metrics.py" "$D");;
            risk) args=("$H/../r22/risk/risk.py" "$D");;
            tail) args=("$H/../r26/tail/tail.py" matrix "$D" "$D/tail");;
        esac
        echo "$(date -Is) $v 24 路 $key"
        flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "${args[@]}" > "$D/$key.log" 2>&1
        touch "$D/$key.done"
    done
done
