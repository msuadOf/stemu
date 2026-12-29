# 使用指定 smoke 库分别链接模拟和单元测试，避免污染其他工作树。
set -eu
lib=${1:?需要指定 smoke 目录}
out=${2:?需要指定探针输出路径}
shift 2
export RUSTC_BOOTSTRAP=1
json=("$lib"/deps/libserde_json-*.rlib)
[[ ${#json[@]} == 1 && -s "${json[0]}" ]] || { echo "找不到唯一的 serde_json $lib" >&2; exit 1; }
flags=(-Zthreads=8 --edition=2021 -Ccodegen-units=16 -Copt-level=1 -Ldependency="$lib/deps" --extern serde_json="${json[0]}" --extern engine="$lib/libengine.rlib" "$@")
timeout -k1 80 rustc "${flags[@]}" probe.rs -o "$out" &
a=$!
timeout -k1 80 rustc "${flags[@]}" --test probe.rs -o "$out-test" &
b=$!
rc=0
wait "$a" || rc=1
wait "$b" || rc=1
((rc==0)) || exit 1
timeout -k1 9 "$out-test" --test-threads 8
