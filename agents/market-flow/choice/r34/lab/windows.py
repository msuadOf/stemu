"""按父组日期和时刻固定窗口，不按试验后的分时重选样本。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from demand import write, check


def summarize(rows, start, end):
    check(16 <= start <= end <= 252, start, end)
    c = Counter()
    for t in range(start, end + 1):
        check(t in rows, t)
        bid, ask, qty = rows[t]
        check(
            min(bid, ask, qty) >= 0 and (not bid or not ask or ask > bid), t, bid, ask
        )
        c["missing"] += not bid
        c["both"] += bool(bid and ask)
        c["penny"] += bool(bid and ask == bid + 1)
        c["traded"] += qty > 0
        c["qty"] += qty
    return dict(c)


def collect(job):
    root, kind, v = job
    i = 2 if kind == "A" else 3
    code = ("300260", "600101")[i - 2]
    stem = root / v / "arm-316/2018"
    by_day = defaultdict(dict)
    orders = defaultdict(Counter)
    with stem.with_suffix(".minute").open() as f:
        for row in csv.DictReader(f):
            if row["code"] != code:
                continue
            d, t = int(row["day"]), int(row["tick"])
            check(t not in by_day[d], row)
            by_day[d][t] = tuple(
                int(row[k]) if row[k] else 0 for k in ("bid", "ask", "qty")
            )
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if not line.startswith("O,"):
                continue
            _, d, t, c, side, b, s, q, *_ = line.split(",")
            if int(c) != i or side == "A":
                continue
            n = orders[int(d), int(t)]
            if side == "N":
                n["buy" if s == "B" else "sell"] += 1
            else:
                check(side in ("B", "S"), line)
                n["qty"] += int(q)
                n["active_buy" if side == "B" else "active_sell"] += 1
                if side == "S" and s == "R":
                    n["retail_sell"] += 1
    out = []
    with (Path(__file__).resolve().parents[1] / "gap/results/windows.csv").open() as f:
        for row in csv.DictReader(f):
            if row["kind"] != kind or row["day"] == "all":
                continue
            d, start, end = (int(row[k]) for k in ("day", "start", "end"))
            a = summarize(by_day[d], start, end)
            n = sum((orders[d, t] for t in range(start, end + 1)), Counter())
            check(n["qty"] == a["qty"], v, d, n, a)
            out.append(
                dict(
                    version=v,
                    code=code,
                    day=d,
                    start=start,
                    end=end,
                    **a,
                    **{
                        k: n[k]
                        for k in (
                            "buy",
                            "sell",
                            "active_buy",
                            "active_sell",
                            "retail_sell",
                        )
                    },
                )
            )
    total = {k: sum(r[k] for r in out) for k in list(out[0])[5:]}
    print(v, total, flush=True)
    if v == "combo":
        check(
            total["missing"] == 602
            and total["sell"] == 599
            and not total["buy"]
            and not total["qty"],
            v,
        )
    if v == "exit_fixed":
        check(total["both"] == 1647 and total["buy"] == 1613 and not total["qty"], v)
    return out


if __name__ == "__main__":
    root, out = map(Path, sys.argv[1:])
    versions = [
        ("A", "combo"),
        ("A", "retry"),
        ("B", "exit_fixed"),
        ("B", "exit_guard"),
        ("B", "remember"),
    ]
    with ProcessPoolExecutor(len(versions)) as pool:
        results = pool.map(collect, [(root, k, v) for k, v in versions])
        write(out, "matched.csv", [r for group in results for r in group])
