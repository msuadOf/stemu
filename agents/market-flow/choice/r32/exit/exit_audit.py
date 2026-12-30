"""查明无估值计划的原始信号、复核时点、卖出实成和股价下行风险。"""

import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import csv
import json

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r31/inst"))
from inspect_inst import (
    STYLES,
    CODES,
    SEEDS,
    check,
    check_submissions,
    fact,
    write,
    unique,
    blend,
)  # noqa: E402
from cycles import Book, parse  # noqa: E402


def classify(score, threshold):
    if score is None:
        return "unknown"
    if score >= threshold:
        return "buy"
    if score <= -threshold:
        return "sell"
    return "weak"


def admission(p, d, style, score, cut, held, sellable, qty):
    values, w = d
    check(p == (style, score, cut, held, "Sell", "missing") and style in STYLES[:-1], p)
    check(
        values[0] is None
        and sum(w) == 10000
        and blend(values, w) == score
        and score <= -cut < 0,
        p,
        d,
    )
    check(0 < sellable <= held and 0 < qty <= held, held, sellable, qty)
    return True


def runs(values):
    best = current = 0
    for flag in values:
        current = current + 1 if flag else 0
        best = max(current, best)
    return best


def records(rows, seed, stock):
    seq = [r for r in rows if r["code"] == CODES[stock]]
    check(len(seq) == 25 and all(int(r["seed"]) == seed for r in seq), seed, stock)
    check(
        all(
            r["close"] == s["prev"] and r["date"] < s["date"]
            for r, s in zip(seq, seq[1:])
        ),
        seed,
        stock,
    )
    lower = [int(r["lower_qty"]) > 0 for r in seq]
    down = [int(r["close"]) < int(r["prev"]) for r in seq]
    return dict(
        down=sum(down),
        streak=runs(down),
        touch=sum(lower),
        touch_streak=runs(lower),
        zero=sum(int(r["qty"]) == 0 for r in seq),
        last_bp=round(10000 * (int(seq[-1]["close"]) / int(seq[0]["prev"]) - 1)),
        volume=sum(int(r["qty"]) for r in seq),
    )


def tracked(o, i):
    return 501 <= o <= 525 and STYLES[(o - 501) % 5] != "ActiveTrader" and i in (2, 3)


def settle(book, steps, reservations, observations):
    # 提交挂卖占用可卖股，撤余释放，卖出成交同时减少持仓和在途。次日只解冻当日买入。
    pending = 0
    for t in sorted(set(steps) | set(reservations) | set(observations)):
        if t in observations:
            ready = (
                book.held
                if (t - 1) // 255 != (book.latest - 1) // 255
                else book.sellable
            )
            check(
                observations[t] == (book.held, ready - pending),
                t,
                observations[t],
                book.held,
                ready,
                pending,
            )
        pending += reservations.get(t, 0)
        if t in steps:
            step = steps[t]
            book.apply(t, step.buy, step.sell, step.first)
            pending -= step.sell
        check(0 <= pending <= book.held, t, pending, book.held)
    check(pending == 0, pending)


def cross(prev, trades):
    for fill in trades:
        if fill[6] * 10 <= prev * 9:
            return fill
    raise ValueError("收跌至少一成却没有相应实成")


