"""逐股对齐成交覆盖的增减，另列收盘路径，防止汇总掩盖局部流动性枯竭。"""

import csv
import sys
from itertools import product
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from compare import m, require, PARENTS


def streak(values):
    best = run = 0
    for x in values:
        run = run + 1 if x else 0
        best = max(best, run)
    return best


def draw(prices):
    require(prices and min(prices) > 0, prices)
    peak = prices[0]
    maximum = 0
    for price in prices:
        peak = max(peak, price)
        maximum = max(maximum, (peak - price) * 10000 / peak)
    return round(maximum, 3)


def reversal(old, new):
    require(len(old) == len(new), len(old), len(new))
    return sum(not a and b for a, b in zip(old, new)), sum(
        a and not b for a, b in zip(old, new)
    )


def read(path):
    trading = defaultdict(list)
    bids = defaultdict(int)
    with path.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            if 16 <= int(r["tick"]) <= 252:
                k = r["code"]
                trading[k].append(int(r["qty"] != "0"))
                bids[k] += int(not r["bid"])
    require(
        len(trading) == 5 and all(len(x) == 237 * 25 for x in trading.values()), path
    )
    return trading, bids


def examine(job):
    root, v, a, s = job
    parent = PARENTS.get(v, v)
    rel = Path(f"arm-{a}", str(s))
    stem = root / v / rel
    now, no_bid = read(stem)
    old, _ = read(root / parent / rel) if v != parent else (now, no_bid)
    by_stock = defaultdict(list)
    with stem.with_suffix(".csv").open() as f:
        for r in csv.DictReader(f):
            by_stock[r["code"]].append(r)
    out = []
    for c, rs in by_stock.items():
        require(len(rs) == 25, stem, c)
        close = [int(rs[0]["prev"])] + [int(r["close"]) for r in rs]
        require(close[:-1] == [int(r["prev"]) for r in rs], stem, c)
        gained, lost = reversal(old[c], now[c])
        require(gained - lost == sum(now[c]) - sum(old[c]), stem, c)
        out.append(
            dict(
                version=v,
                parent=parent,
                arm=a,
                seed=s,
                code=c,
                first=close[0],
                last=close[-1],
                peak_draw_bp=draw(close),
                lower_run=streak(
                    [
                        int(r["close"]) == int(r["lower"]) and int(r["qty"]) > 0
                        for r in rs
                    ]
                ),
                no_bid=no_bid[c],
                zero=len(now[c]) - sum(now[c]),
                new_volume=gained,
                lost_volume=lost,
            )
        )
    return out


def main(root, output, versions):
    jobs = [(root, *j) for j in product(versions, [16, 316], m.SEEDS)]
    print(len(jobs), "局，14 路核对收盘路径和无量分钟变化", flush=True)
    with ProcessPoolExecutor(14) as p:
        m.write(
            output / "paths.csv", [r for rows in p.map(examine, jobs) for r in rows]
        )


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
