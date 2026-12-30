set -eu
export PROBE="$R/sell/probe"
for v in "$@"; do
  export D="$R/$v"
  mkdir -p "$D"
  case "$v" in sell) export R24_SELL=both;; *) export R24_SELL="$v";; esac
  if [[ $v != uniform ]]; then
    ln -s "$B/arm-17" "$D/arm-16"
    ln -s "$B/arm-317" "$D/arm-316"
  fi
  echo "$(date -Is) 启动 $v，54 路模拟，24 路核对"
  cd "$H/../r20/probe"
  flock "$R/lock" timeout -k1 294 bash batch.sh 17 317 > "$D/batch.log" 2>&1
  tail -1 "$D/batch.log"
  if [[ $v == uniform ]]; then
    flock "$R/lock" timeout -k1 294 bash -ec 'cd "$D"; find arm-17 arm-317 -type f \( -name "*.csv" -o -name "*.minute" -o -name "*.plans" \) -print0 | xargs -0 -P24 -n1 bash -c '\''cmp "$0" "$B/$0"'\''; test "$(find arm-17 arm-317 -type f|wc -l)" -eq 216'
    echo "全部 54 局基线一致"
  else
    flock "$R/lock" timeout -k1 294 python3 -B "$H/../r20/metrics/metrics.py" "$D" >"$D/metrics.log" 2>&1
    flock "$R/lock" timeout -k1 294 python3 -B "$P/risk/risk.py" "$D" >"$D/risk.log" 2>&1
    grep 'code=all' "$D/metrics.log" | tail -2
    tail -1 "$D/risk.log"
  fi
done
