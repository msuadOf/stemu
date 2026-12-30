"""复核每一个静默日里的逐户意愿、委托到达前盘口、终止状态。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
from pathlib import Path
import sys
from batch import publish
from orders import check, liquidity

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE / "quotes"))
from decisions import t_decision, retail, check_candidate  # noqa: E402

DECIDE = "t neutral p child pause r_desired taker pick_guard pick_keep pick_cancel pick_empty willing pending_willing ask_discount candidate".split()
ARRIVAL = "submitted buys sells T P R H arrival_one rejected expired voluntary review expiry reprice residual self_cross".split()


def observe(lines, days, trace=None):
    seen = {day: Counter() for day in days}
    for line in lines:
        if not line.startswith(("C30T,", "C30P,", "C30R,", "A29,", "CR30,")):
            continue
        kind, t, *parts = line.strip().split(",")
        d, minute = divmod(int(t) - 1, 255)
        if d + 1 not in seen or not 16 <= minute + 1 <= 252:
            continue
        c = seen[d + 1]
        if kind == "A29":
            c["ask_discount"] += int(parts[0] == "3")
        elif kind == "CR30":
            x = check_candidate(parts)
            c["candidate"] += int(x["stock"] == 3)
        elif kind == "C30T":
            bid, ask = map(int, parts[1:3])
            # R29 单边折价卖一仅在没有买一时适用，不影响双边一分的重算。
            if bid > 0 and bid + 1 == ask:
                c["t"] += 1
                c["neutral"] += int(t_decision(parts[1:])["branch"] == "flat")
        elif kind == "C30P":
            bid, ask = map(int, parts[4:6])
            if bid > 0 and bid + 1 == ask:
                c["p"] += 1
                c["child"] += int(parts[3] == "child")
                c["pause"] += int(parts[3] == "pause")
        else:
            r = retail(parts[1:])
            if trace is not None:
                trace.setdefault((d + 1, int(parts[0])), []).append(
                    dict(tick=minute + 1, **r)
                )
            if r["bid"] > 0 and r["bid"] + 1 == r["ask"]:
                c["r_desired"] += int(bool(r["desired"]))
                c["taker"] += r["wants"]
                if r["wants"]:
                    c["pick_" + r["result"]] += 1
                c["willing"] += r["willing"]
                c["pending_willing"] += r["willing"] * r["pending"]
    return seen


def followups(day, trace, orders):
    """仅追踪本日该股同一散户在一分时计划可触价的原委托、回执与下一轮选择。"""
    result = []
    for (d, owner), visits in trace.items():
        if d != day:
            continue
        same = [
            x
            for x in orders
            if x["source"] == "R" and int(x["account"]) == owner and int(x["day"]) == d
        ]
        for i, x in enumerate(visits):
            if not (x["willing"] and x["wants"] and 0 < x["bid"] == x["ask"] - 1):
                continue
            t = x["tick"]
            cancelled = [
                o
                for o in same
                if o["reason"] == "RetailReview"
                and int(o["closed_at"]) == t
                and int(o["tick"]) < t
            ]
            check(bool(cancelled) == bool(x["cancel"]), x, cancelled)
            later = visits[i + 1] if i + 1 < len(visits) else None
            if later:
                check(later["tick"] > t, visits)
            issued = next((o for o in same if int(o["tick"]) > t), None)
            result.append(
                dict(
                    account=owner,
                    tick=t,
                    style=x["style"],
                    side=x["side"],
                    reason=x["reason"],
                    desired=x["desired"],
                    executable=x["executable"],
                    bid=x["bid"],
                    ask=x["ask"],
                    limit=x["limit"],
                    decision=x["result"],
                    old_orders=" ".join(o["order"] for o in cancelled),
                    old_qty=sum(int(o["qty"]) for o in cancelled),
                    next_tick=later["tick"] if later else "",
                    next_reason=later["reason"] if later else "",
                    next_target=later["desired"] if later else "",
                    new_tick=issued["tick"] if issued else "",
                    new_side=issued["side"] if issued else "",
                    new_price=issued["price"] if issued else "",
                )
            )
    return sorted(result, key=lambda r: (r["tick"], r["account"]))


def classify(rows):
    counts = Counter()
    for r in rows:
        if r["phase"] != "Continuous":
            continue
        check(r["remaining"] == r["qty"] and r["marketable"] in ("", "0"), r)
        counts["submitted"] += 1
        counts["buys" if r["side"] == "Buy" else "sells"] += 1
        counts[r["source"]] += 1
        bid, ask = (int(r[k]) if r[k] else 0 for k in ("bid", "ask"))
        counts["arrival_one"] += int(0 < bid and bid + 1 == ask)
        if r["rejection"]:
            check(r["marketable"] == "" and r["reason"] == "Aborted", r)
            counts["rejected"] += 1
        else:
            check(
                r["marketable"] == "0"
                and not liquidity(r["side"], int(r["price"]), bid, ask),
                r,
            )
            labels = {
                "DayEnd": "expired",
                "Voluntary": "voluntary",
                "RetailReview": "review",
                "Reprice": "reprice",
                "Expired": "expiry",
                "MarketRemainder": "residual",
                "SelfCross": "self_cross",
            }
            check(r["reason"] in labels, r)
            counts[labels[r["reason"]]] += 1
    return counts


def scan(job):
    root, v, a, s, expected = job
    key = Path(v) / f"arm-{a}" / s
    with (root / "tape" / key).with_suffix(".daily").open() as f:
        days = {int(r["day"]): r for r in csv.DictReader(f) if int(r["volume"]) == 0}
    check({r["date"] for r in days.values()} == set(expected), key)
    with (root / "complete" / key).with_suffix(".log").open() as f:
        trace = {}
        observations = observe(f, days, trace)
    orders = defaultdict(list)
    with (root / "tape" / key).with_suffix(".csv").open() as f:
        for r in csv.DictReader(f):
            if int(r["day"]) in days:
                orders[int(r["day"])].append(r)
    result = []
    rechecks = []
    for d, bar in days.items():
        r = expected[bar["date"]]
        c = classify(orders[d])
        info = observations[d]
        check(info["p"] == info["child"] + info["pause"], "出现新方向分支", key, info)
        check(
            info["taker"]
            == sum(info[f"pick_{k}"] for k in ("cancel", "guard", "keep", "empty")),
            "出现新的即时选择",
            key,
            info,
        )
        later = followups(d, trace, orders[d])
        check(len(later) == info["willing"], "意愿与实际限价不一致", key, info, later)
        rechecks.extend(
            dict(
                price=r["price"],
                version=r["version"],
                seed=s,
                day=d,
                date=r["date"],
                **item,
            )
            for item in later
        )
        check(
            c["buys"] == int(r["continuous_B"])
            and c["sells"] == int(r["continuous_S"]),
            bar,
            c,
        )
        check(
            c["submitted"] == int(bar["continuous"])
            and c["arrival_one"] == int(bar["one_tick"]),
            c,
            bar,
        )
        result.append(
            dict(
                price=r["price"],
                version=r["version"],
                seed=s,
                day=d,
                date=r["date"],
                both=r["both"],
                one=r["one"],
                **{k: c[k] for k in ARRIVAL},
                **{k: observations[d][k] for k in DECIDE},
            )
        )
    return result, rechecks


def main(root, out):
    groups = defaultdict(dict)
    with (HERE / "stats/results/idle.csv").open() as f:
        for r in csv.DictReader(f):
            if r["code"] != "600101" or r["version"] not in (
                "main",
                "ask",
                "cross",
                "value",
            ):
                continue
            a = {"original": 16, "200": 316}[r["price"]]
            if a == 16 and r["version"] == "value":
                continue
            key = ("base" if r["version"] == "main" else r["version"], a, r["seed"])
            check(r["date"] not in groups[key], key, r)
            groups[key][r["date"]] = r
    print("12 路复算零成交日逐笔价格、终止和实际观察", flush=True)
    with ProcessPoolExecutor(12) as pool:
        results = list(
            pool.map(scan, [(root, *k, match) for k, match in groups.items()])
        )
    rows = [r for group, _ in results for r in group]
    later = [r for _, group in results for r in group]
    counts = Counter((r["price"], r["version"]) for r in rows)
    check(len(counts) == 7 and counts["200", "ask"] == 34, counts)
    summary = []
    for (p, v), n in counts.items():
        subset = [r for r in rows if (r["price"], r["version"]) == (p, v)]
        summary.append(
            dict(
                price=p,
                version=v,
                days=n,
                **{
                    k: sum(int(r[k]) for r in subset)
                    for k in ["both", "one"] + ARRIVAL + DECIDE
                },
            )
        )
    publish(out / "rechecks.csv", later)
    publish(out / "quiet.csv", rows)
    publish(out / "summary.csv", summary)
    print(len(rows), len(summary))


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
