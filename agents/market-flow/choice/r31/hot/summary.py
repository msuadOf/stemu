"""导出按股票日去重的全样本表及少量 25 日逐户轨迹。"""

from collections import Counter, defaultdict
from pathlib import Path
import csv
import sys
from life import OWNERS, SEEDS, write, check

CASES = ((16, 13, 528), (16, 89, 526), (16, 503, 529), (316, 2004, 526))


def load(path):
    with path.open() as f:
        return list(csv.DictReader(f))


def panel(rows):
    groups = defaultdict(list)
    for r in rows:
        groups[r["seed"], r["day"], r["code"]].append(r)
    totals = Counter()
    for people in groups.values():
        check(sorted(r["owner"] for r in people) == list(OWNERS), people)
        check(len({(r["seal"], r["unseal"]) for r in people}) == 1, people)
        totals.update(
            days=1,
            submitted=sum(r["submitted"] for r in people),
            buy=sum(r["buy"] for r in people),
            sell=sum(r["sell"] for r in people),
            any_days=int(any(r["submitted"] for r in people)),
            filled_days=int(any(r["buy"] or r["sell"] for r in people)),
            active_days=int(
                any(r.get("active_Buy", 0) + r.get("active_Sell", 0) for r in people)
            ),
            seals=people[0]["seal"],
            breaks=people[0]["unseal"],
            no_trigger=int(
                all(r["signal_short"] + r["unconfirmed"] == r["seen"] for r in people)
            ),
        )
    return totals


def purchases(rows, initial):
    # 同户同拍合并主单、垫单与跨股申买，按委托上限计算本批名义金额。
    gross = Counter()
    for r in rows:
        if r["side"] == "Buy":
            gross[int(r["owner"]), int(r["tick"])] += int(r["price"]) * int(r["qty"])
    check(all(initial[o] > 0 for o, _ in gross), initial)
    if not gross:
        return None
    return max(
        (amount * 10000 / initial[o], o, t, amount, initial[o])
        for (o, t), amount in gross.items()
    )


def summarize(folder, shadow, target):
    rows = []
    for raw in load(folder / "all.csv"):
        # 部分列由各组稀疏 Counter 合并生成，空白只代表该键未计数。
        rows.append(
            {
                k: v
                if k in ("code", "date", "regime", "style", "confirm")
                else int(v)
                if v
                else 0
                for k, v in raw.items()
            }
        )
    markets = []
    for arm in (16, 316):
        sample = [r for r in rows if r["arm"] == arm]
        check(len(sample) == 5250, arm)
        for regime in ("all", "quiet", "swing", "limit", "empty"):
            selected = [r for r in sample if regime == "all" or r["regime"] == regime]
            markets.append(dict(arm=arm, regime=regime, **panel(selected)))
    actors = []
    for a, s, o in CASES:
        for d in range(1, 26):
            picks = [
                r
                for r in rows
                if (r["arm"], r["seed"], r["owner"], r["day"]) == (a, s, o, d)
            ]
            check(len(picks) == 5 and len({r["code"] for r in picks}) == 5, picks)
            metrics = "seen submitted Voluntary DayEnd buy sell active_Buy active_Sell entries exits ordered_pulse ordered_pad ordered_queue ordered_rescue ordered_follow ordered_dip ordered_take ordered_sell ordered_dump ordered_cap rapid_flip upper_commit".split()
            actors.append(
                dict(
                    arm=a,
                    seed=s,
                    owner=o,
                    style=picks[0]["style"],
                    day=d,
                    date=picks[0]["date"],
                    active_codes=" ".join(r["code"] for r in picks if r["submitted"]),
                    **{k: sum(r[k] if k in r else 0 for r in picks) for k in metrics},
                    **{r["code"]: r["close"] for r in picks},
                )
            )
    budget = []
    for a in (16, 316):
        for s in SEEDS:
            initial = {
                r["owner"]: r["cash"] for r in rows if r["arm"] == a and r["seed"] == s
            }
            found = purchases(load(folder / f"{a}-{s}" / "orders.csv"), initial)
            if found:
                bp, o, t, gross, cash = found
                budget.append(
                    dict(
                        arm=a,
                        seed=s,
                        owner=o,
                        tick=t,
                        gross=gross,
                        cash=cash,
                        bp=f"{bp:.4f}",
                    )
                )
            else:
                budget.append(
                    dict(arm=a, seed=s, owner="", tick="", gross=0, cash="", bp="")
                )
    target.mkdir()
    write(target / "budget.csv", budget)
    write(target / "actors.csv", actors)
    write(target / "regime.csv", markets)
    write(
        target / "style.csv",
        [
            {k: v for k, v in r.items() if k not in ("seal", "unseal", "open", "close")}
            for r in load(folder / "by-style.csv")
        ],
    )
    witness = [r for r in load(shadow) if int(r["own_bid"]) > 0]
    write(target / "own-bids.csv", witness)
    write(
        target / "reentry.csv",
        [r for r in load(folder / "episodes.csv") if not int(r["initial"])],
    )
    write(
        target / "oscillation.csv",
        [
            r
            for r in load(folder / "16-13/orders.csv")
            if r["owner"] == "526"
            and r["code"] == "300260"
            and 2007 <= int(r["tick"]) <= 2023
        ],
    )


if __name__ == "__main__":
    summarize(*map(Path, sys.argv[1:]))
