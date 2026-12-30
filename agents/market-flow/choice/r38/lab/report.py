"""逐笔重放、做 T 分母、双价配对和旧例路径复算。"""

import csv
import sys
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path

LAB = Path(__file__).resolve().parent
sys.path.insert(0, str(LAB.parents[1] / "r37/lab"))
import results as old  # noqa: E402
from results import require, m  # noqa: E402
from history_check import paths, verify  # noqa: E402


def jobs(root, sample):
    seeds = old.sample(sample)
    prefix = "" if sample == "seeds" else "confirm/"
    versions = ["combo", "cost_combo"]
    if sample == "seeds":
        versions.append("wait_budget")
    return [
        (root, prefix + v, "../astra-r37/" + prefix + v, a, s)
        for v, a, s in product(versions, (16, 316), seeds)
    ]


def check_flow(row):
    d, n = int(row["t_orders"]), int(row["t_filled"])
    require(0 <= n <= d and d > 0 and round(100 * n / d, 4) == float(row["t_pct"]), row)
    require(
        n
        == sum(
            int(row["t_" + k]) for k in ("active", "same_passive", "later", "close")
        ),
        row,
    )


def case_stats(rows):
    return dict(
        no_volume=sum(int(r["qty"]) == 0 for r in rows),
        at_lower=sum(
            int(r["qty"]) > 0 and int(r["close"]) == int(r["lower"]) for r in rows
        ),
    )


def records(path):
    with path.open() as f:
        yield from csv.DictReader(f)


def cases(root, out, versions):
    seed = "536622037"
    daily = list(records(out / "final/daily.csv"))
    jumps = list(records(out / "final/jumps.csv"))
    data = []
    for v in versions:

        def keep(r):
            return (
                r["version"] == v
                and r["arm"] == "16"
                and r["seed"] == seed
                and r["code"] == "600101"
            )

        days = list(filter(keep, daily))
        quotes = [
            r
            for r in records(root / v / "arm-16" / (seed + ".csv"))
            if r["code"] == "600101"
        ]
        require(len(days) == len(quotes) == 25, v)
        moves = list(filter(keep, jumps))
        big = [r for r in moves if float(r["move"]) < 0]
        worst = min(big, key=lambda r: float(r["move"])) if big else None
        data.append(
            dict(
                version=v,
                seed=seed,
                code="600101",
                first=quotes[0]["prev"],
                last=quotes[-1]["close"],
                **case_stats(quotes),
                missing_bid=sum(int(r["missing_bid"]) for r in days),
                frozen60=sum(int(r["frozen60"]) for r in days),
                jump100=len(moves),
                d7_close=quotes[6]["close"],
                d7_low=quotes[6]["low"],
                d7_old_jump=sum(
                    r["day"] == "7"
                    and r["tick"] == "77"
                    and r["prior"] == "1167"
                    and r["price"] == "1013"
                    for r in moves
                ),
                worst_down_ge100_bp=worst["move"] if worst else "",
            )
        )
    m.write(out / "case.csv", data)


def summarize(root, out, versions):
    for table in ["seeds", "market"]:
        for row in records(out / "fill" / (table + ".csv")):
            check_flow(row)
    old.PAIRS = [
        ("combo", v)
        for v in (
            "guard_only",
            "queue_only",
            "t_cost_guard",
            "auction_reason",
            "cost_combo",
            "combined",
        )
    ] + [
        ("guard_only", "t_cost_guard"),
        ("queue_only", "t_cost_guard"),
        ("t_cost_guard", "combined"),
        ("auction_reason", "combined"),
        ("cost_combo", "both_cost"),
        ("t_cost_guard", "both_cost"),
        ("wait_budget", "t_wait"),
        ("wait_budget", "auction_wait"),
    ]
    old.FIELDS = old.FIELDS + [
        "t_pct",
        "t_orders",
        "t_filled",
        "t_active",
        "t_later",
        "minute_all_p90",
        "pairs",
    ]
    old.main(out, versions)
    paths(root, versions, out)
    if 536622037 in old.SEEDS:
        cases(root, out, versions)


if __name__ == "__main__":
    action, folder, sample, *versions = sys.argv[1:]
    root = Path(folder)
    require(old.SEEDS == old.sample(sample), sample)
    work = root if sample == "seeds" else root / "confirm"
    out = work / "all"
    if action == "replay":
        with ProcessPoolExecutor(14) as pool:
            m.write(out / "replay.csv", list(pool.map(verify, jobs(root, sample))))
    elif action == "summary":
        summarize(work, out, versions)
    else:
        raise ValueError(action)
