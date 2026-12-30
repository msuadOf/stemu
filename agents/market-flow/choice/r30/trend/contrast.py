"""按同一局的原分配、保人数重排与独立抽样分开计算配对变化。"""

import csv
import sys
from functools import lru_cache
from pathlib import Path
from roster import SEEDS, MODES, OWNERS, expected, write

FIELDS = ("two", "missing_bid", "frozen60", "lower", "no_trade")


@lru_cache(maxsize=None)
def reverse(seed, v):
    return frozenset(o for o in OWNERS if expected(seed, o, MODES[v])["reverse"])


def changes(seed):
    return tuple(len(reverse(seed, v)) for v in ("base", "trend", "permute"))


def pair(seed, v1, v2):
    return reverse(seed, v1) == reverse(seed, v2)


def contrasts(base, split, permute):
    if not base or base.keys() != split.keys() or base.keys() != permute.keys():
        raise ValueError("三版指标范围不同")
    row = {}
    for k in base:
        row[k + "_permute"] = permute[k] - base[k]
        row[k + "_numbers"] = split[k] - permute[k]
    return row


def main(out, *sources):
    inputs = {}
    for source in sources:
        with source.open() as f:
            for r in csv.DictReader(f):
                if (
                    r["code"] != "all"
                    or r["seed"] == "all"
                    or r["version"] not in ("main", "trend", "permute")
                ):
                    continue
                seed = int(r["seed"])
                v = "base" if r["version"] == "main" else r["version"]
                key = r["price"], seed, v
                values = {k: int(r[k]) for k in FIELDS}
                if inputs.setdefault(key, values) != values:
                    raise ValueError(f"重复统计不符 {key}")
    if len(inputs) != len(MODES) * 2 * len(SEEDS):
        raise ValueError(f"统计条数不符 {len(inputs)}")
    rows = []
    for price in ("original", "200"):
        for seed in SEEDS:
            a, b, c = changes(seed)
            if a != c or (a == b) != pair(seed, "trend", "permute"):
                raise ValueError("重排人数或顺序不符")
            for x, y in (("base", "trend"), ("base", "permute"), ("trend", "permute")):
                if (
                    pair(seed, x, y)
                    and inputs[price, seed, x] != inputs[price, seed, y]
                ):
                    raise ValueError(f"身份相同但市场不同 {price} {seed} {x} {y}")
            values = contrasts(
                *(inputs[price, seed, v] for v in ("base", "trend", "permute"))
            )
            rows.append(
                dict(
                    price=price,
                    seed=seed,
                    base=a,
                    split=b,
                    permute=c,
                    permuted=int(not pair(seed, "base", "permute")),
                    **values,
                )
            )
    write(out, rows)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
