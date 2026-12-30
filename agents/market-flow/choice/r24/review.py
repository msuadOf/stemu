"""核对 ActiveTrader 原有计划卖单从排队到主动尝试的真实时间分布。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r22.trace_memory import reconcile, SEEDS, write  # noqa: E402


def measure(lines, styles):
    r = Counter(
        cancel=0,
        one=0,
        two=0,
        three_plus=0,
        minutes=0,
        partial_fill=0,
        partial_proposal=0,
        proposed=0,
        left=0,
        paid=0,
        wait=0,
        active=0,
        other=0,
        unmatched=0,
    )
    for v in reconcile(lines, {}):
        if v["owner"] not in styles:
            raise ValueError(f"未知账户 {v}")
        if v["side"] != "S" or styles[v["owner"]] != "ActiveTrader":
            continue
        if v["kind"] and not v["accepted"]:
            raise ValueError(f"重报未受理 {v}")
        r.update(
            cancel=1,
            one=int(v["age"] == 1),
            two=int(v["age"] == 2),
            three_plus=int(v["age"] >= 3),
            minutes=v["age"],
            partial_fill=int(v["left"] < v["posted"]),
            partial_proposal=int(v["proposed"] < v["left"]),
            proposed=v["proposed"],
            left=v["left"],
            paid=int(v["kind"] == "A"),
            wait=int(v["kind"] == "W"),
            active=v["active"],
            other=v["other"],
            unmatched=int(not v["kind"]),
        )
    return r


def scan(job):
    root, mode, arm, seed = job
    stem = root / mode / f"arm-{arm}" / str(seed)
    styles = {}
    with stem.with_suffix(".plans").open() as f:
        for r in csv.DictReader(f):
            if styles.setdefault(int(r["owner"]), r["style"]) != r["style"]:
                raise ValueError(f"风格不一致 {stem}")
    with stem.with_suffix(".log").open() as f:
        return mode, arm, measure(f, styles)


def main(root):
    jobs = [
        (root, m, a, s)
        for m in ("uniform", "impact", "pace", "sell")
        for a in (17, 317)
        for s in SEEDS
    ]
    total = defaultdict(Counter)
    with ProcessPoolExecutor(24) as pool:
        for m, a, r in pool.map(scan, jobs):
            total[m, a].update(r)
    write(
        root / "review.csv", [dict(mode=m, arm=a, **r) for (m, a), r in total.items()]
    )


if __name__ == "__main__":
    main(Path(sys.argv[1]))
