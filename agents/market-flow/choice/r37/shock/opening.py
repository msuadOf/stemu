"""检查第 10 拍开盘集合实成，和连续竞价覆盖、全天无量分开统计。"""

from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path
from statistics import median
import sys
from shock import check, write, CODES


def gap(prev, last, qty):
    check(prev > 0 and int(qty) >= 0, prev, last, qty)
    if int(qty) == 0:
        return None
    check(last and int(last) > 0, prev, last, qty)
    return 10000 * (int(last) - prev) / prev


def read(job):
    root, v, a, s = job
    found = {}
    with (root / v / f"arm-{a}/{s}.minute").open() as f:
        check(
            next(f).strip()
            == "day,date,code,tick,prev,last,qty,amount,bid,ask,own,buy,sell",
            job,
        )
        for line in f:
            if ",10," not in line:
                continue
            d, _, code, t, prev, last, qty, *_ = line.split(",")
            if t == "10":
                k = int(d), code
                check(k not in found, k)
                found[k] = gap(int(prev), last, qty)
    check(found.keys() == set(product(range(1, 26), CODES)), job)
    return (v, a, s), found


def lower(values):
    return sum(x < 0 for x in values)


def higher(values):
    return sum(x > 0 for x in values)


if __name__ == "__main__":
    root = Path(sys.argv[1])
    seeds = list(map(int, (root / "log/seeds").read_text().split()))
    versions = sys.argv[3:]
    check(
        len(set(seeds)) == len(seeds) == 7 and len(set(versions)) == len(versions) > 0,
        seeds,
        versions,
    )
    print(len(versions) * 14, "局 14 路复核开盘集合", flush=True)
    with ProcessPoolExecutor(14) as pool:
        data = dict(pool.map(read, product([root], versions, (16, 316), seeds)))
    rows = []
    for v, a, stock in product(versions, (16, 316), ["all", *CODES]):
        opened = [
            [
                px
                for (_, c), px in data[v, a, s].items()
                if px is not None and (stock == "all" or c == stock)
            ]
            for s in seeds
        ]
        values = sum(opened, [])
        rows.append(
            dict(
                version=v,
                arm=a,
                code=stock,
                days=875 if stock == "all" else 175,
                traded=len(values),
                negative=lower(values),
                positive=higher(values),
                flat=values.count(0),
                median_bp=round(median(values), 4) if values else "",
                more_negative_seeds=sum(lower(ps) > higher(ps) for ps in opened),
            )
        )
    write(Path(sys.argv[2]), rows)
