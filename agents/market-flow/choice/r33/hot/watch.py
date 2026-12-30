"""按下跌信号和真实受理识别自救，独立复算复核时的可见外部承接和剩余量。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import csv
import json
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r32" / "hot"))
from ext import SEEDS, CODES, check, compare, stamp, trial, unique, write, visible  # noqa: E402


def review(age, price, outside):
    check(age > 0 and price > 0 and outside >= 0)
    if age >= 20:
        return "expired"
    return "outbid" if age >= 2 and outside > price else "stay"


def origin(style, t, n, first, last, side):
    return (
        style == "Momentum"
        and side == "Buy"
        and 16 <= (t - 1) % 255 + 1 <= 252
        and n >= 2
        and first > 0
        and (last - first) / first < -0.03
    )


def settle(record, t, qty, why):
    check(not record["end"] and 0 < qty <= record["remaining"], record, t, qty, why)
    if why == "Execution":
        record["filled"] += qty
        record["remaining"] -= qty
        if record["remaining"]:
            return
        why = "Filled"
    else:
        check(record["remaining"] == qty, record, t, qty, why)
    record.update(end=t, reason=why)
    check(record["remaining"] + record["filled"] == record["qty"], record)


def confirm(views, seen, starts, blocked, due, start, end=None):
    """逐本人观察核对旧单复核，撤余后遇到新证据才可再自救。"""
    expected = set()
    explained = set()
    for t, down, bid in views:
        if t <= start:
            continue
        if t <= (end or due):
            expected.add(t)
            check(t not in starts, start, t)
        elif not due or not down or bid:
            break
        else:
            check(t not in starts, start, t)
        if t in blocked:
            explained.add(t)
    check(expected == seen, start, expected, seen)
    return explained


def signals(path, enabled):
    styles = {}
    starts = set()
    blocked = set()
    views = defaultdict(list)
    buy = set()
    observed = set()
    prices = {}
    moments = defaultdict(list)
    with path.open() as f:
        for line in f:
            prefix = line.partition(",")[0]
            if prefix == "HP31":
                _, _, o, style, *_ = line.split(",")
                styles[int(o)] = style
            elif prefix == "H31":
                _, t, o, i, n, p, _, last, _ = line.split(",", 8)
                t, o, i = map(int, (t, o, i))
                down = origin(styles[o], t, int(n), int(p), int(last), "Buy")
                if (
                    enabled
                    and styles[o] == "Momentum"
                    and 16 <= (t - 1) % 255 + 1 <= 252
                ):
                    bid = int(line.split(",", 10)[9])
                    moments[o, CODES[i], (t - 1) // 255].append((t, down, bid))
                if down:
                    observed.add((t, o, i))
            elif prefix in ("A33", "Z33"):
                key = tuple(map(int, line.split(",")[1:]))
                dest = starts if prefix == "A33" else blocked
                check(key not in dest, key)
                dest.add(key)
            elif prefix == "Y33":
                _, t, o, i, k, start, price, q, external, reason, on = line.split(",")
                check(int(on) == enabled, line)
                views[int(t)].append(
                    (*map(int, (o, i, k, start, price, q, external)), reason)
                )
            elif prefix == "HO31":
                _, t, o, i, side, *_ = line.split(",")
                key = tuple(map(int, (t, o, i)))
                if side == "Buy" and key in observed:
                    check(key not in buy, key)
                    buy.add(key)
            elif prefix == "K31":
                _, k, p, *_ = line.split(",")
                unique(prices, int(k), int(p))
    check(
        buy == starts and blocked <= observed and blocked.isdisjoint(buy),
        path,
        len(buy),
        len(starts),
    )
    return starts, blocked, views, prices, moments


def study(path, a, s, v):
    enabled = v == "ext_exit"
    stats, book, facts, _ = trial(path, a, s, v)
    starts, blocked, views, prices, moments = signals(path, enabled)
    checked = defaultdict(set)
    ticks = sorted(views, reverse=True)
    rescues = {}
    live = {}
    proposals = starts.copy()

    def drain(until):
        while ticks and ticks[-1] <= until:
            t = ticks.pop()
            for o, i, k, born, p, q, bid, reason in views[t]:
                rec = rescues[k]
                check(
                    live[k] == [o, i, p, q]
                    and rec["start"] == born
                    and rec["remaining"] == q,
                    rec,
                    live[k],
                )
                bids = [
                    (px, owner, n)
                    for owner, stock, px, n in live.values()
                    if i == stock
                ]
                projected = visible(bids, o, True)
                check((projected[0][0] if projected else 0) == bid, rec, bid)
                check(review(t - born, p, bid) == reason, rec)
                rec["seen"] += 1
                checked[k].add(t)
                if reason != "stay" and not rec["due"]:
                    rec.update(due=t, why=reason, outside=bid, due_qty=q)

    for line in facts:
        t = stamp(line)
        drain(t)
        ((kind, r),) = json.loads(line.split(",", 3)[3]).items()
        q = int(r["qty"])
        if kind == "Submitted":
            if r["side"] != "Buy":
                continue
            k, o, i = r["order"], int(r["account"]), r["code"]
            if k not in prices:
                continue
            unique(live, k, [o, i, prices[k], q])
            if (t, o, i) in proposals:
                check(r["motive"] == {"Hot": {"style": "Momentum"}}, line)
                proposals.remove((t, o, i))
                unique(
                    rescues,
                    k,
                    dict(
                        arm=a,
                        seed=s,
                        version=v,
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
                        outside="",
                        due_qty="",
                    ),
                )
        elif kind == "Terminated":
            k = r["order"]
            if k in live:
                check(live.pop(k)[3] == q, line)
                if k in rescues:
                    settle(rescues[k], t, q, r["reason"])
        else:
            check(kind == "Execution", line)
            k = r["taker"]
            if k in live:
                live[k][3] -= q
                if k in rescues:
                    settle(rescues[k], t, q, kind)
                if not live[k][3]:
                    del live[k]
    drain(6376)
    check(
        not live and not proposals and all(r["end"] for r in rescues.values()),
        path,
        proposals,
    )
    if enabled:
        check(
            not stats["empty_sell"]
            and all(not r["submitted"] for r in book if not r["external"]),
            path,
        )
        explained = set()
        for k, r in rescues.items():
            owner, code, start = r["owner"], r["code"], r["start"]

            def same(events):
                return {t for t, o, i in events if o == owner and CODES[i] == code}

            hits = confirm(
                moments[owner, code, (start - 1) // 255],
                checked[k],
                same(starts),
                same(blocked),
                r["due"],
                start,
                r["end"],
            )
            explained.update((t, owner, CODES.index(code)) for t in hits)
            if r["due"]:
                check(r["reason"] == "Voluntary" and r["due"] == r["end"], r)
        check(explained == blocked, path, blocked - explained)
    times = []
    counts = Counter()
    for r in rescues.values():
        r["age"] = r["end"] - r["start"]
        times.append(r["age"])
        counts[r["reason"]] += 1
        counts[r["why"]] += 1
    stats.update(
        rescue=len(rescues),
        filled=counts["Filled"],
        rescue_cancel=counts["Voluntary"],
        day_end=counts["DayEnd"],
        max_age=max(times, default=0),
        over20=sum(x > 20 for x in times),
        expired=counts["expired"],
        outbid=counts["outbid"],
        suppressed=len(blocked),
    )
    return stats, list(rescues.values()), facts


def run(job):
    root, a, s = job
    totals = []
    details = []
    old = None
    for v in ("base", "ext_book", "ext_exit"):
        path = root / v / f"arm-{a}" / f"{s}.log"
        stats, rows, facts = study(path, a, s, v)
        if v != "ext_exit":
            with (root.parent / "astra-r32" / v / f"arm-{a}" / f"{s}.log").open() as f:
                reference = [line for line in f if line.startswith("F31,")]
            check(facts == reference, path)
        if v == "ext_book":
            old = facts
        stats["prefix"], stats["first_diff"] = (
            compare(old, facts) if v == "ext_exit" else ("", "")
        )
        totals.append(stats)
        details.extend(rows)
    return totals, details


def main(root, target):
    print("14 路复核自救单、同拍外部买量和终结回执", flush=True)
    with ProcessPoolExecutor(14) as p:
        all_rows = list(p.map(run, [(root, a, s) for a in (16, 316) for s in SEEDS]))
    target.mkdir()
    for i, name in enumerate(("seeds", "orders")):
        rows = [r for task in all_rows for r in task[i]]
        write(target / f"{name}.csv", rows)
    with (target / "seeds.csv").open() as f:
        rows = list(csv.DictReader(f))
    for a in ("16", "316"):
        for v in ("base", "ext_book", "ext_exit"):
            subset = [r for r in rows if r["arm"] == a and r["version"] == v]
            print(
                a,
                v,
                {
                    k: (max if k == "max_age" else sum)(int(r[k]) for r in subset)
                    for k in subset[0]
                    if k not in ("arm", "version", "seed", "prefix", "first_diff")
                },
            )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
