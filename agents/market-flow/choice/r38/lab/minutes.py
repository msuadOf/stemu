"""从分时独立核对主动方向与零成交，避免只看汇总比例。"""

import csv
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path


def audit(lines, count):
    seen = set()
    zero = two = 0
    for line in lines:
        d, _, code, t, _, _, qty, _, _, _, own, b, s = line.split(",")
        if not 16 <= int(t) <= 252:
            continue
        k = int(d), code, int(t)
        buy, sell = int(b), int(s)
        if k in seen or int(own) or min(buy, sell) < 0 or buy + sell != int(qty):
            raise ValueError(line)
        seen.add(k)
        zero += not (buy or sell)
        two += bool(buy and sell)
    if len(seen) != count:
        raise ValueError(len(seen), count)
    return zero, two


def read(stem):
    with stem.open() as stream:
        if (
            next(stream).strip()
            != "day,date,code,tick,prev,last,qty,amount,bid,ask,own,buy,sell"
        ):
            raise ValueError(stem)
        return audit(stream, 237 * 125)


def check(root, versions):
    seeds = (root / "log/seeds").read_text().split()
    if len(seeds) != len(set(seeds)) or len(seeds) != 7:
        raise ValueError(seeds)
    expected = {}
    if not versions:
        with (root / "all/summary.csv").open() as f:
            expected = {
                (r["version"], int(r["arm"])): (float(r["zero_pct"]), int(r["two"]))
                for r in csv.DictReader(f)
            }
        versions = list(dict.fromkeys(v for v, a in expected))
    with ProcessPoolExecutor(14) as pool:
        for v in versions:
            for a in (16, 316):
                counts = list(
                    pool.map(
                        read, [root / v / f"arm-{a}" / (s + ".minute") for s in seeds]
                    )
                )
                x, y = map(sum, zip(*counts))
                result = round(x * 100 / (7 * 237 * 125), 4), y
                if expected and expected[v, a] != result:
                    raise ValueError(v, a, result, expected[v, a])
                print(v, a, *result)


if __name__ == "__main__":
    check(Path(sys.argv[1]), sys.argv[2:])
