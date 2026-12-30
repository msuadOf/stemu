"""仅在全天未成交的基线日，用同一账户同一观察逐层核实可见条件。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import sys

from books import write
from decisions import check
from follow import parse, day, load_tape, one_tick
from rollup import read

STAGES = (
    "normal",
    "narrow",
    "direction",
    "front",
    "unique",
    "crowded",
    "depth",
    "safe",
    "eligible",
)


def visible(orders, t):
    # 此处只处理零成交日，受理量即剩余量。同拍成交前观察只见上一拍留簿的订单。
    check(all(r["remaining"] == r["qty"] for r in orders), t)
    return [r for r in orders if r["t"] < t <= r["closed"] and r["reason"] != "Aborted"]


def stage(plan, observation, owner, book):
    score, side, status, live = observation
    check(
        status == "active"
        and live == 1
        and plan["side"] == side
        and plan["why"] == "child"
        and plan["urgency"] == "Normal",
        plan,
        observation,
    )
    if not one_tick(plan):
        return "normal"
    if (
        score in ("outside", "insufficient")
        or int(score) * (1 if side == "Buy" else -1) <= 0
    ):
        return "narrow"
    bids = [r["px"] for r in book if r["side"] == "Buy"]
    asks = [r["px"] for r in book if r["side"] == "Sell"]
    check(
        bids and asks and max(bids) == plan["bid"] and min(asks) == plan["ask"],
        owner,
        plan,
        bids,
        asks,
    )
    tickets = [r for r in book if r["source"] == "P" and r["owner"] == owner]
    check(len(tickets) == 1 and tickets[0]["side"] == side, owner, plan, tickets)
    ticket = tickets[0]
    if ticket["px"] != plan["bid" if side == "Buy" else "ask"]:
        return "direction"
    same = [r for r in book if r["side"] == side and r["px"] == ticket["px"]]
    if sum(r["owner"] == owner for r in same) != 1:
        return "front"
    if len(same) < 2:
        return "unique"
    counter = [
        r
        for r in book
        if r["side"] != side and r["px"] == plan["ask" if side == "Buy" else "bid"]
    ]
    if sum(r["qty"] for r in counter) < ticket["qty"]:
        return "crowded"
    if any(r["owner"] == owner for r in counter):
        return "depth"
    return "safe"


def inspect(plan, observation, owner, book, hit):
    result = stage(plan, observation, owner, book)
    check(not hit or result == "safe", plan, observation, owner, result)
    return "eligible" if hit else result


def classify(one, c):
    # 一分拍末快照与交易者看到一分是两个口径。首个连续竞价拍也可能看见集合竞价残留。
    if not one and not c.get("narrow"):
        return "no_one"
    return next((s for s in reversed(STAGES) if c.get(s)), "no_normal")


def scan(job):
    root, arm, seed, days = job
    key = Path("base") / f"arm-{arm}" / str(seed)
    orders, _ = load_tape((root / "tape" / key).with_suffix(".csv"))
    with (root / "complete" / key).with_suffix(".log").open() as f:
        table, _, candidates, _, _ = parse(
            line for line in f if line.startswith(("CR30,", "P29,", "C30P,"))
        )
    reports = []
    for stock_day in days:
        d = stock_day["day"]
        live = [r for r in orders.values() if day(r["t"]) == d]
        hits = {(r["t"], r["owner"]) for r in candidates if day(r["t"]) == d}
        c = Counter()
        snapshots = {}
        for (t, owner), p in table["C30P"].items():
            if day(t) != d or p["urgency"] != "Normal" or p["why"] != "child":
                continue
            if t not in snapshots and one_tick(p):
                snapshots[t] = visible(live, t)
            result = inspect(
                p,
                table["P29"][t, owner],
                owner,
                snapshots.get(t, ()),
                (t, owner) in hits,
            )
            c.update(STAGES[: STAGES.index(result) + 1])
        check(c["eligible"] == len(hits), arm, seed, d, c, hits)
        one = stock_day["one"]
        reports.append(
            dict(
                arm=arm,
                seed=seed,
                day=d,
                date=stock_day["date"],
                one=one,
                label=classify(one, c),
                **{s: c[s] for s in STAGES},
            )
        )
    return reports


def summarize(root, source, out):
    samples = defaultdict(list)
    for r in read(source):
        if r["arm"] in (16, 316):
            samples[r["arm"], r["seed"]].append(r)
    jobs = [(root, a, s, rows) for (a, s), rows in samples.items()]
    with ProcessPoolExecutor(min(12, len(jobs))) as pool:
        rows = [r for batch in pool.map(scan, jobs) for r in batch]
    out.mkdir(exist_ok=False)
    write(out / "gates.csv", rows)
    summary = []
    for a in (16, 316):
        group = [r for r in rows if r["arm"] == a]
        row = dict(
            arm=a,
            days=len(group),
            one=sum(r["one"] > 0 for r in group),
            **{s: sum(r[s] > 0 for r in group) for s in STAGES},
            **{s + "_visits": sum(r[s] for r in group) for s in STAGES},
        )
        print(row, Counter(r["label"] for r in group))
        summary.append(row)
    write(out / "stages.csv", summary)


if __name__ == "__main__":
    summarize(*map(Path, sys.argv[1:]))
