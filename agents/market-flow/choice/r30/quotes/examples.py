"""从逐笔复核结果中提取正文引用的实际订单，包括集合竞价、拒单和主动成交。"""

import csv
import json
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
from books import write
from decisions import check

CASES = (
    (
        "base",
        316,
        503,
        11,
        (12884909379, 12884909380, 12884909381, 12884909382, 12884909390),
    ),
    ("isolate", 316, 503, 11, (12884909380, 12884909382, 12884909397)),
    ("cross", 316, 503, 11, (12884909833, 12884909834, 12884909841, 12884909847)),
    (
        "base",
        16,
        2001,
        24,
        (
            12884916398,
            12884916400,
            12884916401,
            12884916402,
            12884916405,
            12884916406,
            12884916407,
            12884916419,
            12884916444,
            12884916569,
        ),
    ),
)


def select(rows, version, arm, seed, day, ids):
    subset = [
        dict(version=version, arm=arm, seed=seed, **r)
        for r in rows
        if int(r["day"]) == day and int(r["order"]) in ids
    ]
    check(
        len(subset) == len(ids) == len(set(ids))
        and {int(r["order"]) for r in subset} == set(ids),
        version,
        arm,
        seed,
        day,
        ids,
    )
    return subset


def fetch(root, version, arm, seed, day, ids):
    path = (
        root / "isolate" / f"{arm}-{seed}-{day}" / "orders.csv"
        if version == "isolate"
        else root / "tape" / version / f"arm-{arm}" / f"{seed}.csv"
    )
    with path.open() as f:
        return select(csv.DictReader(f), version, arm, seed, day, ids)


def span(events, order, side, opposite):
    qty = better = 0
    gaps = []
    for e in events:
        check(
            e["side"] == side and e["taker" if side == "Buy" else "maker"] == order, e
        )
        gap = (int(e["price_cents"]) - opposite) * (1 if side == "Buy" else -1)
        qty += int(e["qty"])
        if gap < 0:
            better += int(e["qty"])
        gaps.append(gap)
    check(gaps and gaps == sorted(gaps), order, gaps)
    return dict(
        walk=max(gaps) - min(gaps),
        worst_vs_snapshot=max(gaps),
        better_qty=better,
        active_qty=qty,
    )


def extreme(root, case):
    version, arm, seed, day, order = case
    (r,) = fetch(root, version, arm, seed, day, (order,))
    owner, tick = int(r["account"]), int(r["tick"])
    t = 255 * (day - 1) + tick
    decision = f"C30{r['source']},{t},{owner},"
    fill = f"F30,{day},{tick},"
    snapshots = []
    events = []
    with (root / "complete" / version / f"arm-{arm}" / f"{seed}.log").open() as f:
        for line in f:
            if line.startswith(decision):
                rest = line.strip().split(",")[3:]
                snapshots.append(
                    tuple(map(int, rest[3:5] if r["source"] == "P" else rest[:2]))
                )
            if line.startswith(fill + '{"Execution"'):
                e = json.loads(line[len(fill) :])["Execution"]
                if e["side"] == r["side"] and order in (e["taker"], e["maker"]):
                    events.append(e)
    ((bid, ask),) = snapshots
    opposite = ask if r["side"] == "Buy" else bid
    detail = span(events, order, r["side"], opposite)
    check(opposite > 0 and detail["active_qty"] == int(r["aggressive"]), r, detail)
    return dict(
        **r,
        seen_bid=bid,
        seen_ask=ask,
        first_px=events[0]["price_cents"],
        last_px=events[-1]["price_cents"],
        **detail,
    )


if __name__ == "__main__":
    root, out, tails = map(Path, sys.argv[1:])
    with ThreadPoolExecutor(4) as pool:
        chunks = [pool.submit(fetch, root, *case) for case in CASES]
        write(out, [r for job in chunks for r in job.result()])
        # 四个全样本最大单笔主动成交跨度来自 reasons.csv 的 widest 列。
        keys = (
            ("base", 16, 503, 9, 12884911099),
            ("cross", 16, 607, 24, 12884919899),
            ("base", 316, 42, 11, 12884910711),
            ("cross", 316, 503, 1, 12884902203),
        )
        peaks = [pool.submit(extreme, root, k) for k in keys]
        write(tails, [job.result() for job in peaks])
