"""R22 逐笔核对机构撤单意愿、重报、受理与成交。仅读取研究日志。"""

import csv
import sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r20.metrics.metrics import CODES, SEEDS, write  # noqa: E402


def reconcile(lines, chasers):
    rows, pending, actions = [], {}, {}
    for line in lines:
        if line.startswith("X,"):
            _, kind, *values = line.strip().split(",")
            absolute, stock, owner, plan, buy, *fields = map(int, values)
            day, tick = divmod(absolute - 1, 255)
            day, tick = day + 1, tick + 1
            side = {0: "S", 1: "B"}[buy]
            key = day, stock, owner, plan, side
            if kind == "C":
                posted, left, age, limit, best, contra, proposed, order = fields
                sign = 1 if buy else -1
                if not (
                    0 < proposed <= left <= posted
                    and proposed % 100 == 0
                    and age > 0
                    and sign * (contra - limit) > 0
                    and 0 <= sign * (contra - best) <= 1
                ):
                    raise ValueError(f"撤单意愿不符合等待和价格约束 {line}")
                r = dict(
                    day=day,
                    stock=stock,
                    owner=owner,
                    plan=plan,
                    side=side,
                    cancel=tick,
                    posted=posted,
                    left=left,
                    age=age,
                    limit=limit,
                    best=best,
                    contra=contra,
                    proposed=proposed,
                    order=order,
                    kind="",
                    tick=0,
                    price=0,
                    qty=0,
                    accepted=0,
                    active=0,
                    other=0,
                    chase=0,
                    sync=0,
                )
                rows.append(r)
                pending[key] = r
            else:
                r = pending.pop(key, None)
                price, qty = fields
                receipt = day, tick, stock, owner, side
                if (
                    not r
                    or tick <= r["cancel"]
                    or kind not in ("A", "W")
                    or receipt in actions
                    or qty <= 0
                ):
                    raise ValueError(f"重报身份或时序错误 {line}")
                if kind == "A" and (
                    qty > r["left"]
                    or qty % 100
                    or (price - r["best"] if buy else r["best"] - price) > 1
                ):
                    raise ValueError(f"重报突破余量或错失价约束 {line} {r}")
                r.update(kind=kind, tick=tick, price=price, qty=qty)
                actions[receipt] = r
            continue
        if not line.startswith("O,"):
            continue
        f = line.strip().split(",")
        day, tick, stock = map(int, f[1:4])
        qty = int(f[7])
        if f[4] == "N":
            if f[5] == "P":
                r = actions.get((day, tick, stock, int(f[8]), f[6]))
                if r:
                    if r["accepted"] or qty != r["qty"]:
                        raise ValueError(f"重复受理或受理量不符 {line}")
                    r["accepted"] = 1
            continue
        for i, side in enumerate(("B", "S")):
            if f[5 + i] != "P":
                continue
            owner = int(f[8 + i])
            start = int(f[10 + i])
            r = actions.get((day, start, stock, owner, side))
            if not r:
                continue
            if (
                not r["accepted"]
                or tick < start
                or int(f[8]) == int(f[9])
                or (int(f[12]) - r["price"]) * (1 if i == 0 else -1) > 0
            ):
                raise ValueError(f"重报缺受理、同户或越限成交 {line}")
            if f[4] == side:
                if tick != start:
                    raise ValueError(f"主动成交不在受理拍 {line}")
                r["active"] += qty
                group = chasers.get((day, tick, stock, side), set())
                r["chase"] = int(owner in group)
                r["sync"] = int(owner in group and len(group) >= 2)
            else:
                r["other"] += qty
            if r["active"] + r["other"] > r["qty"]:
                raise ValueError(f"重报成交超过受理 {line}")
    return rows


def summarize(rows):
    a = [r for r in rows if r["kind"] == "A"]
    w = [r for r in rows if r["kind"] == "W"]
    sync = defaultdict(set)
    for r in a:
        if r["sync"]:
            sync[r["day"], r["tick"], r["stock"], r["side"]].add(r["owner"])
    return dict(
        cancel=len(rows),
        partial=sum(r["left"] < r["posted"] for r in rows),
        minutes=sum(r["age"] for r in rows),
        missed=sum(r["contra"] != r["best"] for r in rows),
        unpaired=len(rows) - len(a) - len(w),
        wait=len(w),
        wait_accepted=sum(r["accepted"] for r in w),
        wait_active=sum(r["active"] > 0 for r in w),
        attempt=len(a),
        accepted=sum(r["accepted"] for r in a),
        active=sum(r["active"] > 0 for r in a),
        accepted_qty=sum(r["qty"] * r["accepted"] for r in a),
        active_qty=sum(r["active"] for r in a),
        other_qty=sum(r["other"] for r in a),
        chase=sum(r["chase"] for r in a),
        sync_chase_ticks=len(sync),
        double_ticks=sum(len(ids) >= 2 for ids in sync.values()),
    )


