"""复用既有逐笔核验器。R37 以同组重复运行替代跨轮旧样本比较。"""

import sys
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor
from itertools import product

from results import LAB, SEEDS, m, read, require

sys.path.insert(0, str(LAB.parents[1] / "r35/lab"))
import measure
import shocks
from r36.flows import flows

original = measure.read


def heldout(job):
    root, v, a, s = job
    # 按本次实验根目录读取，避免 base 和 combo 被解释成 R35 专有的历史回放键。
    (_, arm, seed), facts, stats, packed = original((root / v, ".", a, s))
    require((arm, seed) == (a, s), job)
    return (v, a, s), facts, stats, packed


def analyze(kind, root, out, versions):
    require(SEEDS == tuple(map(int, (root / "log/seeds").read_text().split())), root)
    if kind == "flow":
        refs = flows.references()
        require(set(SEEDS).isdisjoint(k[2] for k in refs), root)
        flows.SEEDS = SEEDS
        flows.references = lambda: {k: r for k, r in refs.items() if k[2] in SEEDS}
        flows.main(root, out / "fill", versions)
    elif kind == "market":
        measure.m.SEEDS = SEEDS
        measure.read = heldout
        measure.main(root, out / "final", versions)
    elif kind == "shock":
        jobs = [(root, *k) for k in product(versions, (16, 316), SEEDS)]
        with ProcessPoolExecutor(14) as pool:
            all_rows = list(pool.map(shocks.analyze, jobs))
        expected = read(out / "final/seeds.csv", True)
        rows = []
        for key, events in all_rows:
            require(len(events) == int(expected.pop(key)["jump100"]), key)
            rows.extend(events)
        require(not expected, expected.keys())
        m.write(out / "final/jumps.csv", rows)
    elif kind == "replay":
        sys.path.insert(0, str(LAB.parents[1] / "r36/lab"))
        import replay

        replay.m.SEEDS = SEEDS
        replay.main(root, out / "replay.csv", ["replica=wait_budget"])
    else:
        raise ValueError(kind)


if __name__ == "__main__":
    analyze(sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]), sys.argv[4:])
