"""从同一股票的逐户判断和同计划重报明细复算对照结果。"""

import csv
import sys
from collections import Counter
from pathlib import Path

from books import SEEDS, write
from decisions import check
from follow import FIELDS, day


def review_outcome(x):
    if x["action"] == 0:
        return "observation"
    check(
        x["closed"] == x["t"]
        and x["reason"] == "Voluntary"
        and x["qty"] == x["unfilled"],
        x,
    )
    if not x["requoted"]:
        return "no_requote"
    check(
        x["requoted"] > x["closed"]
        and x["aggressive"] + x["passive"] + x["auction"] <= x["new_qty"],
        x,
    )
    if day(x["requoted"]) != day(x["t"]):
        return "later_day"
    if x["aggressive"]:
        return "cross"
    if x["passive"]:
        return "posted"
    if x["auction"]:
        return "auction"
    return "miss"


def impact(rows):
    # 同日、同人、同计划下，从被复核的旧单追到重报后的下一张旧单。
    # 只有主动成交部分计算吃了几档，不能把或有后续的被动成交也当作扫盘。
    actions = [r for r in rows if r["action"]]
    pending, seen, opens = {}, set(), set()
    repeats = longest = 0
    immediate = []
    for r in sorted(actions, key=lambda x: x["t"]):
        key = (r["seed"], r["order"])
        check(key not in seen, key)
        seen.add(key)
        chain = 1
        if key in pending:
            prev, n = pending.pop(key)
            check(
                prev["owner"] == r["owner"]
                and prev["plan"] == r["plan"]
                and prev["side"] == r["side"]
                and prev["requoted"] < r["t"]
                and day(prev["t"]) == day(r["t"]),
                prev,
                r,
            )
            chain += n
            repeats += 1
        longest = max(longest, chain)
        result = review_outcome(r)
        if result in ("later_day", "no_requote"):
            continue
        immediate.append(r)
        new = (r["seed"], r["new_order"])
        check(new not in seen and new not in pending, r)
        pending[new] = (r, chain)
        if r["opens"]:
            pair = (r["seed"], day(r["t"]))
            check(result == "cross" and pair not in opens, r)
            opens.add(pair)
    return dict(
        repeated=repeats,
        longest_chain=longest,
        next_visit=sum(r["requoted"] == r["next_observation"] for r in immediate),
        opened_buy=sum(r["opens"] for r in immediate if r["side"] == "Buy"),
        opened_sell=sum(r["opens"] for r in immediate if r["side"] == "Sell"),
        multilevel=sum(r["levels"] > 1 for r in immediate),
        max_walk=max((r["walk"] for r in immediate), default=0),
        active_shares=sum(r["aggressive"] for r in immediate),
    )


def classify_day(before, after):
    check(min(before, after) >= 0, before, after)
    if not before:
        return "opened" if after else "both_zero"
    return "both_traded" if after else "new_zero"


def read(path):
    with path.open() as f:
        return [
            {k: int(v) if v.lstrip("-").isdigit() else v for k, v in row.items()}
            for row in csv.DictReader(f)
        ]


def summarize(root, out):
    groups = read(root / "decisions.csv")
    decisions = read(root / "follow.csv")
    stocks = read(root / "eligible.csv")
    named = {(r["version"], r["arm"], r["seed"], r["day"]): r for r in groups}
    check(len(named) == len(groups) == 2 * 2 * len(SEEDS) * 25, len(named))
    result = []
    actions = []
    zero = []
    transitions = []
    for a in (16, 316):
        matched = Counter()
        for seed in SEEDS:
            for d in range(1, 26):
                base = named["base", a, seed, d]
                cross = named["cross", a, seed, d]
                check(base["date"] == cross["date"], base, cross)
                phase = classify_day(base["qty"], cross["qty"])
                matched[phase] += 1
                if phase != "both_traded":
                    zero.append(
                        dict(
                            arm=a,
                            seed=seed,
                            day=d,
                            date=base["date"],
                            phase=phase,
                            before=base["qty"],
                            after=cross["qty"],
                            base_hits=base["candidate"],
                            cross_hits=cross["candidate"],
                            base_childs=base["child_ids"],
                            cross_childs=cross["child_ids"],
                        )
                    )
        transitions.append(
            dict(
                arm=a,
                **{
                    k: matched[k]
                    for k in ("both_traded", "both_zero", "opened", "new_zero")
                },
            )
        )
        for v in ("base", "cross"):
            subset = [r for r in groups if r["arm"] == a and r["version"] == v]
            triggers = [r for r in decisions if r["arm"] == a and r["version"] == v]
            all_stocks = [r for r in stocks if r["arm"] == a and r["version"] == v]
            check(
                sum(r["opportunities"] for r in all_stocks if r["stock"] == 3)
                == len(triggers)
                == sum(r["candidate"] for r in subset),
                a,
                v,
            )
            for r in triggers:
                check(r["action"] == int(v == "cross"), r)
            for bucket in ("all", "zero", "positive"):
                days = [
                    r
                    for r in subset
                    if bucket == "all" or (r["qty"] == 0) == (bucket == "zero")
                ]
                hits = [
                    r
                    for r in triggers
                    if bucket == "all"
                    or (named[v, a, r["seed"], day(r["t"])]["qty"] == 0)
                    == (bucket == "zero")
                ]
                result.append(
                    dict(
                        version=v,
                        arm=a,
                        bucket=bucket,
                        days=len(days),
                        widest=max((r["widest"] for r in days), default=0),
                        hit_days=sum(bool(r["candidate"]) for r in days),
                        **{
                            k: sum(r[k] for r in days)
                            for k in FIELDS + ["t_unrouted", "p_unrouted", "r_unrouted"]
                        },
                    )
                )
                outcomes = Counter(review_outcome(r) for r in hits)
                actions.append(
                    dict(
                        version=v,
                        arm=a,
                        bucket=bucket,
                        hits=len(hits),
                        orders=len({(r["seed"], r["order"]) for r in hits}),
                        **impact(hits),
                        **{
                            k: outcomes[k]
                            for k in (
                                "observation",
                                "no_requote",
                                "later_day",
                                "cross",
                                "posted",
                                "miss",
                                "auction",
                            )
                        },
                    )
                )
    out.mkdir(exist_ok=False)
    write(out / "reasons.csv", result)
    write(out / "reconsider.csv", actions)
    write(out / "patterns.csv", zero)
    write(out / "paired.csv", transitions)
    write(
        out / "rare.csv",
        [
            r
            for r in groups
            if not r["qty"] or (r["seed"], r["day"]) in ((503, 11), (2001, 24))
        ],
    )
    picked = [
        x for x in decisions if (x["seed"], day(x["t"])) in ((503, 11), (2001, 24))
    ]
    write(out / "samples.csv", picked)


if __name__ == "__main__":
    summarize(*map(Path, sys.argv[1:]))
