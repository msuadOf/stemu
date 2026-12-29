# 在当前实验目录运行。调用方用共享时限监督，编译与单测各自不超过九秒。
set -eu
: "${D:?需要缓存根目录}"
input=${1:?缺少双账户输入目录}
out=${2:?缺少结果目录}
mkdir "$out"
timeout -k1 9 rustc --edition 2021 --test role_summary.rs -o "$out/test" &
t=$!
timeout -k1 9 rustc --edition 2021 role_summary.rs -o "$out/read" &
r=$!
rc=0
wait "$t" || rc=1
wait "$r" || rc=1
(( rc==0 )) || exit 1
timeout -k1 9 "$out/test" --test-threads 2
timeout -k1 9 "$out/read" "$input" "$out"
