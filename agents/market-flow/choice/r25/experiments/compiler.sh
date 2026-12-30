#!/bin/bash
set -eu
if [[ " $* " == *" --crate-name engine "* ]]; then
    echo "买价重评实验使用 16 线程，64 个代码生成单元" >&2
    exec "$@" -Zthreads=16 -Ccodegen-units=64
fi
exec "$@"
