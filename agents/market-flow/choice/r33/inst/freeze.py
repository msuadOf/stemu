"""单独核查组合高价 2018 的 600101 零成交日，逐拍区分盘口缺席和无人跨价。"""

import csv
import sys
from collections import Counter
from pathlib import Path
from statistics import median

from review import a, check


def book(rows):
    check([int(r["tick"]) for r in rows] == list(range(1, 256)), "缺拍")
    check(all(int(r["qty"]) == 0 for r in rows), "有实成")
    spreads = [
        int(r["ask"]) - int(r["bid"]) for r in rows[15:252] if r["ask"] and r["bid"]
    ]
    check(not spreads or min(spreads) > 0, "连续竞价有交叉报价")
    return dict(two=len(spreads), median_cents=median(spreads) if spreads else None)


def main(root, out):
    path = root / "exit_fixed/arm-316/2018"
    with path.with_suffix(".csv").open() as f:
        bars = [r for r in csv.DictReader(f) if r["code"] == "600101"]
    check(len(bars) == 25, "日线缺失")
    minutes = {d: [] for d, r in enumerate(bars, 1) if int(r["qty"]) == 0}
    with path.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            d = int(r["day"])
            if r["code"] == "600101" and d in minutes:
                check(r["date"] == bars[d - 1]["date"], d)
                minutes[d].append(r)
    counts = {
        d: Counter({role + side: 0 for role in "RHPT" for side in "BS"})
        for d in minutes
    }
    with path.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith("O,"):
                r = line.rstrip().split(",")
                d = int(r[1])
                if r[3] == "3" and d in counts:
                    check(r[4] == "N" and r[5] + r[6] in counts[d], line)
                    counts[d][r[5] + r[6]] += 1
    a.write(
        out / "freeze.csv",
        [dict(day=d, **book(rows), **counts[d]) for d, rows in minutes.items()],
    )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
