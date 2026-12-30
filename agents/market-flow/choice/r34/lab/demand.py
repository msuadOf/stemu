"""用个人候选价、意图和委托回报复核两类断档，分开统计初选与最终选股。"""

import csv
import sys
import json
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(HERE / "r31/retail"))
from retail import parse, check, day, stamp, write  # noqa: E402


def verify_price(anchor, ticks, cap, candidate, lower, ask):
    check(
        min(anchor, cap, lower) > 0 and ticks >= 0 and ask >= 0,
        anchor,
        ticks,
        cap,
        lower,
        ask,
    )
    check(min(anchor - ticks, cap) == candidate, anchor, ticks, cap, candidate)
    if candidate < lower:
        return "floor"
    if ask and candidate >= ask:
        return "cross"
    return "valid"


def alternative(reference, chase, quote):
    check(0 <= chase <= 1 and min(reference, quote) > 0, reference, chase, quote)
    budget = max(1, reference * (10000 + 4 * int(chase * 10000 + 0.5)) // 100000000)
    return max(quote, reference - budget)


def classify(bid, quote, limit, take, pending, cancel, intents):
    if pending:
        return "cancel" if cancel else "standing"
    if not intents:
        return "no_order"
    if not take:
        check(not bid or limit > bid, bid, limit)
        return "passive"
    if not bid:
        return "empty"
    if quote > bid:
        return "cage"
    return "protected" if limit > bid else "cross"


def windows():
    with (HERE / "r33/freeze/windows.csv").open() as f:
        return [
            (int(r["day"]), int(r["start"]), int(r["end"]))
            for r in csv.DictReader(f)
            if r["version"] == "combo" and (r["start"], r["end"]) != ("16", "252")
        ]


def relevant(t, i):
    d, p = day(t), stamp(t)
    if i == 2:
        return any(d == x and start <= p <= end for x, start, end in SPANS)
    return d in (11, 12, 13, 14, 17, 19, 20) and 16 <= p <= 252


SPANS = windows()


def replay(job):
    root, v, i = job
    stem = root / v / "arm-316/2018"
    obs = {}
    probes = {}
    settled = defaultdict(list)
    sent = defaultdict(list)
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith(("R31,", "G34,")):
                tag, ts, owner, _ = line.split(",", 3)
                t = int(ts)
                if not relevant(t, i):
                    continue
                key = t, int(owner)
                if tag == "R31":
                    row = parse(line)
                    if i in (row.orig, row.code):
                        check(key not in obs, key)
                        obs[key] = row
                else:
                    (
                        _,
                        _,
                        _,
                        orig,
                        code,
                        score,
                        a,
                        n,
                        cap,
                        px,
                        lo,
                        last,
                        cash,
                        reason,
                    ) = line.rstrip().split(",")
                    if i in (int(orig), int(code)):
                        check(key not in probes, key)
                        probes[key] = (
                            int(orig),
                            int(code),
                            score,
                            *map(int, [a, n, cap, px, lo, last, cash]),
                            reason,
                        )
            elif line.startswith("F31,"):
                _, d, p, jsondata = line.split(",", 3)
                t = (int(d) - 1) * 255 + int(p)
                if not relevant(t, i):
                    continue
                ((action, data),) = json.loads(jsondata).items()
                if action == "Execution":
                    continue
                if data["code"] != i or int(data["account"]) > 500:
                    continue
                key = t, int(data["account"])
                if action == "Submitted":
                    sent[key].append(data)
                if (
                    action == "Terminated"
                    and isinstance(data["reason"], dict)
                    and "RetailReview" in data["reason"]
                ):
                    settled[key].append(data)
    check(obs and obs.keys() == probes.keys(), v, len(obs), len(probes))
    stats = defaultdict(Counter)
    details = []
    initial = []
    for k, r in sorted(obs.items()):
        orig, code, score, a, n, cap, px, lo, last, cash, reason = probes[k]
        check((orig, code) == (r.orig, r.code), k)
        c = stats[r.owner, r.style]
        if orig == i:
            c["initial"] += 1
            if r.delta > 0:
                initial.append(
                    dict(
                        day=day(r.tick),
                        tick=stamp(r.tick),
                        owner=r.owner,
                        style=r.style,
                        reason=r.motive,
                        shares=r.delta,
                        score=score,
                        final_code=r.code,
                        final_reason=r.reason,
                        final_delta=r.want,
                        orders=r.intents,
                    )
                )
                c["initial_buy"] += 1
                c["initial_buy_negative"] += int(bool(score) and int(score) < 0)
                c[
                    "changed_stock"
                    if code != i
                    else "reversed"
                    if r.want < 0
                    else "stopped"
                    if not r.want
                    else "kept"
                ] += 1
        if code != i:
            continue
        check(r.intents == len(sent[k]), k, r, sent[k])
        check(bool(r.cancel) == bool(settled[k]), k, r, settled[k])
        c["selected"] += 1
        c["all_submitted"] += r.intents
        c["has_score"] += int(bool(r.score))
        check(
            all(
                record["side"] == ("Buy" if r.want > 0 else "Sell")
                for record in sent[k]
            ),
            k,
        )
        c["no_signal"] += int(r.reason == "NoSignal")
        c["flat" if r.want == 0 else "buy" if r.want > 0 else "sell"] += 1
        c["negative_score"] += int(bool(r.score) and int(r.score) < 0)
        if not r.want:
            continue
        hypothetical = ""
        if r.want > 0:
            check(
                i == 2
                and r.style == "DipBuyer"
                and r.reason == "PositionRisk"
                and r.bid == 0,
                k,
            )
            if not r.take:
                check(a == last, k)
                raw = verify_price(a, n, cap, px, lo, r.ask)
                check((raw == "valid") == bool(r.quote), k, raw, r)
            else:
                raw = "take"
            if r.pending:
                check(r.sell and r.cancel and not r.intents, k)
                step = "cancel_sale"
            else:
                check(
                    raw in ("floor", "cross") and not r.intents and r.eligible > 0,
                    k,
                    r,
                    raw,
                )
                step = raw
        else:
            step = classify(
                r.bid, r.quote, r.limit, r.take, r.pending, r.cancel, r.intents
            )
            raw = "take" if r.take else "wait"
            if i == 3 and r.take and r.bid and r.quote <= r.bid:
                c["would_cross"] += 1
                check(reason == "PersonalAnalysis" and r.budget == 1, r)
                hypothetical = alternative(r.anchor, r.chase, r.quote)
                if hypothetical <= r.bid:
                    c["alternative_cross"] += 1
                    c["alternative_new"] += r.intents
                if r.limit > r.bid:
                    c["raised"] += 1
                    check(
                        r.limit
                        == max(
                            r.quote,
                            r.anchor - r.budget,
                            r.cost
                            if reason in ("TakeProfit", "BreakEvenRelief")
                            else 0,
                        ),
                        r,
                    )
            if i == 2:
                continue
        c[step] += 1
        c["submitted"] += r.intents
        details.append(
            dict(
                day=day(r.tick),
                tick=stamp(r.tick),
                owner=r.owner,
                style=r.style,
                initial=r.delta,
                initial_reason=r.motive,
                score=score,
                reason=reason,
                want=r.want,
                eligible=r.eligible,
                last=last,
                bid=r.bid,
                ask=r.ask,
                anchor=a,
                offset=n,
                cap=cap,
                candidate=px,
                lower=lo,
                draw=raw,
                reference=r.anchor,
                budget=r.budget,
                quote=r.quote,
                limit=r.limit,
                chase=r.chase,
                alternative_limit=hypothetical,
                cost=r.cost,
                cash=cash,
                verdict=step,
                orders=r.intents,
                cancel_qty=sum(int(x["qty"]) for x in settled[k]),
            )
        )
    totals = sum(stats.values(), Counter())
    print(v, totals, flush=True)
    if i == 2:
        check(
            totals["selected"] == 3045
            and totals["buy"] == 36
            and totals["cancel_sale"] == 21
            and len(details) == 36,
            totals,
        )
    else:
        check(totals["selected"] == 1402 and not totals["buy"], totals)
    return (
        details,
        [dict(owner=o, style=s, **c) for (o, s), c in sorted(stats.items())],
        initial,
    )


if __name__ == "__main__":
    root, out = map(Path, sys.argv[1:])
    out.mkdir()
    with ProcessPoolExecutor(2) as pool:
        for key, (details, owners, initial) in zip(
            ("a", "b"),
            pool.map(replay, [(root, "combo", 2), (root, "exit_fixed", 3)]),
            strict=True,
        ):
            write(out, key + "_details.csv", details)
            write(out, key + "_owners.csv", owners)
            write(out, key + "_initial_buy.csv", initial)
