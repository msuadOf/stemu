"""区分相邻实成价格方向、主动方和同单扫档。"""

import sys
from pathlib import Path
from collections import defaultdict
from report import records, m, require


def counts(rows):
    out = dict.fromkeys(
        "down100 down500 t_sell_down100 t_buy_up100 t_sell_down500 t_buy_up500 sweep_down100 retail_sell_down100 plan_sell_down100 hot_sell_down100".split(),
        0,
    )
    for r in rows:
        p, q = int(r["prior"]), int(r["price"])
        diff = abs(q - p) * 10000
        require(min(p, q) > 0 and diff >= 100 * p, r)
        sell = r["side"] == "S"
        role = r["aggressor"]
        require(role in ("T", "P", "R", "H") and r["side"] in ("S", "B"), r)
        if p > q:
            out["down100"] += 1
            out["down500"] += diff >= 500 * p
            out["sweep_down100"] += r["kind"] == "sweep"
            if sell:
                tag = {"T": "t", "P": "plan", "R": "retail", "H": "hot"}[role]
                out[tag + "_sell_down100"] += 1
                if role == "T":
                    out["t_sell_down500"] += diff >= 500 * p
        elif not sell and role == "T":
            out["t_buy_up100"] += 1
            out["t_buy_up500"] += diff >= 500 * p
    return out


def summarize(out):
    jumps = defaultdict(list)
    for r in records(out / "final/jumps.csv"):
        jumps[r["version"], r["arm"]].append(r)
    result = []
    for row in records(out / "summary.csv"):
        v, a = row["version"], row["arm"]
        rows = jumps.pop((v, a))
        n = counts(rows)
        require(
            len(rows) == int(row["jump100"])
            and all(n[k] == int(row[k]) for k in ("down100", "down500")),
            row,
        )
        result.append(
            dict(
                version=v,
                arm=a,
                jump100=len(rows),
                **n,
                jump_per_10k=round(10000 * len(rows) / int(row["pairs"]), 4),
            )
        )
    require(not jumps, jumps.keys())
    m.write(out / "tails.csv", result)


if __name__ == "__main__":
    summarize(Path(sys.argv[1]))
