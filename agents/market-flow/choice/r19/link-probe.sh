# 使用调用方提供的生产库或原版库，不改变同一份探针的统计口径。
set -eu
lib="${1:?请指定 Cargo target 下的 profile 路径}"
out="${2:?请指定输出程序}"
shift 2
json=("$lib"/deps/libserde_json-*.rlib)
[[ ${#json[@]} == 1 && -s "${json[0]}" ]] || { echo "无法唯一确定 serde_json $lib" >&2; exit 1; }
flags=(-Zthreads=8 --edition 2021 -Ccodegen-units=16 -Copt-level=1 -Ldependency="$lib/deps" --extern engine="$lib/libengine.rlib" --extern serde_json="${json[0]}" "$@")
export RUSTC_BOOTSTRAP=1
timeout -k1 80 rustc "${flags[@]}" probe.rs -o "$out" &
pid=$!
timeout -k1 80 rustc "${flags[@]}" --test probe.rs -o "$out-test"
wait "$pid"
timeout -k1 9 "$out-test" --test-threads 6
