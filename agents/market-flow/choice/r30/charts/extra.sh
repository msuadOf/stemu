# 在原图廊完成后追加补充页。只修改原入口中的一条链接，保留四组全部数据包。
set -eu
: "${R:?请指定 R30 数据根目录}" "${NODE_PATH:?请指定仓库中的 Playwright 路径}"
cd "$(dirname "$0")"
export TMPDIR="$R/gallery-tmp"
mkdir -p "$TMPDIR"
case "${1:?请指定 build、publish 或 verify}" in
    build)
        echo "$(date -Is) 补充分时 24 路打包，六组逐日对账"
        flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B extra.py build "$R"
        ;;
    publish)
        echo "$(date -Is) 挂接补充页与原图廊"
        timeout -k1 9 /usr/bin/python3 -B extra.py publish "$R"
        ;;
    verify)
        echo "$(date -Is) Chromium 三页并发，两个数据页各 12 路复核"
        flock "$R/lock" timeout -k1 294 node verify_extra.cjs "$R/gallery"
        ;;
    *) echo "未知任务 $1" >&2;exit 1;;
esac
