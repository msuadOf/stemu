"""R29 高价种子 2001 上游窗口，只替换估值尺度，保留每拍其他四项原值与权重。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from audit import CODES, insert, write
from detail import event
from edges import nearest, review
from value import rhe, score


def combine(components, weights):
    if len(components) != 5 or sum(weights) != 10_000 or min(weights) < 0:
        raise ValueError(f"权重非法 {components} {weights}")
    numerator = denominator = 0
    for value, fraction in zip(components, weights, strict=True):
        if value is None:
            continue
        if not -10_000 <= value <= 10_000:
            raise ValueError(f"信号越界 {components}")
        numerator += fraction * value
        denominator += fraction
    return rhe(numerator, denominator)


def check(job):
    root, group = job
    previous = root.parent / "astra-r29" / group
    with (previous / "trace/windows.csv").open() as f:
        windows = {
            (int(row["tick"]), int(row["stock"]))
            for row in csv.DictReader(f)
            if row["window"] == "upstream"
        }
    signals, summaries, details, current = {}, {}, {}, {}
    with (previous / "detail/2001.log").open() as f:
        for line in f:
            if not line.startswith("D29,"):
                continue
            row = line.strip().split(",")
            key = tuple(map(int, row[1:4]))
            if key[:2] in windows:
                values = tuple(int(x) if x else None for x in row[4:9])
                weights = tuple(map(int, row[9:14]))
                insert(signals, key, (values, weights, int(row[-1])))
    with (root / f"detail/{group}/arm-316/2001.log").open() as f:
        for line in f:
            if line.startswith("W30,"):
                fact = json.loads(line[4:])
                current[fact[0], fact[1]] = event(fact, False)
            elif line.startswith("V30,"):
                t, i, o, profile, p, _, actual, w = json.loads(line[4:])
                if (t, i) in windows:
                    insert(
                        details,
                        (t, i, o),
                        (profile["Institution"], p, actual, w, current[o, i]),
                    )
            elif line.startswith("P29,"):
                key, obs = review(line)
                if key[:2] in windows:
                    insert(summaries, key, obs)
    if (
        not signals
        or signals.keys() != summaries.keys()
        or signals.keys() != details.keys()
    ):
        raise ValueError(f"评分未对齐 {group}")
    result = defaultdict(Counter)
    for k, (components, weights, current_price) in signals.items():
        style, price, actual, weight, item = details[k]
        seen, total, ready, threshold, _ = summaries[k]
        if (style, price, actual, weight, total) != (
            seen,
            current_price,
            components[0],
            weights[0],
            combine(components, weights),
        ):
            raise ValueError(f"原始评分复算不一致 {group} {k}")
        if actual is None:
            if ready == "ready":
                raise ValueError(f"信念就绪但没有基本面分 {group} {k}")
            continue
        if ready != "ready" or not weight:
            raise ValueError(f"有效基本面分与机构权重不符 {group} {k}")
        edge = nearest(price, item["low"], item["high"])
        mapped = score(price, item["other_low"], item["other_high"])
        after = combine((mapped, *components[1:]), weights)
        diff = dict(
            valid=1,
            actual_buy=int(total >= threshold),
            actual_sell=int(total <= -threshold),
            nearest_unchanged=int(edge == actual),
            mapped_buy=int(after >= threshold),
            mapped_sell=int(after <= -threshold),
            sell_to_buy=int(total <= -threshold and after >= threshold),
        )
        for name in ("all", CODES[k[1]], style):
            result[name].update(diff)
    return [
        dict(group=group, item=name, **counts)
        for name, counts in sorted(result.items())
    ]


def main(root, output):
    with ProcessPoolExecutor(2) as pool:
        rows = [
            r
            for batch in pool.map(check, [(root, g) for g in ("base", "stress")])
            for r in batch
        ]
    write(output / "composite.csv", rows)
    for row in rows:
        if row["item"] == "all":
            print(row)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
