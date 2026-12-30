"""汇总 27 种子的完整连续竞价，按实际观察计次，另存逐种子分母。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from audit import CATEGORIES, CODES, SEEDS, write
from detail import run
from value import cents

MISSING = ("disabled", "nonpositive_profit", "nonpositive_value", "no_growth")
STYLES = ("DeepValue", "Growth", "Balanced", "Defensive", "ActiveTrader")
ARM = (("base", 16), ("base", 316), ("value", 316))


def check_counts(x):
    if x["valid"] != sum(x[v] for v in CATEGORIES) or x["total"] != x["valid"] + sum(
        x[v] for v in MISSING
    ):
        raise ValueError(f"评分或不可用分母不平 {x}")


def grouped(key, counts):
    check_counts(counts)
    group, price, scope, item = key
    return dict(group=group, price=price, scope=scope, item=item, **counts)


def inspect(job):
    return run(job, "complete")


def main(root, out):
    with (out / "first_day.csv").open() as f:
        opening = {
            (int(x["seed"]), x["code"], int(x["report_id"])): tuple(
                int(x[k]) for k in ("revenue", "profit", "free")
            )
            for x in csv.DictReader(f)
        }
    if len(opening) != len(SEEDS) * len(CODES):
        raise ValueError("首日报告复核缺失")
    jobs = [(root, group, arm, seed) for group, arm in ARM for seed in SEEDS]
    combined = defaultdict(Counter)
    by_seed, crossings = [], []
    with ProcessPoolExecutor(16) as pool:
        for rows, _, coverage, reports, events in pool.map(inspect, jobs):
            crossings.extend(events)
            print(coverage, flush=True)
            for (i, report_id), x in reports.items():
                key = coverage["seed"], CODES[i], report_id
                actual = (
                    cents(x["revenue"]),
                    cents(x["net_income_to_parent"]),
                    sum(
                        cents(x[v])
                        for v in ("operating_cf", "investing_cf", "financing_cf")
                    ),
                )
                if actual != opening[key]:
                    raise ValueError(f"25 日财务基准变化 {key}")
            for row in rows:
                check_counts(row)
                key = tuple(row[k] for k in ("group", "price", "scope", "item"))
                combined[key].update(
                    {k: v for k, v in row.items() if k != "seed" and isinstance(v, int)}
                )
                if row["item"] == "all":
                    by_seed.append(
                        dict(
                            **row,
                            windows=coverage["windows"],
                            no_trade_days=coverage["no_trade_days"],
                            unseen=coverage["unseen"],
                            no_continuous=coverage["no_continuous"],
                            series=coverage["series"],
                            revised=coverage["revised"],
                        )
                    )
    for (group, price, scope, item), all_counts in list(combined.items()):
        if item != "all":
            continue
        for values in (STYLES, CODES):
            by = Counter()
            for k in values:
                counts = combined.get((group, price, scope, k))
                if counts is not None:
                    by.update(counts)
            if by != all_counts:
                raise ValueError(f"分项不守恒 {group} {price} {scope} {values}")
    table = [grouped(k, x) for k, x in sorted(combined.items())]
    expected = sum(
        x["crossings"] + x["skip"] for x in table if x["scope"] == x["item"] == "all"
    )
    if len(crossings) != expected:
        raise ValueError(f"跨界汇总不符 {len(crossings)} {expected}")
    write(out / "crossings.csv", crossings)
    write(out / "full.csv", table)
    write(out / "seeds.csv", by_seed)
    for row in table:
        if row["item"] == "all":
            print(row)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
