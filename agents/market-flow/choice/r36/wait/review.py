"""按组内决策、委托受理和真实终结顺序，复查个人等待和同日下次报价。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from dataclasses import dataclass
from itertools import product
from math import isclose
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r31/retail"))
from retail import check, day, stamp, parse, cross, SEEDS  # noqa: E402

FIELDS = """pending no_goal drop reversed same review cancel long long_cancel behind behind_cancel partial recent recent_cancel
later_same recalled sent orders filled immediate active passive passive_filled waited limit_guard dip_buy dip_add dip_reduce dip_other dip_sell_sent""".split()


@dataclass
class Item:
    tick: int
    buy: bool
    px: int
    left: int
    traded: bool = False
    recalled: bool = False
    passive: bool = False
    dip: bool = False


def queue(old, tick, bid, ask):
    buy = old[0].buy
    check(all(x.buy == buy and x.tick < tick and x.left > 0 for x in old), old)
    px, past = max((x.px if buy else -x.px, -x.tick) for x in old)
    return buy, tick + past, max(0, (bid if buy else -ask) - px)


def subsequent(order, tick, qty):
    check(order.tick <= tick and 0 < qty <= order.left, order, tick, qty)
    order.left -= qty
    return order.left


def feedback(age, chase, behind, spread, since):
    horizon = 4 + 26 * (1 - chase)
    recent = 1 if since is None else (1 + since) / (1 + since + horizon)
    return (
        age
        / (age + horizon)
        * recent
        * (chase + (1 - chase) * (behind + 1) / (behind + 1 + spread))
    )


def aggressor(leg, side):
    # ADR-0042 中 maker 恒为卖腿，主动性另取 side。
    check(leg in ("maker", "taker") and side in ("Buy", "Sell", None), leg, side)
    return side == ("Buy" if leg == "taker" else "Sell")


def next_dip(last, tick, reason, want):
    check(tick > last, tick, last)
    if day(tick) != day(last) or tick - last > 15:
        return None
    if reason != "PositionRisk" or not want:
        return "other"
    return "add" if want > 0 else "reduce"


def process(job):
    root, version, arm, seed = job
    base = version in ("cage_wide10", "wide10")
    same_only = version == "wait_review"
    no_review = base or version == "wait_drop"
    totals = Counter()
    waiting = {}
    arrivals = {}
    active = defaultdict(dict)
    owners = {}
    recalled = {}
    prior = {}
    fills = {}
    dip = {}
    pending = Counter()
    with (root / version / f"arm-{arm}" / f"{seed}.log").open() as f:
        for line in f:
            if line.startswith("W36,"):
                _, t, o, i, kind, *data = line.split(",")
                key = int(t), int(o), int(i)
                check(not base and key not in waiting, line)
                waiting[key] = (
                    kind,
                    *map(int, data[:4]),
                    float(data[4]),
                    *map(int, data[5:]),
                )
            elif line.startswith("R31,"):
                r = parse(line)
                t, o, i = r.tick, r.owner, r.code
                if not 16 <= stamp(t) <= 252:
                    continue
                key = t, o, i
                own = o, i
                if own in dip:
                    outcome = next_dip(dip.pop(own), t, r.reason, r.want)
                    if outcome:
                        totals["dip_" + outcome] += 1
                        if outcome == "reduce":
                            totals["dip_sell_sent"] += int(r.intents > 0)
                hint = waiting.pop(key, None)
                orders = list(active[own].values())
                check(bool(orders) == bool(r.pending), key, orders, r)
                prior_record = prior.pop(own, None)
                if hint:
                    check((r.cancel, r.intents) == hint[-2:], hint, r)
                if orders:
                    totals["pending"] += 1
                    buy, age, behind = queue(orders, t, r.bid, r.ask)
                    check(buy != bool(r.sell) and not r.intents, r)
                    if r.cancel:
                        pending[key] += len(orders)
                    if not r.want:
                        totals["no_goal"] += 1
                        totals["drop"] += r.cancel
                        if r.cancel:
                            check(
                                not same_only
                                and hint
                                and hint[0] == "drop"
                                and behind
                                and r.ask
                                and r.bid,
                                r,
                                hint,
                            )
                        else:
                            check(not hint, r, hint)
                        continue
                    if buy != (r.want > 0):
                        totals["reversed"] += 1
                        check(r.cancel and not hint, r, hint)
                        continue
                    totals["same"] += 1
                    if not r.bid or not r.ask:
                        check(not hint, r, hint)
                        continue
                    totals["review"] += 1
                    # 仅比较同日最近 15 拍的实成，跨午休沿用引擎计时。
                    if (
                        own in fills
                        and day(fills[own]) == day(t)
                        and t - fills[own] <= 15
                    ):
                        totals["recent"] += 1
                        totals["recent_cancel"] += r.cancel
                    if no_review:
                        check(not hint, r, hint)
                    totals["cancel"] += r.cancel
                    totals["partial"] += int(any(x.traded for x in orders))
                    if age >= 15:
                        totals["long"] += 1
                        totals["long_cancel"] += r.cancel
                    if behind:
                        totals["behind"] += 1
                        totals["behind_cancel"] += r.cancel
                    if not no_review:
                        check(
                            hint and hint[:4] == ("review", age, behind, r.ask - r.bid),
                            hint,
                            r,
                            age,
                            behind,
                        )
                        since = hint[4]
                        if since >= 0:
                            check(own in fills and fills[own] < t, r, hint)
                        check(
                            isclose(
                                feedback(
                                    age,
                                    r.chase,
                                    behind,
                                    r.ask - r.bid,
                                    None if since < 0 else since,
                                ),
                                hint[5],
                            ),
                            hint,
                            r,
                        )
                    if r.cancel:
                        prior[own] = t, buy, hint
                elif (
                    prior_record
                    and day(prior_record[0]) == day(t)
                    and r.want
                    and (r.want > 0) == prior_record[1]
                    and r.bid
                    and r.ask
                ):
                    totals["later_same"] += 1
                    if not no_review:
                        check(
                            hint
                            and hint[0] == "recall"
                            and 0 < hint[5] <= prior_record[2][5],
                            hint,
                            prior_record,
                            r,
                        )
                        totals["recalled"] += 1
                    totals["sent"] += int(r.intents > 0)
                    if r.intents:
                        recalled[key] = r.intents
                        totals["orders"] += r.intents
                        totals["waited"] += int(not r.take)
                        totals["limit_guard"] += int(r.take and not cross(r, r.limit))
                else:
                    check(not hint, r, hint)
            elif line.startswith("N31,"):
                _, t, oid, phase, px, side, q, b, a = line.split(",")
                check(px.startswith("Fixed(") and int(oid) not in arrivals, line)
                arrivals[int(oid)] = (
                    int(t),
                    int(px[6:-1]),
                    side == "Buy",
                    int(q),
                    int(b),
                    int(a),
                )
            elif line.startswith("F31,"):
                _, d, p, raw = line.split(",", 3)
                t = (int(d) - 1) * 255 + int(p)
                ((kind, e),) = json.loads(raw).items()
                i = e["code"]
                qty = int(e["qty"])
                if kind == "Submitted":
                    oid = e["order"]
                    o = int(e["account"])
                    born, px, buy, q, b, a = arrivals.pop(oid)
                    check((born, buy, q) == (t, e["side"] == "Buy", qty), e)
                    if o > 500:
                        continue
                    key = t, o, i
                    again = key in recalled
                    passive = not (0 < a <= px if buy else 0 < px <= b)
                    if again:
                        recalled[key] -= 1
                        if not recalled[key]:
                            del recalled[key]
                        totals["passive"] += int(passive)
                    owners[oid] = o, i
                    motive = e["motive"]["Retail"]
                    is_dip = (
                        buy
                        and motive["style"] == "DipBuyer"
                        and motive["reason"] == "PositionRisk"
                    )
                    active[o, i][oid] = Item(
                        t, buy, px, qty, False, again, passive, is_dip
                    )
                elif kind == "Execution":
                    for leg in ("maker", "taker"):
                        oid = e[leg]
                        if oid not in owners:
                            continue
                        own = owners[oid]
                        order = active[own][oid]
                        check(i == own[1], e)
                        if order.dip and e["side"] == "Buy" and dip.get(own) != t:
                            # 主动单必在送达拍成交。多笔扫档只记本人同股一次实成。
                            check(leg == "taker" and order.tick == t, oid, e)
                            dip[own] = t
                            totals["dip_buy"] += 1
                        if order.recalled:
                            if not order.traded:
                                totals["filled"] += 1
                                totals["immediate"] += int(order.tick == t)
                                totals["passive_filled"] += int(order.passive)
                            if aggressor(leg, e["side"]):
                                check(order.tick == t and not order.passive, e)
                                if not order.traded:
                                    totals["active"] += 1
                        order.traded = True
                        fills[own] = t
                        if not subsequent(order, t, qty):
                            del active[own][oid], owners[oid]
                else:
                    check(kind == "Terminated", line)
                    oid = e["order"]
                    o = int(e["account"])
                    if o > 500:
                        continue
                    order = active[o, i].pop(oid)
                    check(owners.pop(oid) == (o, i) and order.left == qty, e)
                    key = t, o, i
                    if isinstance(e["reason"], dict) and "RetailReview" in e["reason"]:
                        pending[key] -= 1
    check(
        not any(pending.values())
        and not recalled
        and not waiting
        and not owners
        and not arrivals,
        job,
        pending.most_common(2),
        len(recalled),
        len(waiting),
        len(owners),
        len(arrivals),
    )
    check(totals["review"] and (no_review or totals["recalled"]), job)
    return dict(version=version, arm=arm, seed=seed, **{k: totals[k] for k in FIELDS})


def main(root, out, versions):
    out.mkdir()
    jobs = [(root, *parts) for parts in product(versions, (16, 316), SEEDS)]
    print(len(jobs), "局，14 路按个人受理和终结复核", flush=True)
    with ProcessPoolExecutor(14) as pool:
        rows = list(pool.map(process, jobs))
    for name in ("seeds", "summary"):
        if name == "summary":
            grouped = defaultdict(Counter)
            for r in rows:
                grouped[r["version"], r["arm"]].update({k: r[k] for k in FIELDS})
            rows = [dict(version=v, arm=a, **c) for (v, a), c in grouped.items()]
        with (out / (name + ".csv")).open("x") as f:
            w = csv.DictWriter(f, fieldnames=rows[0], lineterminator="\n")
            w.writeheader()
            w.writerows(rows)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
