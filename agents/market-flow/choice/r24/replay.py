"""对 R22 重放逐项核对。O 来自顺序探针，X 由各组并发输出，保留每一行的出现次数。"""

import csv
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r23.compare import SEEDS  # noqa: E402


def verify(old, new):
    def extract(lines):
        orders = []
        retries = Counter()
        for row in lines:
            if row.startswith("O,"):
                orders.append(row)
            elif row.startswith("X,"):
                retries[row] += 1
        return orders, retries

    orders, traces = extract(old)
    current, updates = extract(new)
    if not orders or orders != current or traces != updates:
        raise ValueError("受理、成交或重报发生变化")
    return len(orders), sum(traces.values())


def scan(job):
    old, new, stem = job
    with (old / stem).open() as a, (new / stem).open() as b:
        try:
            return verify(a, b)
        except ValueError as err:
            raise ValueError(f"无法复现 {stem}") from err


def verify_counts(summary, actual):
    wanted = {
        r["arm"]: int(r["sell_chase_sync"])
        for r in summary
        if r["code"] == "all" and r["arm"] in ("17", "317")
    }
    if not wanted or wanted != actual:
        raise ValueError(f"风险汇总与追价核对不符 {wanted} {actual}")


def main(root, old):
    jobs = [
        (old, root / "uniform", f"arm-{a}/{s}.log") for a in (17, 317) for s in SEEDS
    ]
    with ProcessPoolExecutor(24) as pool:
        rows = list(pool.map(scan, jobs))
    print("基准重放局数、O 行数、X 行数", len(rows), *map(sum, zip(*rows)))
    with (root / "sales-uniform-impact-pace-sell/sales.csv").open() as f:
        totals = list(csv.DictReader(f))
    for mode in ("uniform", "impact", "pace", "sell"):
        counts = {r["arm"]: int(r["sync"]) for r in totals if r["mode"] == mode}
        table = old if mode == "uniform" else root / mode
        with (table / "risk-results/summary.csv").open() as f:
            verify_counts(csv.DictReader(f), counts)
        print(mode, counts)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
