"""复核 R32 高价 2018 的 300260，仅使用已归档的四局。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from itertools import zip_longest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r31/retail"))
from retail import check, day, parse, stamp, write  # noqa: E402


def windows(rows):
    check(set(rows) == set(range(16, 253)), "分时不完整")
    found = []
    for start, end in [(16, 135), (136, 252)]:
        begin = start
        for t in range(start, end + 2):
            if t > end or not rows[t]:
                if t - begin >= 60:
                    found.append((begin, t - 1))
                begin = t + 1
    return found


def divergence(a, b):
    for n, (x, y) in enumerate(zip_longest(a, b)):
        if x != y:
            return n, x, y
    raise ValueError("预期两条路径分叉，实际相同")


def read(job):
    root, v = job
    path = root / v / "arm-316/2018"
    pts = defaultdict(dict)
    with path.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            t = int(r["tick"])
            if r["code"] == "300260" and 16 <= t <= 252:
                d = int(r["day"])
                check(t not in pts[d], d, t)
                pts[d][t] = not r["bid"] and int(r["qty"]) == 0
    check(len(pts) == 25)
    spans = {d: windows(x) for d, x in pts.items()}
    counters = defaultdict(Counter)
    orders = []

    rejected = set()
    with path.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith("N31,"):
                _, tick, oid, phase, price, side, q, *_ = line.strip().split(",")
                if int(oid) >> 32 == 2:
                    orders.append((int(tick), oid, phase, price, side, int(q)))
            elif line.startswith("J31,"):
                _, oid, reason = line.strip().split(",")
                if reason == "PhaseRejected":
                    rejected.add(oid)
            elif line.startswith("R31,"):
                r = parse(line)
                if r.code != 2:
                    continue
                t = stamp(r.tick)
                n = counters[day(r.tick), t]
                n["seen"] += 1
                n["buy_goal"] += int(r.want > 0)
                n["prior_sell"] += int(r.want > 0 and r.sell and r.cancel)
                n["pass"] += int(
                    r.want > 0
                    and not r.pending
                    and not r.take
                    and r.anchor > 0
                    and not r.quote
                    and not r.limit
                    and not r.bid
                )
                n["dip"] += int(r.want > 0 and r.style == "DipBuyer")
                n["prior_buy"] += int(r.want > 0 and r.pending and not r.sell)
                n["wider"] += int(r.want > 0 and r.budget > 1)
                n["risk_buy"] += int(r.want > 0 and r.reason == "PositionRisk")

            elif line.startswith("O,"):
                x = line.strip().split(",")
                if x[3] != "2":
                    continue
                d, t = int(x[1]), int(x[2])
                n = counters[d, t]
                if x[4] == "N":
                    if x[6] == "B":
                        n["buy"] += 1
                        n["retail"] += int(x[5] == "R")
                        n["inst"] += int(x[5] in ("T", "P"))
                        n["buy_qty"] += int(x[7])
                    else:
                        n["sell"] += 1
                else:
                    n["qty"] += int(x[7])
                    n["take"] += int(x[7]) if x[4] == "B" else 0
    for tick, oid, phase, price, side, q in orders:
        if side == "Buy" and oid in rejected:
            check(phase == "PreOpen", phase)
            counters[day(tick), stamp(tick)]["rejected"] += 1
    return v, spans, counters, orders


def main(root, out):
    with ProcessPoolExecutor(4) as p:
        results = {
            v: (s, c, o)
            for v, s, c, o in p.map(
                read, [(root, v) for v in ("base", "guard", "keep", "combo")]
            )
        }
    spans = results["combo"][0]
    dates = [d for d, r in spans.items() if r]
    check(dates == [11, 13, 16, 20, 21], dates)
    rows = []
    for v, (s, c, o) in results.items():
        if v != "combo":
            check(not any(s.values()), s)
            n, x, y = divergence(o, results["combo"][2])
            print(v, n, x, y)
        for d in dates:
            for a, b in [(16, 252), *spans[d]]:
                counts = Counter()
                for t in range(a, b + 1):
                    counts.update(c[d, t])
                if v == "combo" and (a, b) != (16, 252):
                    check(not counts["qty"] and not counts["buy"], d, a, b)
                    check(
                        counts["dip"]
                        == counts["risk_buy"]
                        == counts["buy_goal"]
                        == counts["prior_sell"] + counts["pass"],
                        counts,
                    )
                rows.append(
                    dict(
                        version=v,
                        day=d,
                        start=a,
                        end=b,
                        **{
                            k: counts[k]
                            for k in "seen buy_goal risk_buy dip prior_sell prior_buy pass wider buy retail inst buy_qty sell qty take".split()
                        },
                    )
                )
            if v == "combo":
                print(d, "阶段拒买", sum(c[d, t]["rejected"] for t in range(1, 16)))
    write(out, "windows.csv", rows)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
