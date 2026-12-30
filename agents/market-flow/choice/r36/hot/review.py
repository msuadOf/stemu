"""只在复盘阶段按账户和委托号还原外量，复核个人卖出实成率和同价互认。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from math import ceil
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r35/hot"))
from mutual import (
    pairs,
    mutual as mutual,
    CODES,
    SEEDS,
    stamp,
    check,
    write,
    compare,
    flips,
)
from personal import inputs, evaluate, signals, visible, settle, concurrent, unique

PARENTS = [("base", "hot_base"), ("bp_offset", "hot_bp"), ("cage_wide10", "hot_test")]


def required(need, size, sent, done, stable):
    check(
        need > 0 and size > 0 and sent >= done >= 0 and stable >= 0,
        need,
        size,
        sent,
        done,
        stable,
    )
    if not stable:
        return need
    return ceil(
        need * (1 + size / (stable + size)) * (1 + (sent - done) / (sent + size))
    )


def changes(run, need, size, sent, done, low):
    # 固定本次实际盘口，去掉个人卖出未成项后复算，仅表示本次门槛的敏感性。
    if run < need:
        return "waiting"
    if run < required(need, size, 0, 0, low):
        return "volume"
    return "memory" if run < required(need, size, sent, done, low) else "ready"


def reference(rows):
    with (
        Path(__file__).resolve().parents[2] / "r35/hot/results/seeds.csv"
    ).open() as f:
        old = {
            (r["version"], int(r["arm"]), int(r["seed"])): r for r in csv.DictReader(f)
        }
    for r in rows:
        if r["version"] not in ("base", "bp_offset"):
            continue
        prior = old[r["version"], r["arm"], r["seed"]]
        for name in (
            "orders",
            "rescue",
            "filled",
            "multi",
            "triple",
            "mutual",
            "turns",
            "turns10",
        ):
            check(r[name] == int(prior[name]), r, prior)
        check(
            r["confirmed"] == int(prior["sell_ready"])
            and r["review"] == int(prior["sell_ready"]) + int(prior["sell_wait"]),
            r,
            prior,
        )


def continuity(values, size):
    run, low, prior = 0, 0, 0
    for bid, q in values:
        check((bid == 0) == (q == 0) and q >= 0 and bid >= 0, bid, q)
        if q * 4 < size:
            run, low = 0, 0
        elif prior == bid and run:
            run, low = run + 1, min(low, q)
        else:
            run, low = 1, q
        prior = bid
    return run, low


class Fill:
    """按交易日、账户和股票计数，部分成交按真实卖腿数量累积。"""

    def __init__(self):
        self.sent = Counter()
        self.done = Counter()
        self.tickets = {}
        self.executed = Counter()

    def add(self, order, day, owner, stock, qty):
        key = (day, owner, stock)
        unique(self.tickets, order, (key, qty))
        self.sent[key] += qty

    def execute(self, order, qty):
        key, limit = self.tickets[order]
        check(0 < qty <= limit - self.executed[order], order, qty)
        self.executed[order] += qty
        self.done[key] += qty

    def total(self, day, owner, stock):
        k = (day, owner, stock)
        return self.sent[k], self.done[k]


def prefix(first, second, delayed):
    n, split = compare(first, second)
    check(not split or (delayed and min(delayed) <= split), split, delayed[:1])
    return n, split


def study(path, v, a, s, changed):
    account, decisions, sells = inputs(path)
    starts, _, views, prices, _ = signals(path, True)
    extra = {}
    facts = []
    with path.open() as source:
        for line in source:
            if line.startswith("Y36,"):
                t, o, i, k, *record = map(int, line.split(",")[1:])
                unique(extra, (t, k), (o, i, *record))
            elif line.startswith("F31,"):
                facts.append(line)
    check(account and facts and (changed or not extra), v, a, s)
    book = {}
    fills = Fill()
    actions = []
    rescues = {}
    history = defaultdict(list)
    details = []
    sales = defaultdict(list)
    times = sorted(views, reverse=True)
    opened = starts.copy()
    meta = dict(version=v, arm=a, seed=s)

    def observe(before):
        while times and times[-1] <= before:
            t = times.pop()
            for o, i, k, born, price, q, bid, reason in views[t]:
                check(book[k] == [o, i, price, q] and rescues[k]["start"] == born, t, k)
                bids = [(p, u, n) for u, j, p, n in book.values() if i == j]
                projected = visible(bids, o, True)
                px, depth = projected[0] if projected else (0, 0)
                check(px == bid, px, bid)
                evidence = history[k]
                evidence.append((t, q, bid, depth))
                size, confidence = account[o]
                budget, idle, run, need, old_ready, why = evaluate(
                    born, rescues[k]["qty"], price, size, confidence, evidence
                )
                streak, low = continuity([(p, x) for _, _, p, x in evidence], size)
                check((run, why) == (streak, reason), k, run, why, reason)
                fields = decisions.pop((t, k))
                sell = fields[-2]
                day = (t - 1) // 255 + 1
                sent, done = fills.total(day, o, i)
                proposed = 0
                threshold = need
                if sell and changed:
                    raw = extra.pop((t, k))
                    proposed = raw[2]
                    threshold = required(need, proposed, sent, done, low)
                    check(
                        raw == (o, i, proposed, sent, done, low, need, threshold),
                        raw,
                        low,
                        sent,
                        done,
                        threshold,
                    )
                ready = run >= threshold
                check(
                    fields
                    == (o, i, depth, budget, idle, run, threshold, sell, int(ready)),
                    t,
                    k,
                    fields,
                )
                check(((t, o, i) in sells) == bool(sell and ready), t, o, i, ready)
                if sell:
                    details.append(
                        dict(
                            **meta,
                            owner=o,
                            code=CODES[i],
                            order=k,
                            day=day,
                            tick=t,
                            minute=(t - 1) % 255 + 1,
                            age=t - born,
                            left=q,
                            price=price,
                            bid=bid,
                            depth=depth,
                            stable=low,
                            slice=proposed if changed else "",
                            sent=sent,
                            done=done,
                            budget=budget,
                            idle=idle,
                            support=run,
                            old=need,
                            stage=changes(run, need, proposed, sent, done, low)
                            if changed
                            else "",
                            required=threshold,
                            sell=sell,
                            ready=int(ready),
                            deferred=int(old_ready and not ready),
                            reason=reason,
                        )
                    )

    for line in facts:
        t = stamp(line)
        observe(t)
        ((kind, x),) = json.loads(line.split(",", 3)[3]).items()
        q = int(x["qty"])
        if kind == "Submitted":
            k, o, i = x["order"], int(x["account"]), x["code"]
            if x["motive"] == {"Hot": {"style": "Momentum"}}:
                actions.append((t, o, i, x["side"]))
                if x["side"] == "Sell":
                    fills.add(k, (t - 1) // 255 + 1, o, i, q)
                    sales[t, o, i].append(k)
            if x["side"] == "Buy" and k in prices:
                unique(book, k, [o, i, prices[k], q])
                if (t, o, i) in opened:
                    opened.remove((t, o, i))
                    unique(
                        rescues,
                        k,
                        dict(
                            **meta,
                            owner=o,
                            code=CODES[i],
                            order=k,
                            price=prices[k],
                            qty=q,
                            remaining=q,
                            filled=0,
                            start=t,
                            end=0,
                            reason="",
                        ),
                    )
        elif kind == "Terminated":
            k = x["order"]
            if k in book:
                check(book.pop(k)[3] == q, k, q)
                if k in rescues:
                    settle(rescues[k], t, q, x["reason"])
        else:
            check(kind == "Execution", line)
            for k in (x["maker"], x["taker"]):
                if k in fills.tickets:
                    fills.execute(k, q)
                if k in book:
                    book[k][3] -= q
                    check(book[k][3] >= 0, k, q)
                    if k in rescues:
                        settle(rescues[k], t, q, kind)
                    if not book[k][3]:
                        del book[k]
    observe(6376)
    check(
        not opened
        and not decisions
        and not extra
        and not book
        and all(r["end"] for r in rescues.values()),
        v,
        a,
        s,
    )
    for r in details:
        ids = sales[r["tick"], r["owner"], CODES.index(r["code"])]
        check(not ids or r["ready"], r, ids)
        rescue = rescues[r["order"]]
        r.update(
            rescue_end=rescue["end"],
            rescue_reason=rescue["reason"],
            rescue_remaining=rescue["remaining"],
            offered=sum(fills.tickets[k][1] for k in ids),
            executed=sum(fills.executed[k] for k in ids),
        )
    orders = list(rescues.values())
    multi, triple = concurrent(orders)
    hits = pairs(orders, details, facts, path, v)
    for x in hits:
        t = (x["day"] - 1) * 255 + x["tick"]
        ids = sales[t, x["owner"], CODES.index(x["code"])]
        check(x["sale_filled"] == sum(fills.executed[k] for k in ids), x)
    turns = flips(actions)
    delayed = [r["tick"] for r in details if r["deferred"]]
    stats = dict(
        **meta,
        orders=len(actions),
        rescue=len(orders),
        filled=sum(x["reason"] == "Filled" for x in orders),
        multi=multi,
        triple=triple,
        mutual=len(hits) // 2,
        turns=sum(x[-1] <= 2 for x in turns),
        turns10=len(turns),
        review=len(details),
        deferred=len(delayed),
        volume=sum(x["stage"] == "volume" for x in details),
        memory=sum(x["stage"] == "memory" for x in details),
        prior_sale=sum(x["sent"] > 0 for x in details),
        confirmed=sum(x["ready"] for x in details),
        offered=sum(x["offered"] for x in details),
        executed=sum(x["executed"] for x in details),
    )
    check(stats["deferred"] == stats["volume"] + stats["memory"], stats)
    return stats, details, hits, facts, delayed


def run(job):
    root, a, s, variants = job
    totals, details, hits = [], [], []
    for prior, v in variants:
        base = None
        for name in (prior, v):
            path = root / name / f"arm-{a}" / f"{s}.log"
            stats, rows, both, facts, delayed = study(path, name, a, s, name == v)
            if base is None:
                base = facts
            same, split = prefix(base, facts, delayed)
            stats.update(same=same, split=split)
            totals.append(stats)
            details.extend(rows)
            hits.extend(both)
    return totals, details, hits


def main(root, out):
    print("14 路复核三组成对实验，合计 84 局", flush=True)
    with ProcessPoolExecutor(14) as pool:
        results = list(
            pool.map(run, [(root, a, s, PARENTS) for a in (16, 316) for s in SEEDS])
        )
    out.mkdir()
    for index, tag in enumerate(("seeds", "reviews", "mutual")):
        rows = [row for result in results for row in result[index]]
        if tag == "seeds":
            check(len(rows) == 84, len(rows))
            reference(rows)
        write(out / f"{tag}.csv", rows)
        print(tag, len(rows), flush=True)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
