"""按个股统计连续下跌和短期反弹，不用账户盈亏筛选。"""

import csv
import sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from compare import m, VERSIONS


def path(rows):
    if not rows:
        raise ValueError("空序列")
    prev = rows[0][0]
    down = run = longest = after = up = 0
    for start, end, volume in rows:
        if (
            start != prev
            or min(start, end) <= 0
            or volume < 0
            or (not volume and start != end)
        ):
            raise ValueError(f"前收或零量异常 {prev} {start} {end} {volume}")
        if run >= 3:
            after += 1
            up += int(end > start)
        down += int(end < start)
        run = run + 1 if end < start else 0
        longest = max(longest, run)
        prev = end
    return down, longest, after, up


def read(job):
    root, v, a, s = job
    prices = defaultdict(list)
    with (root / v / f"arm-{a}" / f"{s}.csv").open() as f:
        for r in csv.DictReader(f):
            prices[r["code"]].append(tuple(int(r[k]) for k in ("prev", "close", "qty")))
    if len(prices) != 5 or any(len(bars) != 25 for bars in prices.values()):
        raise ValueError(job)
    return {(v, a, s, c): path(bars) for c, bars in prices.items()}


if __name__ == "__main__":
    root = Path(sys.argv[1])
    jobs = [(root, v, a, s) for v in VERSIONS for a in (16, 316) for s in m.SEEDS]
    with ProcessPoolExecutor(14) as p:
        outcomes = {k: x for task in p.map(read, jobs) for k, x in task.items()}
    rows = []
    for v in VERSIONS:
        for a in (16, 316):
            for c in ("000812", "002156", "300260", "600101", "600610"):
                down, longest, after, up = zip(
                    *(outcomes[v, a, s, c] for s in m.SEEDS), strict=True
                )
                rows.append(
                    dict(
                        version=v,
                        arm=a,
                        code=c,
                        down=sum(down),
                        longest=max(longest),
                        after3=sum(after),
                        rebounds=sum(up),
                        down20=sum(n >= 20 for n in down),
                    )
                )
    m.write(root / "results/persistence.csv", rows)