def check_limits(rows, limits):
    for r in rows:
        lower, upper = limits[r["day"], r["stock"]]
        if not lower < r["contra"] < upper or (
            r["kind"] == "A" and not lower < r["price"] < upper
        ):
            raise ValueError(f"付价差意愿触及涨跌停价 {r}")


def first_touch(lines, bounds):
    """逐股日核对跌停价总量，并记录首笔成交与之前同股日的主动重报意向。"""
    totals = defaultdict(int)
    attempts = defaultdict(list)
    first = {}
    for line in lines:
        if line.startswith("X,A,"):
            f = line.split(",")
            day, tick = divmod(int(f[2]) - 1, 255)
            attempts[day + 1, int(f[3])].append(tick + 1)
        if not line.startswith("O,"):
            continue
        f = line.strip().split(",")
        key = day, stock = int(f[1]), int(f[3])
        if key not in bounds or f[4] == "N" or int(f[12]) != bounds[key][0]:
            continue
        totals[key] += int(f[7])
        if key not in first:
            first[key] = dict(
                day=day,
                code=CODES[stock],
                tick=int(f[2]),
                active=f[4],
                buyer=f[8],
                seller=f[9],
                buy_motive=f[5],
                sell_motive=f[6],
                qty=int(f[7]),
                lower=int(f[12]),
                daily_qty=bounds[key][1],
            )
    if totals != {k: v[1] for k, v in bounds.items()}:
        raise ValueError("跌停价成交量与日表不符")
    return [
        dict(
            r,
            earlier=sum(t < r["tick"] for t in attempts[k]),
            same=sum(t == r["tick"] for t in attempts[k]),
        )
        for k, r in first.items()
    ]


def scan(job):
    root, arm, seed, chasers = job
    with (root / f"arm-{arm}" / f"{seed}.log").open() as f:
        rows = reconcile(f, chasers)
    with (root / f"arm-{arm}" / f"{seed}.csv").open() as f:
        bars = list(csv.DictReader(f))
    dates = sorted({r["date"] for r in bars})
    limits = {
        (dates.index(r["date"]) + 1, CODES.index(r["code"])): (
            int(r["lower"]),
            int(r["upper"]),
        )
        for r in bars
    }
    if len(dates) != 25 or len(bars) != 125 or len(limits) != 125:
        raise ValueError(f"日线缺失或重复 {arm} {seed}")
    check_limits(rows, limits)
    bounds = {
        (dates.index(r["date"]) + 1, CODES.index(r["code"])): (
            int(r["lower"]),
            int(r["lower_qty"]),
        )
        for r in bars
        if int(r["lower_qty"])
    }
    touches = []
    if bounds:
        with (root / f"arm-{arm}" / f"{seed}.log").open() as f:
            touches = [dict(arm=arm, seed=seed, **r) for r in first_touch(f, bounds)]
    if not rows:
        raise ValueError(f"缺少机构执行记忆日志 {arm} {seed}")
    return [
        dict(
            arm=arm,
            seed=seed,
            code=code,
            side=side,
            **summarize(
                [
                    r
                    for r in rows
                    if r["side"] == side
                    and (code == "all" or CODES[r["stock"]] == code)
                ]
            ),
        )
        for code in ("all", *CODES)
        for side in ("B", "S")
    ], touches


def run(root):
    chasers = defaultdict(dict)
    with (root / "risk-results/events.csv").open() as f:
        for r in csv.DictReader(f):
            if int(r["chasing"]):
                chasers[int(r["arm"]), int(r["seed"])][
                    int(r["day"]), int(r["tick"]), CODES.index(r["code"]), r["side"]
                ] = set(map(int, r["chasing_ids"].split("/")))
    jobs = [
        (root, arm, seed, chasers[arm, seed]) for arm in (17, 317) for seed in SEEDS
    ]
    with ProcessPoolExecutor(24) as pool:
        seeds, touches = [], []
        for group, events in pool.map(scan, jobs):
            seeds.extend(group)
            touches.extend(events)
    totals = defaultdict(lambda: defaultdict(int))
    for r in seeds:
        target = totals[r["arm"], r["code"], r["side"]]
        for k, v in r.items():
            if k not in ("arm", "seed", "code", "side"):
                target[k] += v
    out = root / "trace-results"
    out.mkdir()
    if touches:
        write(out / "first_touch.csv", touches)
    write(out / "trace_seeds.csv", seeds)
    write(
        out / "trace.csv",
        [dict(arm=a, code=c, side=s, **r) for (a, c, s), r in totals.items()],
    )


if __name__ == "__main__":
    run(Path(sys.argv[1]))
