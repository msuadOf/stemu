set -euo pipefail
export R36_WAIT=0 R36_SCORE=0 R36_FLIP=0 R36_T=0 R36_HOT=0 R36_INST=0 R35_UNIT=1 R35_CAGE=0
H="$H/../r31" bash "$H/../r31/lab/build.sh" "$@"
