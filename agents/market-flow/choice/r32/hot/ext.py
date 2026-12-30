"""按公开委托和逐笔执行回放。区分同历史信号修正与已分叉路径的执行后果。"""

from pathlib import Path
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import json
import csv
from itertools import zip_longest

R31 = Path(__file__).resolve().parents[2] / "r31"
sys.path[:0] = [str(R31 / "hot"), str(R31 / "lab")]
from life import check, CODES, SEEDS, absolute, unique, parse_view, write, day  # noqa: E402
from shadow import visible, imbalance  # noqa: E402
from sole import turns  # noqa: E402


def project(owner, bids, asks):
    bid = visible(bids, None, True)
    price, q = bid[0]
    mine = sum(qty for p, o, qty in bids if p == price and o == owner)
    ext = visible(bids, owner, True)
    external = max((p for p, o, _ in bids if o != owner), default=0)
    return (
        price,
        q,
        mine,
        ext[0][0] if ext else 0,
        imbalance(ext, visible(asks, None, False)),
        external,
    )


def signals(book, sell, buy, changed, floor=0, free=1):
    price, total, mine, next_bid, ratio, _ = book
    check(0 < mine <= total, book)
    if mine < total:
        check(not sell or sell == price, book, sell)
        return "mixed"
    executable = bool(free and next_bid > floor + 2 and ratio >= -0.55)
    if changed:
        check(
            not buy and sell == (next_bid if executable else 0),
            book,
            sell,
            buy,
        )
        return "sell" if sell else "hold"
    return "sell" if executable else "hold"


def stamp(line):
    _, d, m, _ = line.split(",", 3)
    return absolute(int(d), int(m))


def compare(a, b):
    n = 0
    for u, v in zip_longest(a, b):
        if u != v:
            return n, min(stamp(r) for r in (u, v) if r)
        n += 1
    return n, 0


def observations(path):
    styles = {}
    down = {}
    proposed = defaultdict(list)
    shadow = {}
    prices = {}
    facts = []
    with path.open() as f:
        for r in f:
            if r.startswith("HP31,"):
                _, t, o, style, n, threshold, *_ = r.split(",")
                check(float(threshold) == 0.03 and int(n) == 20, r)
                check(styles.setdefault(o, style) == style, r)
            elif r.startswith("H31,"):
                _, t, o, _, n, p, _, last, _ = r.split(",", 8)
                if (
                    styles[o] == "Momentum"
                    and 16 <= (int(t) - 1) % 255 + 1 <= 252
                    and int(n) >= 2
                    and (int(last) - int(p)) / int(p) < -0.03
                ):
                    key, v = parse_view(r)
                    unique(down, key, v)
            elif r.startswith("HO31,"):
                _, t, o, i, side, p, q = r.split(",")
                proposed[int(t), int(o), int(i)].append((side, int(p), int(q)))
            elif r.startswith("X32,"):
                _, t, o, i, p, q, b, ratio = r.split(",")
                unique(
                    shadow,
                    (int(t), int(o), int(i)),
                    (int(p), int(q), int(b), float(ratio)),
                )
            elif r.startswith("K31,"):
                _, k, p, _, _ = r.split(",")
                unique(prices, int(k), int(p))
            elif r.startswith("F31,"):
                facts.append(r)
    check(len(styles) == 6 and down and facts, path)
    return down, proposed, shadow, prices, facts


