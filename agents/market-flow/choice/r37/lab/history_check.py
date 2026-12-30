"""复核原有研究组、重跑组及不同路径中连续下跌的暴露。"""

import csv
import sys
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor
from collections import defaultdict
from itertools import product
from results import LAB, SEEDS, m, require

sys.path.insert(0, str(LAB.parents[1] / "r36/lab"))
from replay import verify
from tail import draw, streak


def jobs(root):
    controls = {
        "base": "score_base",
        "cage_wide10": "score_cage",
        "wide10": "score_wide",
        "wait_adapt": "wait_adapt",
        "wait_budget": "wait_budget",
    }
    return [
        (root, "old/" + v, "../astra-r36/" + controls[v], a, s)
        for v, a, s in product(controls, (16, 316), (2001, 2004))
    ] + [
        (root, "retry/" + v, v, a, s)
        for v, a, s in product(("cost_wait", "cost_combo", "replica"), (16, 316), SEEDS)
    ]


def path_record(days):
    require(len(days) == 25, len(days))
    close = [int(days[0]["prev"])] + [int(r["close"]) for r in days]
    require(close[:-1] == [int(r["prev"]) for r in days], days)
    down = [x > y for x, y in zip(close[:-1], close[1:], strict=True)]
    return sum(down), streak(down), draw(close)


def paths(root, versions, out):
    data = []
    for v, a, s in product(versions, (16, 316), SEEDS):
        records = defaultdict(list)
        with (root / v / f"arm-{a}" / f"{s}.csv").open() as f:
            for row in csv.DictReader(f):
                require(int(row["seed"]) == s, row)
                records[row["code"]].append(row)
        require(len(records) == 5, v, a, s)
        for code, days in records.items():
            down, run, bp = path_record(days)
            data.append(
                dict(
                    version=v,
                    arm=a,
                    seed=s,
                    code=code,
                    first=days[0]["prev"],
                    last=days[-1]["close"],
                    down=down,
                    run=run,
                    max_draw_bp=bp,
                )
            )
    m.write(out / "paths.csv", data)


if __name__ == "__main__":
    root = Path(sys.argv[1])
    if sys.argv[2] == "replay":
        with ProcessPoolExecutor(14) as p:
            m.write(root / "checks.csv", list(p.map(verify, jobs(root))))
    else:
        paths(root, sys.argv[3:], Path(sys.argv[2]))
