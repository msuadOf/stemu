"""以原始 F31 逐单重建五档与最近实成，再复算退出和换向。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import json
from math import ceil
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r33/hot"))
from watch import (
    signals,
    settle,
    confirm,
    review,
    CODES,
    SEEDS,
    visible,
    trial,
    stamp,
    check,
    compare,
    unique,
    write,
)  # noqa: E402


def evaluate(start, qty, price, size, conviction, evidence):
    latest = prev = start
    external = run = 0
    for now, left, bid, depth in evidence:
        check(now > prev and 0 < left <= qty and (bid == 0) == (depth == 0), evidence)
        if left < qty:
            latest = now
        run = (run + 1 if bid == external else 1) if depth * 4 >= size else 0
        external, prev, qty = bid, now, left
    threshold = ceil(1 + 2 * conviction)
    budget = ceil(20 * (1 + conviction) / (1 + qty / size))
    ready = run >= threshold
    reason = "stay"
    if ready and external > price:
        reason = "outbid"
    elif 2 * prev - start - latest >= 2 * budget:
        reason = "cost"
    return budget, prev - latest, run, threshold, ready, reason


def flips(actions):
    latest = {}
    hits = []
    for t, o, i, side in actions:
        d = (t - 1) // 255
        if (o, i, d) in latest:
            prev, leg = latest[o, i, d]
            check(prev <= t, t, prev)
            if side != leg and t - prev <= 10:
                hits.append((t, o, i, t - prev))
        latest[o, i, d] = t, side
    return hits


def concurrent(records):
    groups = defaultdict(set)
    for r in records:
        if r["reason"] == "Voluntary":
            groups[r["end"], r["code"], r["price"]].add(r["owner"])
    return tuple(sum(len(x) >= count for x in groups.values()) for count in (2, 3))


def disappeared(rows, before, after):
    """按本人真实撤余量核对整档撤空。拍末是否有新承接另算。"""
    groups = defaultdict(list)
    for r in rows:
        if r["reason"] == "Voluntary":
            groups[r["end"], r["code"], r["price"]].append(r)
    lost = blank = 0
    for (t, c, p), batch in groups.items():
        if len({r["owner"] for r in batch}) < 2:
            continue
        if before[t, c] == (p, sum(r["remaining"] for r in batch)):
            lost += 1
            blank += int(after[t, c] is None)
    return lost, blank


def inputs(path):
    accounts = {}
    reviews = {}
    sells = set()
    with path.open() as f:
        for line in f:
            if line.startswith("HP31,"):
                _, t, o, style, horizon, _, conviction, size, *_ = line.split(",")
                if style == "Momentum":
                    k = int(o)
                    x = (int(size), float(conviction))
                    check(int(horizon) == 20 and accounts.setdefault(k, x) == x, line)
            elif line.startswith("Y34,"):
                t, o, i, k, *fields = map(int, line.split(",")[1:])
                unique(reviews, (t, k), (o, i, *fields))
            elif line.startswith("HO31,"):
                _, t, o, i, side, *_ = line.split(",")
                if side == "Sell":
                    sells.add((int(t), int(o), int(i)))
    return accounts, reviews, sells


def study(path, arm, seed, variant):
    stats, book, facts, _ = trial(path, arm, seed, variant)
    check(
        not stats["empty_sell"]
        and not any(x["submitted"] for x in book if not x["external"]),
        path,
    )
    personal = variant == "personal"
    starts, blocked, views, prices, moments = signals(path, True)
    account, decisions, sells = inputs(path)
    trace, active, rescues, expected = [], {}, {}, starts.copy()
    before = {}
    live_views = defaultdict(set)
    history = defaultdict(list)
    actions = []
    ticks = sorted(views, reverse=True)

    def observe(t):
        while ticks and ticks[-1] <= t:
            now = ticks.pop()
            for o, i, k, born, price, q, bid, reason in views[now]:
                r = rescues[k]
                check(
                    active[k] == [o, i, price, q]
                    and (r["start"], r["remaining"]) == (born, q),
                    k,
                    now,
                )
                bids = [(p, a, n) for a, j, p, n in active.values() if i == j]
                before[now, CODES[i]] = visible(bids, None, True)[0]
                levels = visible(bids, o, True)
                px, depth = levels[0] if levels else (0, 0)
                check(px == bid, k, now, bid, levels)
                live_views[k].add(now)
                if personal:
                    history[k].append((now, q, bid, depth))
                    budget, idle, streak, need, ready, why = evaluate(
                        born, r["qty"], price, *account[o], history[k]
                    )
                    fields = decisions.pop((now, k))
                    sale = fields[-2]
                    check(
                        fields
                        == (o, i, depth, budget, idle, streak, need, sale, int(ready))
                        and why == reason,
                        fields,
                        k,
                        why,
                        reason,
                    )
                    check(
                        ((now, o, i) in sells) == bool(sale and ready),
                        now,
                        k,
                        sale,
                        ready,
                    )
                    r["held_sells"] += int(sale and not ready)
                    r["confirmed"] += int(sale and ready)
                    r.update(budget=budget, idle=idle, required=need, support=streak)
                    if reason != "stay" or sale or idle == 0 or now == born + 1:
                        trace.append(
                            dict(
                                arm=arm,
                                seed=seed,
                                owner=o,
                                code=CODES[i],
                                order=k,
                                tick=now,
                                age=now - born,
                                left=q,
                                price=price,
                                bid=bid,
                                depth=depth,
                                budget=budget,
                                idle=idle,
                                support=streak,
                                required=need,
                                sell=sale,
                                ready=int(ready),
                                reason=reason,
                            )
                        )
                else:
                    check(review(now - born, price, bid) == reason, now, k)
                r["seen"] += 1
                if reason != "stay":
                    check(not r["due"], r)
                    r.update(due=now, why=reason)

    for line in facts:
        t = stamp(line)
        observe(t)
        ((kind, x),) = json.loads(line.split(",", 3)[3]).items()
        q = int(x["qty"])
        if kind == "Submitted":
            k, o, i = x["order"], int(x["account"]), x["code"]
            if x["motive"] == {"Hot": {"style": "Momentum"}}:
                actions.append((t, o, i, x["side"]))
            if x["side"] == "Buy" and k in prices:
                unique(active, k, [o, i, prices[k], q])
                if (t, o, i) in expected:
                    expected.remove((t, o, i))
                    check(x["motive"] == {"Hot": {"style": "Momentum"}}, x)
                    unique(
                        rescues,
                        k,
                        dict(
                            arm=arm,
                            seed=seed,
                            version=variant,
                            owner=o,
                            code=CODES[i],
                            order=k,
                            start=t,
                            price=prices[k],
                            qty=q,
                            remaining=q,
                            filled=0,
                            end=0,
                            reason="",
                            seen=0,
                            due=0,
                            why="",
                            held_sells=0,
                            confirmed=0,
                        ),
                    )
        elif kind == "Terminated":
            k = x["order"]
            if k in active:
                check(active.pop(k)[3] == q, line)
                if k in rescues:
                    settle(rescues[k], t, q, x["reason"])
        else:
            check(kind == "Execution", line)
            k = x["taker"]
            if k in active:
                active[k][3] -= q
                if k in rescues:
                    settle(rescues[k], t, q, kind)
                if not active[k][3]:
                    del active[k]
    observe(6376)
    check(
        not active
        and not expected
        and not decisions
        and all(r["end"] for r in rescues.values()),
        path,
    )
    explained = set()
    rows = list(rescues.values())
    for k, r in rescues.items():
        owner, code, start = r["owner"], r["code"], r["start"]

        def same(events):
            return {t for t, o, i in events if o == owner and CODES[i] == code}

        hits = confirm(
            moments[owner, code, (start - 1) // 255],
            live_views[k],
            same(starts),
            same(blocked),
            r["due"],
            start,
            r["end"],
        )
        explained.update((t, owner, CODES.index(code)) for t in hits)
        if r["due"]:
            check(r["reason"] == "Voluntary" and r["end"] == r["due"], r)
        r["age"] = r["end"] - start
    check(explained == blocked, path)
    turns = flips(actions)
    check(
        len(actions) == stats["orders"]
        and sum(gap <= 2 for *_, gap in turns) == stats["turns"],
        path,
    )
    counts = Counter(r["reason"] for r in rows)
    two, three = concurrent(rows)
    after = {}
    if two:
        with path.with_suffix(".minute").open() as f:
            for row in csv.DictReader(f):
                key = (int(row["day"]) - 1) * 255 + int(row["tick"]), row["code"]
                if key in before:
                    unique(after, key, int(row["bid"]) if row["bid"] else None)
    lost, blank = disappeared(rows, before, after)
    stats.update(
        lost=lost,
        blank=blank,
        turns10=len(turns),
        rescue=len(rows),
        filled=counts["Filled"],
        cancel=counts["Voluntary"],
        day_end=counts["DayEnd"],
        max_age=max((r["age"] for r in rows), default=0),
        observed=sum(r["seen"] for r in rows),
        multi=two,
        triple=three,
        sell_wait=sum(r["held_sells"] for r in rows),
        sell_ready=sum(r["confirmed"] for r in rows),
        suppressed=len(blocked),
    )
    details = [
        dict(
            arm=arm,
            seed=seed,
            version=variant,
            owner=o,
            code=CODES[i],
            day=(t - 1) // 255 + 1,
            tick=(t - 1) % 255 + 1,
            gap=gap,
        )
        for t, o, i, gap in turns
    ]
    return stats, rows, trace, details, facts


def run(job):
    root, a, s = job
    entries = [[], [], [], []]
    reference = None
    for v in ("ext_exit", "personal"):
        path = root / v / f"arm-{a}" / f"{s}.log"
        stats, orders, trace, turns, facts = study(path, a, s, v)
        if v == "ext_exit":
            with (root.parent / "astra-r33" / v / f"arm-{a}" / f"{s}.log").open() as f:
                check(facts == [x for x in f if x.startswith("F31,")], path)
            reference = facts
        else:
            stats["prefix"], stats["first_diff"] = compare(reference, facts)
        for dest, source in zip(entries, ([stats], orders, trace, turns), strict=True):
            dest.extend(source)
    return entries


def main(root, out):
    print("14 路逐笔复核动量自救、换向和同价同拍撤出", flush=True)
    with ProcessPoolExecutor(14) as pool:
        data = list(pool.map(run, [(root, a, s) for a in (16, 316) for s in SEEDS]))
    out.mkdir()
    for j, name in enumerate(("seeds", "orders", "reviews", "turns")):
        write(out / f"{name}.csv", [r for chunk in data for r in chunk[j]])
    with (out / "seeds.csv").open() as f:
        seeds = list(csv.DictReader(f))
    for a in ("16", "316"):
        for v in ("ext_exit", "personal"):
            subset = [r for r in seeds if r["version"] == v and r["arm"] == a]
            print(
                a,
                v,
                {
                    k: (max if k == "max_age" else sum)(int(row[k]) for row in subset)
                    for k in subset[0]
                    if k not in ("arm", "seed", "version", "prefix", "first_diff")
                },
            )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
