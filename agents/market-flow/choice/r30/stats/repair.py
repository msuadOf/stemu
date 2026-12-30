"""逐个核查主线零量股票日进入候选后交易是否恢复，以及是否有双向实成。"""

from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import sys

from archive import combine
from recount import CODES, PRICES, SEEDS, read, write


def classify(r):
    qty, buy, sell, two, own, idle = (
        r[k] for k in ("qty", "active_buy", "active_sell", "two", "own", "no_trade")
    )
    if (
        min(qty, buy, sell, two) < 0
        or buy + sell > qty
        or own
        or two > min(buy, sell)
        or idle != int(qty == 0)
    ):
        raise ValueError(f"成交分解错误或同户成交需另行复核 {r}")
    if not qty:
        return "zero"
    if two:
        return "two"
    if buy and sell:
        return "both"
    if buy:
        return "buy"
    return "sell" if sell else "call"


def zero_run(days):
    lengths = Counter()
    longest = (0, None, None, None)
    for k in sorted(days):
        owner = k[:2]
        lengths[owner] = lengths[owner] + 1 if days[k]["no_trade"] else 0
        if lengths[owner] > longest[0]:
            longest = (lengths[owner], *k)
    return longest


def cases(price, base, trial, name):
    """只按主线零量日选样，保留同一日期各组恢复状态及实成股数。"""
    if base.keys() != trial.keys():
        raise ValueError("零量对照日期不符")
    return [
        dict(
            price=price,
            version=v,
            seed=k[0],
            code=k[1],
            date=k[2],
            result=classify(rows[k]),
            **rows[k],
        )
        for k in sorted(base)
        if base[k]["no_trade"]
        for v, rows in (("main", base), (name, trial))
    ]


def review(job):
    source, name = job
    groups = {(price, v): {} for price in PRICES for v in ("main", name)}
    for r in read(source / name / "daily.csv"):
        rows = groups[r["price"], r["version"]]
        key = r["seed"], r["code"], r["date"]
        if key in rows:
            raise ValueError(f"重复股票日 {key}")
        rows[key] = {
            k: int(r[k])
            for k in ("qty", "active_buy", "active_sell", "two", "own", "no_trade")
        }
    out, detail = [], []
    for price in PRICES:
        base, trial = groups[price, "main"], groups[price, name]
        if len(base) != len(CODES) * len(SEEDS) * 25:
            raise ValueError("日历或股票不符")
        detail.extend(cases(price, base, trial, name))
        for c in ("all", *CODES):
            selected = {k for k in base if c in ("all", k[1])}
            zeros = [k for k in selected if base[k]["no_trade"]]
            for v, rows in (("main", base), (name, trial)):
                stats = Counter(classify(rows[k]) for k in zeros)
                run, seed, code, end = zero_run({k: rows[k] for k in selected})
                out.append(
                    dict(
                        version=v,
                        price=price,
                        code=c,
                        base_idle=len(zeros),
                        **{
                            k: stats[k]
                            for k in ("zero", "call", "buy", "sell", "both", "two")
                        },
                        longest=run,
                        seed=seed,
                        stock=code,
                        end_date=end,
                    )
                )
    return out, detail


if __name__ == "__main__":
    source, output = map(Path, sys.argv[1:3])
    groups = sys.argv[3:]
    with ProcessPoolExecutor(len(groups)) as workers:
        data = list(workers.map(review, [(source, n) for n in groups]))
    for i, table in enumerate(("recovery", "outcomes")):
        rows = combine(
            {name: result[i] for name, result in zip(groups, data, strict=True)}
        )
        write(output / f"{table}.csv", rows)
