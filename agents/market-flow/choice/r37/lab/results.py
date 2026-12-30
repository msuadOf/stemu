"""按同价同种子配对，核对转卖分母与相邻成交最大下跌。"""

import csv
import os
import sys
from collections import defaultdict
from itertools import product
from pathlib import Path

LAB = Path(__file__).resolve().parent
sys.path.insert(0, str(LAB.parents[1]))
from r36.lab.compare import matched, require_keys, require, read, join, m  # noqa: E402


def sample(name):
    require(name in ("seeds", "confirm"), name)
    values = tuple(map(int, (LAB / name).read_text().split()))
    require(
        len(values) == len(set(values)) == 7 and set(values).isdisjoint(m.SEEDS), values
    )
    return values


SEEDS = sample(os.environ.get("R37_SAMPLE", "seeds"))
FIELDS = "zero_pct two retail_pct retail_zero_pct reversed reviewed reverse_pct missing_bid frozen60 no_trade day_all_p50 minute_p90 spread_p50 jump100".split()
PAIRS = [
    ("base", "wait_budget"),
    ("base", "cage_wide10"),
    ("cage_wide10", "wait_budget"),
    ("wait_adapt", "wait_budget"),
    ("wait_budget", "intent_hold"),
    ("wait_budget", "tech_div"),
    ("wait_budget", "combo"),
    ("tech_div", "combo"),
    ("intent_hold", "combo"),
    ("base", "hot_base"),
    ("wait_budget", "hot_wait"),
    ("combo", "hot_combo"),
    ("wait_budget", "t_queue"),
    ("wait_budget", "cost_wait"),
    ("combo", "cost_combo"),
    ("tech_div", "style"),
    ("combo", "style_combo"),
]


def validate_review(row):
    n, d = int(row["reversed"]), int(row["reviewed"])
    require(
        0 <= n <= d and d > 0 and round(n * 100 / d, 4) == float(row["reverse_pct"]),
        row,
    )


def summarize_drop(rows, n):
    # 跳价底稿只截取绝对幅度至少 100 bp 的成交。有向下样本才足以确定全组极值。
    require(len(rows) == n, n, len(rows))
    worst = min(rows, key=lambda r: int(r["price"]) / int(r["prior"]))
    require(float(worst["move"]) <= -100, worst)

    def count(bp):
        return sum(
            (int(r["prior"]) - int(r["price"])) * 10000 >= int(r["prior"]) * bp
            for r in rows
        )

    return dict(
        drop_bp=worst["move"],
        **{k: worst[k] for k in "seed code day tick prior_tick prior price".split()},
        down100=count(100),
        down500=count(500),
        down1000=count(1000),
    )


def main(out, versions):
    require(len(versions) == len(set(versions)), versions)
    with (out / "final/jumps.csv").open() as f:
        jumps = defaultdict(list)
        for r in csv.DictReader(f):
            jumps[r["version"], int(r["arm"])].append(r)
    samples = {}
    for detail in (True, False):
        parts = [
            read(out / k / ("seeds.csv" if detail else "market.csv"), detail)
            for k in ("final", "fill", "follow")
        ]
        keys = (
            list(product(versions, (16, 316), SEEDS))
            if detail
            else list(product(versions, (16, 316)))
        )
        for part in parts:
            require_keys(part, keys)
        rows = {}
        for k in keys:
            market, flow, follow = (p[k] for p in parts)
            validate_review(follow)
            row = {**join(market, flow), **follow}
            require(int(row["minutes"]) == (125 if detail else 875) * 237, k)
            if not detail:
                for col in "zero two retail_orders retail_filled reviewed reversed missing_bid frozen60 no_trade jump100".split():
                    require(
                        int(row[col]) == sum(int(samples[*k, s][col]) for s in SEEDS),
                        k,
                        col,
                    )
                row.update(summarize_drop(jumps[k], int(row["jump100"])))
            rows[k] = row
        if detail:
            samples = rows
    ordered = [
        "version",
        "arm",
        *FIELDS,
        "drop_bp",
        "seed",
        "code",
        "day",
        "tick",
        "prior_tick",
        "prior",
        "price",
        "down100",
        "down500",
        "down1000",
        "retail_orders",
        "retail_filled",
        "t_pct",
        "eligible",
        "submitted",
        "filled",
    ]
    m.write(out / "summary.csv", [{c: r[c] for c in ordered} for r in rows.values()])
    changes = []
    for a, b in PAIRS:
        if a not in versions or b not in versions:
            continue
        for arm in (16, 316):
            x, y = ({s: samples[v, arm, s] for s in SEEDS} for v in (a, b))
            for c in FIELDS:
                down, same, up, median = matched(x, y, c)
                changes.append(
                    dict(
                        control=a,
                        version=b,
                        arm=arm,
                        metric=c,
                        down=down,
                        same=same,
                        up=up,
                        median=median,
                    )
                )
    m.write(out / "changes.csv", changes)


if __name__ == "__main__":
    main(Path(sys.argv[1]), sys.argv[2:])
