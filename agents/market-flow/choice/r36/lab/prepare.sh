set -euo pipefail
H="$H/../r35" bash "$H/../r35/lab/prepare.sh"
cd "$R/probe"
for part in flip wait trade hot inst;do
    patch="$H/$part/$part.patch"
    if [[ $part == trade ]];then
        # 散户和做 T 各自有等待模块，限定做 T 模块名以免重名。
        sed 's/r36_wait/r36_t_wait/g' "$patch" | git apply
    else
        git apply "$patch"
    fi
done
for part in wait trade; do git apply "$H/$part/split.patch";done
git apply "$H/wait/budget.patch"