def audit(job):
    root, v, arm, seed = job
    stem = root / v / f"arm-{arm}" / str(seed)
    path = stem.with_suffix(".log")
    with stem.with_suffix(".csv").open() as f:
        bars = list(csv.DictReader(f))
    plans, observed, signals, orders = {}, {}, {}, {}
    break_days = {}
    for i in (2, 3):
        for d, r in enumerate((r for r in bars if r["code"] == CODES[i]), 1):
            if int(r["close"]) * 10 <= int(r["prev"]) * 9:
                break_days[d, i] = (int(r["prev"]), int(r["close"]), [])
    counts = defaultdict(Counter)
    by_plan = defaultdict(list)
    expected = []
    reserved = defaultdict(Counter)
    ids = set()
    with path.open() as f:
        for line in f:
            if line.startswith("F31,"):
                fact(line, orders, by_plan)
                if '"Terminated"' in line or (
                    '"Submitted"' in line and '"side":"Sell"' in line
                ):
                    _, d, t, body = line.split(",", 3)
                    ((kind, row),) = json.loads(body).items()
                    o, i, oid = int(row["account"]), row["code"], row["order"]
                    if not tracked(o, i):
                        continue
                    if kind == "Submitted":
                        check(oid not in ids, oid)
                        ids.add(oid)
                    if oid in ids:
                        reserved[o, i][(int(d) - 1) * 255 + int(t)] += int(
                            row["qty"]
                        ) * (1 if kind == "Submitted" else -1)
            elif line.startswith(("P29,", "D29,", "E32,")):
                r = line.strip().split(",")
                t, i, o = map(int, r[1:4])
                if not tracked(o, i):
                    check(r[0] != "E32", line)
                    continue
                key = t, i, o
                if r[0] == "E32":
                    plan, *inputs = map(int, r[5:])
                    unique(plans, (o, plan), (key, r[4], *inputs))
                elif r[0] == "D29":
                    unique(
                        signals,
                        key,
                        (
                            [int(x) if x else None for x in r[4:9]],
                            list(map(int, r[9:14])),
                        ),
                    )
                else:
                    score = None if r[5] in ("insufficient", "outside") else int(r[5])
                    cut = int(r[7])
                    check(r[4] == STYLES[(o - 501) % 5] and r[6] == "missing", line)
                    unique(observed, key, (r[4], score, cut, int(r[8]), r[9], r[6]))
                    if 16 <= (t - 1) % 255 + 1 <= 252:
                        counts[i]["observed"] += 1
                        counts[i]["signal_" + classify(score, cut)] += 1
            elif line.startswith("O,"):
                r = line.strip().split(",")
                if r[4] != "N":
                    key = int(r[1]), int(r[3])
                    if key in break_days:
                        break_days[key][2].append(
                            (
                                int(r[2]),
                                r[4],
                                r[5],
                                r[6],
                                int(r[8]),
                                int(r[9]),
                                int(r[12]),
                                int(r[14]),
                            )
                        )
                else:
                    o, i = int(r[8]), int(r[3])
                    if r[5] == "P":
                        expected.append(
                            (
                                (int(r[1]) - 1) * 255 + int(r[2]),
                                i,
                                o,
                                int(r[7]),
                                "Buy" if r[6] == "B" else "Sell",
                            )
                        )
                    if tracked(o, i) and r[5] == "T":
                        counts[i]["t_orders"] += 1
    check_submissions(orders.values(), expected)
    check(v == "exit_noval" or not plans, v, arm, seed)
    open_ticks = defaultdict(dict)
    for (o, plan), (key, style, score, cut, held, sellable, qty) in plans.items():
        t, i, _ = key
        admission(observed[key], signals[key], style, score, cut, held, sellable, qty)
        unique(open_ticks[o, i], t, (held, sellable))
        c = counts[i]
        c["plans"] += 1
        c["full_target"] += int(qty == held)
        c["day_one"] += int(t <= 255)
        c["with_orders"] += bool(by_plan[o, plan])
    samples = {}
    for oid, r in orders.items():
        o, i, t = r["owner"], r["stock"], r["tick"]
        if not tracked(o, i):
            continue
        key, style, score, cut, *_ = plans[o, r["plan"]]
        check(key[1] == i and key[0] <= t and r["side"] == "Sell", key, r)
        _, now, bar, _, side, _ = observed[t, i, o]
        check(side == "Sell" and bar == cut, r)
        signal = classify(now, cut)
        c = counts[i]
        c["orders"] += 1
        c["filled"] += r["filled"]
        c["active"] += r["active"]
        c["order_" + signal] += 1
        c["active_" + signal] += r["active"]
        c["multi"] += int(len(r["prices"]) > 1)
        if signal == "buy" and r["active"]:
            samples.setdefault(
                i,
                dict(
                    arm=arm,
                    seed=seed,
                    code=CODES[i],
                    owner=o,
                    style=style,
                    plan=r["plan"],
                    start=key[0],
                    initial=score,
                    day=(t - 1) // 255 + 1,
                    tick=(t - 1) % 255 + 1,
                    current=now,
                    order=oid,
                    qty=r["qty"],
                    active=r["active"],
                ),
            )
    steps, holding, legs, *_ = parse(path, seed, "base", False)
    for (o, i), close in holding.items():
        if not tracked(o, i):
            continue
        book = Book(close, legs[1, o, i, 0, 0], legs[1, o, i, 1, 0])
        c = counts[i]
        c["start_qty"] += book.held
        settle(book, steps[o, i], reserved[o, i], open_ticks[o, i])
        c["end_qty"] += book.held
        c["exits"] += len(book.rows)
        c["flat"] += int(book.held == 0)
        c["reentries"] += sum(bool(e.entry_tick) for e in book.rows)
    result = []
    for i in (2, 3):
        c = counts[i]
        check(c["observed"] and c["start_qty"], i)
        result.append(
            dict(
                version=v,
                arm=arm,
                seed=seed,
                code=CODES[i],
                **records(bars, seed, i),
                **c,
            )
        )
    breaks = []
    for (day, i), (prev, close, trades) in break_days.items():
        check(trades and trades[-1][6] == close, i, day)
        t, side, buy_role, sell_role, buy, sell, price, oid = cross(prev, trades)
        new = tracked(sell, i) and sell_role == "P"
        if new:
            check((sell, orders[oid]["plan"]) in plans, oid)
        breaks.append(
            dict(
                version=v,
                arm=arm,
                seed=seed,
                code=CODES[i],
                day=day,
                prev=prev,
                close=close,
                tick=t,
                price=price,
                side=side,
                buy=buy,
                buy_role=buy_role,
                sell=sell,
                sell_role=sell_role,
                new=int(new),
            )
        )
    return result, list(samples.values()), breaks


def main(root, out):
    jobs = [
        (root, v, a, s)
        for v in ("base", "exit_noval")
        for a in (16, 316)
        for s in SEEDS
    ]
    breaks = []
    cases = []
    rows = []
    print("14 路复核 28 局无估值计划、成交与交割", flush=True)
    with ProcessPoolExecutor(14) as pool:
        for data, examples, events in pool.map(audit, jobs):
            breaks.extend(events)
            rows.extend(data)
            cases.extend(examples)
    out.mkdir()
    keys = list(dict.fromkeys(k for r in rows for k in r))
    write(out / "seeds.csv", [{k: r.get(k, 0) for k in keys} for r in rows])
    if breaks:
        write(out / "breaks.csv", breaks)
    if cases:
        write(out / "reversals.csv", cases)
    totals = defaultdict(Counter)
    for r in rows:
        c = totals[r["version"], r["arm"], r["code"]]
        for k in keys[4:]:
            if k in ("streak", "touch_streak"):
                c[k] = max(c[k], r.get(k, 0))
            elif k != "last_bp":
                c[k] += r.get(k, 0)
    write(
        out / "summary.csv",
        [dict(version=v, arm=a, code=i, **c) for (v, a, i), c in totals.items()],
    )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
