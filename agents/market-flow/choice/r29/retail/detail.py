"""核对较早判断和最终决定，拆解未到达、止盈顾虑、接刀顾虑与其他无信号。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from retail import Decision, put, write

LABELS = {"fly", "knife", "empty", "arrival", "arrival_short", "style"}


def trace(line):
    marker, t, o, i, action, reason, tag = line.strip().split(",")
    if (
        marker != "R29F"
        or tag not in LABELS
        or (tag != "style" and reason != "NoSignal")
        or (tag == "empty") != (int(i) == -1)
        or not -1 <= int(i) < 5
    ):
        raise ValueError(f"初选记录不一致 {line}")
    return (int(t), int(o)), (int(i), action, reason, tag)


def validate(initial, first, second):
    if not initial or initial.keys() != first.keys() or first != second:
        raise ValueError("初选、最终决策和原始重放不一致")


def read_log(path):
    original, final = {}, {}
    with path.open() as f:
        for line in f:
            if line.startswith("R29F,"):
                put(original, *trace(line))
            elif line.startswith("R29R,"):
                k = tuple(map(int, line.split(",", 3)[1:3]))
                put(final, k, line)
    return original, final


def run(folder):
    variant = folder.name
    old, first = read_log(folder / "trace/2001.log")
    if old:
        raise ValueError("旧重放不应有初选记录")
    initial, second = read_log(folder / "detail/2001.log")
    validate(initial, first, second)
    targets = defaultdict(list)
    with (folder / "trace/windows.csv").open() as f:
        for row in csv.DictReader(f):
            if row["window"] == "upstream":
                targets[int(row["tick"])].append(int(row["stock"]))
    counts = Counter()
    for k, (stock, action, reason, tag) in initial.items():
        d = Decision.read(first[k].strip().split(",")[3:])
        before = (stock, action, reason)
        after = (d.stock, d.action, d.reason)
        if reason in ("PositionRisk", "NoSignal", "LowConfidence") and before != after:
            raise ValueError(f"保留决策被改写 {k} {before} {after}")
        for i in targets[k[0]]:
            counts[
                stock == i, action, reason, tag, d.stock == i, d.action, d.reason
            ] += 1
    print(
        variant,
        "初选与重放核对",
        len(initial),
        "上游窗口观察人次",
        sum(counts.values()),
        flush=True,
    )
    return [
        dict(
            variant=variant,
            initial_here=int(here),
            initial_action=a,
            initial_reason=r,
            tag=tag,
            final_here=int(target),
            final_action=b,
            final_reason=s,
            count=n,
        )
        for (here, a, r, tag, target, b, s), n in sorted(counts.items())
    ]


if __name__ == "__main__":
    root = Path(sys.argv[1])
    out = Path(sys.argv[2])
    with ProcessPoolExecutor(2) as pool:
        results = list(pool.map(run, [root / "base", root / "stress"]))
    write(out, [row for table in results for row in table])
