#!/usr/bin/env bash
# 用有调试符号的 probe 检查实际撮合路径。一个批次在相同时间上限内并行观察两个 seed。
set -euo pipefail
probe="${1:?请指定带调试符号的 probe 可执行文件}"

check_live_match() {
    set -euo pipefail
    gdb -nx -q -batch -x agents/market-microstructure/gdb-match.py --args "$probe" "$1" small |
        awk -v seed="$1" '
            /^MATCH / {print seed, $0; kinds[$2]++}
            END {exit !(kinds["WAIT"] == 1 && kinds["BUY"] == 1 && kinds["SELL"] == 1)}
        '
}
export probe
export -f check_live_match
echo 'GDB 长验收并发 2，共享 120 秒进程树上限，seed 42 和 7' >&2
printf '%s\n' 42 7 | timeout -k 2 118 xargs -P2 -n1 bash -c "check_live_match \"\$1\"" _
