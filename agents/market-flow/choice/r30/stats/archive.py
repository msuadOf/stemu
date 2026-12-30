"""从多轮单变量复验中合并同口径表，逐行核对所有主线数据。"""

import csv
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path


def combine(groups):
    main = None
    result = []
    for name, rows in groups.items():
        shared = [r for r in rows if r["version"] == "main"]
        if (
            not shared
            or name == "main"
            or any(r["version"] not in ("main", name) for r in rows)
        ):
            raise ValueError(f"版本标记错误 {name}")
        if main is None:
            main = shared
            result.extend(shared)
        elif main != shared:
            raise ValueError(f"各版本基线不一致 {name}")
        result.extend(r for r in rows if r["version"] == name)
    return result


def collect(job):
    folder, names, output, table = job
    groups = {}
    for name in names:
        with (folder / name / table).open() as f:
            groups[name] = list(csv.DictReader(f))
    if table in ("paired.csv", "transitions.csv"):
        rows = [dict(version=n, **r) for n in names for r in groups[n]]
    else:
        rows = combine(groups)
    if table != "daily.csv":
        with (output / table).open("x", newline="") as f:
            writer = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
    return table, len(rows)


if __name__ == "__main__":
    source, output = map(Path, sys.argv[1:3])
    names = sys.argv[3:]
    if not names or len(names) != len(set(names)):
        raise ValueError("需要独立的分组名称")
    output.mkdir()
    tables = (
        "market.csv",
        "daily.csv",
        "paired.csv",
        "idle.csv",
        "peaks.csv",
        "transitions.csv",
    )
    with ProcessPoolExecutor(6) as workers:
        for table, n in workers.map(
            collect, [(source, names, output, t) for t in tables]
        ):
            print(f"复核 {table} {n} 行", flush=True)
