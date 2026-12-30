# 在 9 秒共用进程树期限内调用。使用实际研究补丁里的纯函数。
set -euo pipefail
cd "$(dirname "$0")"
d=$(mktemp -d "${TMPDIR:?}/wait36-XXXXXXXX")
trap 'rm -rf -- "$d"' EXIT
src=packages/engine/src/runtime/group/r36_wait.rs
(cd "$d" && GIT_CEILING_DIRECTORIES="$TMPDIR" git apply --include="$src" -) < wait.patch
(cd "$d" && GIT_CEILING_DIRECTORIES="$TMPDIR" git apply --include="$src" -) < split.patch
cat "$d/$src" tests.rs > "$d/all.rs"
rustc --edition=2021 --test -Ccodegen-units=4 "$d/all.rs" -o "$d/test"
R36_WAIT=1 "$d/test" --test-threads=4
