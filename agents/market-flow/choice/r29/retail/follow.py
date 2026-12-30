"""买入判断仅触发撤单时，回看本股前单方向，并跟踪当日下一次选股与买单。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from retail import CODES, write


def follow(t, i, o, orders, fills, selected):
    first = (t - 1) // 255 * 255 + 1
    end = first + 254
    previous = next(
        (j for j in range(t - 1, first - 1, -1) if (j, i, o) in orders), None
    )
    if previous is None or (t, i, o) in orders:
        raise ValueError(f"撤单前无委托或同拍另报 {t} {i} {o}")
    revisit = min((j for j in selected if t < j <= end), default=None)
    next_buy = next(
        (j for j in range(t + 1, end + 1) if orders.get((j, i, o)) == "B"), None
    )
    return (
        orders[previous, i, o],
        previous,
        revisit,
        next_buy,
        fills.get((next_buy, i, o), 0),
    )


def verify_side(side, qty):
    if (side == "B" and qty > 0) or (side == "S" and qty < 0):
        return
    raise ValueError("原单申报与当时执行方向不一致")


def scan(root):
    d = root / "trace"
    with (d / "windows.csv").open() as f:
        sample = {
            (int(x["tick"]), int(x["stock"]))
            for x in csv.DictReader(f)
            if x["window"] == "upstream"
        }
    orders, fills, selected = {}, Counter(), defaultdict(dict)
    cancels = []
    with (d / "2001.log").open() as f:
        for line in f:
            if line.startswith("R29R,"):
                v = line.strip().split(",")
                t, o, i = map(int, v[1:4])
                selected[i, o][t] = (v[4], v[5], int(v[7]))
                if (t, i) in sample and int(v[6]) > 0 and int(v[10]):
                    cancels.append((t, i, o))
            elif line.startswith("O,"):
                v = line.strip().split(",")
                if v[5] != "R":
                    continue
                offset = (int(v[1]) - 1) * 255
                t, i, o = offset + int(v[2]), int(v[3]), int(v[8])
                if v[4] == "N":
                    if orders.setdefault((t, i, o), v[6]) != v[6]:
                        raise ValueError("同户同拍同股双方向申报")
                else:
                    k = offset + int(v[10]), i, o
                    if k[0] > t or orders.get(k) != "B":
                        raise ValueError("买入成交与原委托方向或时钟不符")
                    fills[k] += int(v[7])
    rows = []
    for t, i, o in sorted(cancels):
        side, prev, revisit, buy, filled = follow(
            t, i, o, orders, fills, selected[i, o]
        )
        path = selected[i, o]
        verify_side(side, path[prev][2])
        if buy is not None:
            verify_side("B", path[buy][2])
        rows.append(
            dict(
                variant=root.name,
                tick=t,
                code=CODES[i],
                owner=o,
                prior_side=side,
                prior_tick=prev,
                next_selected=revisit,
                next_buy=buy,
                next_buy_filled=filled,
                prior_action=path[prev][0],
                prior_reason=path[prev][1],
                action=path[t][0],
                reason=path[t][1],
                next_action=path[revisit][0] if revisit is not None else None,
                next_reason=path[revisit][1] if revisit is not None else None,
            )
        )
    return rows


if __name__ == "__main__":
    root = Path(sys.argv[1])
    with ProcessPoolExecutor(3) as pool:
        groups = list(pool.map(scan, [root / v for v in ("base", "stress", "trial")]))
    write(Path(sys.argv[2]), [x for group in groups for x in group])
