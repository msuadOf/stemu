set -euo pipefail
H="$H/../r36" bash "$H/../r36/lab/prepare.sh"
cd "$R/probe"
for part in intent tech shock;do
    git apply "$H/$part/$part.patch"
done
git apply "$H/tech/style.patch"
