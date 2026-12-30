# 复用现有 smoke 构建提供类型，在缓存副本上对照原公式与研究补丁。
set -euo pipefail
: "${R:?需要 R30 缓存目录}"
H=$(cd "$(dirname "$0")" && pwd)
case ${1:?选择 base 或 edge} in base|edge) ;; *) echo "无效分组 $1" >&2; exit 1;; esac
work=$(mktemp -d "$R/edge-test-XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
export TMPDIR="$work"
cd "$work"
src=packages/engine/src/plans/candidates
mkdir -p "$src"
cp "$H/../../../../../$src/"{signals,types}.rs "$H/boundary.rs" "$src/"
if [[ $1 == edge ]]; then git apply "$H/edge.patch"; fi
target="$R/target/smoke"
errors=("$target"/deps/libthiserror-*.rlib)
if [[ ${#errors[@]} -ne 1 || ! -f ${errors[0]} || ! -f "$target/libengine.rlib" ]]; then
    echo "无法唯一定位 R30 smoke 的 engine 和 thiserror 库，请检查 $target" >&2
    exit 1
fi
rustc --edition=2021 --test "$src/boundary.rs" -L "dependency=$target/deps" \
    --extern "engine=$target/libengine.rlib" --extern "thiserror=${errors[0]}" \
    -Ccodegen-units=8 -o boundary
./boundary --test-threads=8
