# 用独立模块核对趋势方向与子单复核，避免测试代码覆盖生产树。
set -euo pipefail
: "${R:?需要 R31 缓存目录}"
cd "$(dirname "$0")"
home="$PWD"
export TMPDIR="$R/tmp/inst" RUSTC_BOOTSTRAP=1
mkdir -p "$TMPDIR"
temp=$(mktemp -d "$TMPDIR/check-XXXXXXXX")
cd "$temp"
git apply --include=packages/engine/src/session/trend30.rs "$home/../../r30/trend/trend.patch"
git apply --include=packages/engine/src/runtime/group/reconsider.rs "$home/inst.patch"
printf '#[path="packages/engine/src/session/trend30.rs"] mod trend30;\n#[path="packages/engine/src/runtime/group/reconsider.rs"] mod reconsider;\n' > modules.rs
rustc -Zthreads=4 -Ccodegen-units=8 --edition=2021 --test modules.rs -o tests &
p=$!
(cd "$home" && /usr/bin/python3 -B -m unittest test_audit) &
q=$!
wait "$p"
wait "$q"
./tests --test-threads 8
