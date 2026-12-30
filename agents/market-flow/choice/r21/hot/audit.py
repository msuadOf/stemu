"""按 R20 的 O 记录核对每局同户成交，成交方向按 ADR-0042 判定。"""

import csv
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

SEEDS = (7, 13, 42, 89, 503, 607, 709, *range(2001, 2021))
ARMS = (16, 17, 316, 317)
FIELDS = "own own_count own_hot same_tick own_buy own_sell other_hot total".split()


def scan(tape):
    stats = Counter()
    for line in tape:
        if not line.startswith("O,"):
            continue
        row = line.rstrip().split(",")
        if len(row) == 9 and row[4] == "N":
            continue
        if len(row) != 15 or row[4] not in ("A", "B", "S"):
            raise ValueError(f"未知成交行 {line}")
        direction, buy, sell = row[4:7]
        qty, buyer, seller, bt, st = map(int, row[7:12])
        if qty <= 0:
            raise ValueError(f"成交量必须为正 {line}")
        stats["total"] += qty
        if buyer != seller:
            if "H" in (buy, sell):
                stats["other_hot"] += qty
            continue
        stats["own_count"] += 1
        stats["own"] += qty
        if buy == sell == "H":
            stats["own_hot"] += qty
        if bt == st:
            stats["same_tick"] += qty
        if direction == "B":
            stats["own_buy"] += qty
        if direction == "S":
            stats["own_sell"] += qty
    return stats


def read(path):
    with path.open() as tape:
        return scan(tape)


def main(root):
    with (root / "metrics-results/metrics_seeds.csv").open() as f:
        expected = {
            (int(r["arm"]), int(r["seed"])): (int(r["own"]), int(r["qty"]))
            for r in csv.DictReader(f)
            if r["code"] == "all"
        }
    pairs = [(a, s) for a in ARMS for s in SEEDS]
    if set(pairs) != set(expected):
        raise ValueError("逐种子分组不完整")
    paths = [root / f"arm-{a}/{s}.log" for a, s in pairs]
    rows = []
    with ProcessPoolExecutor(24) as pool:
        for pair, stats in zip(pairs, pool.map(read, paths), strict=True):
            if (stats["own"], stats["total"]) != expected[pair]:
                raise ValueError(f"逐笔与分钟成交不符 {pair}")
            rows.append([*pair, *(stats[k] for k in FIELDS)])
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(["arm", "seed", *FIELDS])
    writer.writerows(rows)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
