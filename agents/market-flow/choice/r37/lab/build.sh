set -euo pipefail
export R37_INTENT=0 R37_TECH=0 R37_SHOCK=0 R37_STYLE=0
H="$H/../r36" bash "$H/../r36/lab/build.sh" "$@"