def trial(path, arm, seed, version):
    down, proposed, shadow, prices, facts = observations(path)
    active = defaultdict(list)
    sell_count = 0
    for (t, o, i), v in down.items():
        ops = proposed[t, o, i]
        selling = ops and ops[0][0] == "Sell"
        if selling:
            sell_count += 1
            check(v.bid and v.free, ops, v)
        if selling or (v.orders and v.bid):
            active[t].append((o, i, v, ops))
    rows = []
    ticks = sorted(active, reverse=True)
    orders = {}
    hot = {}

    def drain(t):
        while ticks and ticks[-1] <= t:
            now = ticks.pop()
            for o, i, v, ops in active[now]:
                bids, asks = [], []
                for k, (j, owner, side, p, q) in orders.items():
                    if i == j:
                        (bids if side == "Buy" else asks).append((p, owner, q))
                book = project(o, bids, asks)
                p, q, mine, b, ratio, best = book
                check(
                    (p, q) == (v.bid, v.bq)
                    and imbalance(visible(bids, None, True), visible(asks, None, False))
                    == v.imbalance,
                    book,
                    v,
                )
                if not mine:
                    continue
                if q == mine and version != "sole":
                    check(shadow.pop((now, o, i)) == (p, q, b, ratio), book, now, o, i)
                sell = ops[0][1] if ops and ops[0][0] == "Sell" else 0
                buy = ops[0][1] if ops and ops[0][0] == "Buy" else 0
                result = signals(
                    book, sell, buy, version == "ext_book", v.floor, v.free
                )
                owned = [
                    k
                    for k, (j, owner, side, price, _) in orders.items()
                    if j == i and owner == o and side == "Buy" and price == p
                ]
                check(owned and all(k in hot for k in owned), owned)
                rows.append(
                    dict(
                        arm=arm,
                        seed=seed,
                        version=version,
                        tick=now,
                        owner=o,
                        code=CODES[i],
                        bid=p,
                        depth=q,
                        mine=mine,
                        external=b,
                        best_any=best,
                        imbalance=v.imbalance,
                        external_ratio=ratio,
                        proposed_sell=sell,
                        proposed_buy=buy,
                        rule=result,
                        old_ids=owned,
                        proposed_qty=ops[0][2] if ops else 0,
                        sellable=v.free,
                    )
                )

    for line in facts:
        t = stamp(line)
        drain(t)
        ((kind, r),) = json.loads(line.split(",", 3)[3]).items()
        q = int(r["qty"])
        if kind == "Submitted":
            k = r["order"]
            if k in prices:
                unique(
                    orders,
                    k,
                    [r["code"], int(r["account"]), r["side"], prices.pop(k), q],
                )
            if r["motive"] == {"Hot": {"style": "Momentum"}}:
                check(k in orders, k, r)
                unique(
                    hot,
                    k,
                    dict(
                        t=t,
                        o=int(r["account"]),
                        i=r["code"],
                        side=r["side"],
                        p=orders[k][3],
                        qty=q,
                        cancel=0,
                        active=0,
                        passive=0,
                        auction=0,
                        ended=0,
                    ),
                )
        elif kind == "Terminated":
            k = r["order"]
            if r["reason"] != "Aborted":
                check(orders.pop(k)[4] == q, line)
            if k in hot:
                hot[k]["cancel"] = int(r["reason"] == "Voluntary")
                hot[k]["ended"] = t
        else:
            check(kind == "Execution", line)
            for k in (r["maker"], r["taker"]):
                orders[k][4] -= q
                check(orders[k][4] >= 0, line)
                if k in hot:
                    a = hot[k]
                    field = (
                        "auction"
                        if (t - 1) % 255 + 1 in (10, 255)
                        else ("active" if r["side"] == a["side"] else "passive")
                    )
                    a[field] += q
                    if orders[k][4] == 0:
                        a["ended"] = t
                if not orders[k][4]:
                    del orders[k]
    drain(6376)
    check(
        not shadow and not orders and all(x["ended"] for x in hot.values()),
        len(shadow),
        len(orders),
        path,
    )
    for r in rows:
        ids = r.pop("old_ids")
        r["old_ids"] = "|".join(map(str, ids))
        r["old_cancel_now"] = sum(
            hot[k]["ended"] == r["tick"] and hot[k]["cancel"] for k in ids
        )
        r["old_last_end"] = max(hot[k]["ended"] for k in ids)
        current = [
            x
            for x in hot.values()
            if (x["t"], x["o"], CODES[x["i"]]) == (r["tick"], r["owner"], r["code"])
        ]
        r["submitted"] = len(current)
        r["active_now"] = sum(x["active"] for x in current)
        if version == "ext_book" and not r["external"]:
            check(not current and not r["old_cancel_now"], r)
    actions = [(x["t"], x["o"], x["i"], x["side"]) for x in hot.values()]
    stats = dict(
        arm=arm,
        seed=seed,
        version=version,
        orders=len(hot),
        voluntary=sum(x["cancel"] for x in hot.values()),
        turns=turns(actions),
        sell_obs=sell_count,
        active_buy=sum(x["active"] for x in hot.values() if x["side"] == "Buy"),
        active_sell=sum(x["active"] for x in hot.values() if x["side"] == "Sell"),
        own_only=sum(r["mine"] == r["depth"] for r in rows),
        empty=sum(not r["external"] for r in rows),
        empty_sell=sum(not r["external"] and r["proposed_sell"] > 0 for r in rows),
    )
    cancels = Counter()
    for x in hot.values():
        if x["cancel"]:
            cancels[day(x["ended"]), x["o"], CODES[x["i"]], x["side"]] += 1
    by_owner = [
        dict(
            arm=arm,
            seed=seed,
            version=version,
            day=d,
            owner=o,
            code=c,
            side=side,
            cancels=q,
        )
        for (d, o, c, side), q in sorted(cancels.items())
    ]
    return stats, rows, facts, by_owner


def audit(job):
    root, a, s = job
    out = []
    owners = []
    rows = []
    original = None
    for v in ("base", "sole", "ext_book"):
        path = (
            (root.parent / "astra-r31" if v == "sole" else root)
            / v
            / f"arm-{a}"
            / f"{s}.log"
        )
        stats, found, facts, events = trial(path, a, s, v)
        if v == "base":
            original = facts
        stats["prefix"], stats["first_diff"] = compare(original, facts)
        rows += found
        out.append(stats)
        owners += events
    return out, rows, owners


def main(root, target):
    print("14 路按订单号扣除本人真实买单余量，追踪首次分叉", flush=True)
    with ProcessPoolExecutor(14) as pool:
        batches = list(
            pool.map(audit, [(root, a, s) for a in (16, 316) for s in SEEDS])
        )
    target.mkdir()
    for k, name in enumerate(("trial", "signals", "cancels")):
        rows = [r for b in batches for r in b[k]]
        if k == 0:
            with (R31 / "results/turns.csv").open() as f:
                prev = {(int(r["arm"]), int(r["seed"])): r for r in csv.DictReader(f)}
            for r in rows:
                v = r["version"]
                if v == "ext_book":
                    continue
                old = prev[r["arm"], r["seed"]]
                check(
                    all(
                        r[k] == int(old[f"{v}_{field}"])
                        for k, field in [
                            ("orders", "orders"),
                            ("voluntary", "cancel"),
                            ("turns", "turn"),
                        ]
                    ),
                    r,
                    old,
                )
        write(target / f"{name}.csv", rows)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
