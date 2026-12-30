"""逐次核对真实主动买单来自初选买、反向卖、换股还是观望。"""

from collections import Counter, defaultdict
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor
import sys
import csv
import gzip
from audit import check, write, stamp


def source(orig, code, delta, want):
    check(want > 0, want)
    if orig != code:
        return "switch"
    if delta == 0:
        return "idle"
    return "buy" if delta > 0 else "reverse"


def run(path):
    v, a, s = path.name.split(".")[0].split("-")
    n = Counter()
    examples = {}
    with gzip.open(path, "rt") as f:
        for row in csv.DictReader(f):
            tick = int(row["tick"])
            if not 16 <= stamp(tick) <= 252:
                continue
            want = int(row["want"])
            delta = int(row["delta"])
            if want > 0 and int(row["active"]):
                check(len(row["orders"].split()) == 1, row)
                n[source(row["orig"], row["code"], delta, want)] += 1
            if (
                row["verdict"] == "veto"
                and delta * int(row["pending"]) > 0
                and int(row["old_buy_fill"]) + int(row["old_sell_fill"]) > 0
            ):
                examples.setdefault("veto", row)
    return v, a, s, n, examples


if __name__ == "__main__":
    src = Path(sys.argv[1])
    print("14 路按初选细分主动买入", flush=True)
    totals = defaultdict(Counter)
    cases = []
    with ProcessPoolExecutor(14) as pool:
        for v, a, s, n, examples in pool.map(run, sorted(src.glob("*.csv.gz"))):
            totals[v, a].update(n)
            if v == "keep":
                cases.extend(
                    dict(version=v, arm=a, seed=s, event=k, **row)
                    for k, row in examples.items()
                )
    with (src / "summary.csv").open() as f:
        for r in csv.DictReader(f):
            if r["group"] == "all":
                n = totals[r["version"], r["arm"]]
                check(
                    int(r["active_buy"])
                    == sum(n[k] for k in ("buy", "reverse", "switch", "idle")),
                    r,
                    n,
                )
    write(
        src,
        "causes.csv",
        [dict(version=v, arm=a, **n) for (v, a), n in sorted(totals.items())],
    )
    write(src, "cases.csv", cases)
