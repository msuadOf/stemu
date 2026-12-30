"""把 10 bp 提频实验的无量分钟与主表逐局核对，另计真实拒单。"""

import csv
import sys
from itertools import product
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor
from silence import process, SEEDS, check, KEYS, FLAGS


def main(root, out, dest):
    with (root / "final/seeds.csv").open() as f:
        expected = {
            (r["version"], int(r["arm"]), int(r["seed"])): int(r["zero"])
            for r in csv.DictReader(f)
        }
    jobs = [
        (root, out, *args)
        for args in product(("wide10", "cage_wide10"), (16, 316), SEEDS)
    ]
    out.mkdir()
    print("28 局，14 路核对无量分钟与价格笼子回报", flush=True)
    with ProcessPoolExecutor(14) as pool, dest.open("x") as f:
        columns = ["version", "arm", "seed", "zero", *KEYS, *FLAGS, "rejected"]
        w = csv.DictWriter(f, fieldnames=columns, lineterminator="\n")
        w.writeheader()
        for meta, n, _, _ in pool.map(process, jobs):
            check(
                n["zero"] == expected[meta["version"], meta["arm"], meta["seed"]], meta
            )
            w.writerow({**meta, **{k: n[k] for k in columns[3:]}})


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
