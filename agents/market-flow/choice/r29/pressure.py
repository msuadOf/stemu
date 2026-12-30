"""以已核实的 T29 为基准，拆分风险成本和底仓不足。"""

import csv
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from upstream import put, write, check_replay


def classify(held, total, pending):
    if min(held, total, pending) < 0 or total != held + pending:
        raise ValueError("挂卖与在手不守恒")
    if held >= 100:
        return "enough"
    if total >= 100:
        return "pending"
    return "residue" if total else "flat"


def pressure(mask, cost, account):
    if (
        cost not in (0, 1)
        or account not in (0, 1)
        or bool(mask & 4) != bool(cost or account)
    ):
        raise ValueError("风险来源与首轮不符")
    return ("clear", "cost", "account", "both")[cost + account * 2]


def read(stem):
    data = {}
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith(("T29,", "U29,", "P29,", "F29,", "H29,")):
                row = line.strip().split(",")
                size = 3 if row[0] == "U29" else 4
                key = (row[0], *map(int, row[1:size]))
                put(data, key, tuple(row[size:]))
    return data


def audit(root, name):
    folder = root / name
    original = folder / "trace/2001"
    detail = folder / "detail/2001"
    check_replay(detail, original)
    before = read(original)
    new = read(detail)
    if {k: v for k, v in new.items() if k[0] in ("T29", "U29", "P29")} != before:
        raise ValueError("机构决策与观察在细分前后发生变化")
    with (folder / "trace/windows.csv").open() as f:
        windows = {
            (int(r["tick"]), int(r["stock"]))
            for r in csv.DictReader(f)
            if r["window"] == "upstream"
        }
    counts = Counter()
    for key, fields in before.items():
        if key[0] != "T29":
            continue
        _, t, i, o = key
        style, reason, flags = fields[:3]
        h = classify(*map(int, new.pop(("H29", t, i, o))))
        if (reason == "shares") != (h != "enough"):
            raise ValueError(key)
        if reason in ("shares", "invalid", "closed", "pending_plan", "plan_op"):
            source = "early"
        else:
            source = pressure(int(flags), *map(int, new.pop(("F29", t, i, o))))
        if (t, i) in windows:
            counts[style[12:-1], reason, h, source] += 1
    if any(k[0] in ("H29", "F29") for k in new):
        raise ValueError("有未归属的风险记录")
    rows = [
        dict(style=s, reason=r, holding=h, pressure=p, count=n)
        for (s, r, h, p), n in sorted(counts.items())
    ]
    write(folder / "detail/pressure.csv", rows)
    for key, reason in (
        ("pressure", None),
        ("pressure", "risk"),
        ("holding", "shares"),
    ):
        groups = Counter()
        for r in rows:
            if not reason or r["reason"] == reason:
                groups[r[key]] += r["count"]
        print(name, key, reason, groups, flush=True)


if __name__ == "__main__":
    with ProcessPoolExecutor(2) as pool:
        jobs = [pool.submit(audit, Path(sys.argv[1]), v) for v in ("base", "stress")]
        for job in jobs:
            job.result()
