set -euo pipefail
export R38_RETAIL=500 R38_FLOAT=small R38_QUEUE=0 R38_GUARD=0 R38_AUCTION=0
H="$H/../r37" bash "$H/../r37/lab/build.sh" "$@"
