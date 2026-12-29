"""只读计划快照，不把同一拍内未观察的动作补写为事实。"""

import argparse
import csv
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from typing import NamedTuple

SEEDS = (7, 13, 42, 89, 503, 607, 709, *range(2001, 2021))
TERMINAL = (
    "Completed",
    "Cancelled",
    "HorizonExpired",
    "FilledBeyondTarget",
    "FundsUnavailable",
)
FIELDS = (
    "legs",
    "with_fill",
    "fill_shares",
    "reversed",
    *TERMINAL,
    "open_at_end",
    "review_below",
    "review_equal",
    "review_below_or_equal",
    "forward_after_fill",
    "same_fill_review",
    "twice_drop",
    "twice_shares",
    "timely_fill_reviews",
    "sub_lot_left",
)


class Snapshot(NamedTuple):
    day: int
    tick: int
    stock: int
    owner: int
    style: str
    plan: int
    version: int
    side: str
    target: int
    filled: int
    remaining: int
    status: str
    held: int


def read(f):
    r = csv.reader(f)
    if next(r) != list(Snapshot._fields):
        raise ValueError("机构拍末快照表头异常")
    for row in r:
        yield Snapshot(
            *(t(v) for t, v in zip(Snapshot.__annotations__.values(), row, strict=True))
        )


def analyze(rows):
    totals = defaultdict(Counter)
    previous = {}
    window = []

    def finish(a, reason):
        for key in (
            ("all", "all"),
            ("all", a.side),
            (a.style, a.side),
            (a.style, "all"),
        ):
            block = totals[key]
            block["legs"] += 1
            block[reason] += 1
            block["with_fill"] += a.filled > 0
            block["fill_shares"] += a.filled

    for b in rows:
        if (
            b.side not in ("Buy", "Sell")
            or b.status not in ("Active", "Paused", *TERMINAL)
            or not 1 <= b.day <= 25
            or not 1 <= b.tick <= 255
            or not 501 <= b.owner <= 525
            or not 0 <= b.stock < 5
            or min(b.version, b.target) < 1
            or min(b.filled, b.held, b.plan) < 0
            or b.remaining != max(0, b.target - b.filled)
        ):
            raise ValueError(f"快照字段无效 {b}")
        key = b.owner, b.plan
        a = previous.get(key)
        previous[key] = b
        if (b.day, b.owner, b.stock) == (1, 510, 4) and 190 <= b.tick <= 205:
            window.append(b)
        if not a:
            continue
        if (
            (a.day, a.tick) >= (b.day, b.tick)
            or b.version < a.version
            or a.status in TERMINAL
            or (a.stock, a.style) != (b.stock, b.style)
        ):
            raise ValueError(f"计划生命周期异常 {a} {b}")
        if a.side != b.side:
            if b.version <= a.version:
                raise ValueError("反向未升版")
            finish(a, "reversed")
            continue
        q = b.filled - a.filled
        if q < 0:
            raise ValueError(f"同向累计成交减少 {a} {b}")
        if b.version == a.version or not a.filled:
            continue
        below = b.status == "Cancelled" and b.target < b.filled and q == 0
        equal = b.status == "Completed" and b.target == b.filled and q == 0
        twice = (
            q > 0
            and b.held - a.held == (q if b.side == "Buy" else -q)
            and a.target - b.target == q
            and a.remaining - b.remaining == 2 * q
        )
        for k in (("all", "all"), ("all", b.side), (b.style, b.side), (b.style, "all")):
            block = totals[k]
            block["forward_after_fill"] += 1
            block["review_below"] += below
            block["review_equal"] += equal
            block["review_below_or_equal"] += below or equal
            block["same_fill_review"] += q > 0
            block["twice_drop"] += twice
            if twice:
                block["twice_shares"] += q
            block["timely_fill_reviews"] += (
                q > 0 and a.day == b.day and a.tick + 1 == b.tick
            )
            block["sub_lot_left"] += 0 < b.remaining < 100 and b.status == "Active"
    for last in previous.values():
        finish(last, last.status if last.status in TERMINAL else "open_at_end")
    return totals, window


def process(job):
    root, arm, seed = job
    with (root / f"arm-{arm}" / f"{seed}.plans").open() as f:
        result, window = analyze(read(f))
    if not result["ActiveTrader", "all"]["legs"]:
        raise ValueError(f"未观察到日内机构 {arm} {seed}")
    return arm, seed, result, window


def write_file(path, rows):
    with path.open("w", newline="") as out:
        w = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator="\n")
        w.writeheader()
        w.writerows(rows)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("root", type=Path)
    p.add_argument("output", type=Path)
    p.add_argument("--baseline", action="store_true")
    args = p.parse_args()
    arms = (16, 316) if args.baseline else (16, 17, 316, 317)
    overall = defaultdict(Counter)
    by_seed = []
    cases = []

    def record(arm, seed, style, side, c):
        return dict(
            arm=arm, seed=seed, style=style, side=side, **{k: c[k] for k in FIELDS}
        )

    print("机构计划快照 27 路，组别", arms, flush=True)
    with ProcessPoolExecutor(27) as pool:
        for arm, seed, result, window in pool.map(
            process, [(args.root, a, s) for a in arms for s in SEEDS]
        ):
            for (style, side), c in sorted(result.items()):
                overall[arm, style, side].update(c)
                by_seed.append(record(arm, seed, style, side, c))
            if seed == 2004:
                cases.extend(
                    dict(arm=arm, seed=seed, **row._asdict()) for row in window
                )
    args.output.mkdir(parents=True, exist_ok=True)
    write_file(
        args.output / "plans.csv",
        [record(a, "all", s, d, c) for (a, s, d), c in sorted(overall.items())],
    )
    write_file(args.output / "plans_seeds.csv", by_seed)
    write_file(args.output / "account510.csv", cases)


if __name__ == "__main__":
    main()
