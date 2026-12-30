"""逐日核对零成交时的双边报价、价差与真实申报。"""

import csv
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import sys
from market import CODES, SEEDS, PRICES, VERSIONS, read, write


def spread(bid, ask):
    if not bid or not ask:
        return 0, 0, 0
    gap = int(ask) - int(bid)
    if int(bid) <= 0 or gap <= 0:
        raise ValueError(f"报价异常 {bid}/{ask}")
    return 1, int(gap == 1), gap


def order(line):
    event, d, t, i, kind, m, side, qty, _ = line.strip().split(",")
    if (
        event != "O"
        or kind != "N"
        or side not in ("B", "S")
        or m not in ("T", "P", "R", "H")
        or int(qty) <= 0
    ):
        raise ValueError(f"零量日存在成交或申报字段错误 {line}")
    return int(d), int(t), int(i), side, m, int(qty)


def scan_idle(job):
    root, price, v, arm, seed = job
    path = root / f"arm-{arm}" / str(seed)
    bars = read(path.with_suffix(".csv"))
    dates = sorted({r["date"] for r in bars})
    counts = {
        (dates.index(r["date"]) + 1, CODES.index(r["code"])): Counter()
        for r in bars
        if int(r["qty"]) == 0
    }
    if not counts:
        return []
    with path.with_suffix(".minute").open() as f:
        reader = csv.reader(f)
        next(reader)
        for d, date, code, t, _, _, qty, _, bid, ask, *_ in reader:
            k = int(d), CODES.index(code)
            if k not in counts or not 16 <= int(t) <= 252:
                continue
            x = counts[k]
            if int(qty) or date != dates[k[0] - 1] or int(t) != x["minutes"] + 16:
                raise ValueError(f"零量日拍序或数量异常 {path} {k}")
            both, one, cents = spread(bid, ask)
            x.update(
                minutes=1,
                both=both,
                one=one,
                gap_sum=cents,
                missing_bid=int(not bid),
                missing_ask=int(not ask),
            )
    with path.with_suffix(".log").open() as f:
        for line in f:
            if not line.startswith("O,"):
                continue
            _, d, _, i, _ = line.split(",", 4)
            key = int(d), int(i)
            if key not in counts:
                continue
            _, t, _, side, m, q = order(line)
            x = counts[key]
            x[side] += 1
            x[side + "_qty"] += q
            if 16 <= t <= 252:
                x["continuous_" + side] += 1
                x[m + "_" + side] += 1
    rows = []
    fields = "minutes both one gap_sum missing_bid missing_ask B S B_qty S_qty continuous_B continuous_S T_B P_B R_B H_B T_S P_S R_S H_S".split()
    for (d, i), x in sorted(counts.items()):
        if x["minutes"] != 237:
            raise ValueError(f"零量日分钟缺少 {path} {d} {i}")
        rows.append(
            dict(
                price=price,
                version=v,
                seed=seed,
                code=CODES[i],
                date=dates[d - 1],
                **{f: x[f] for f in fields},
            )
        )
    return rows


if __name__ == "__main__":
    root, alerts, out = map(Path, sys.argv[1:])
    expected = {
        (x["price"], v, int(x["seed"]), x["code"], x["date"]): int(
            x[f"{v}_missing_bid"]
        )
        for x in read(alerts)
        for v in VERSIONS
        if int(x[f"{v}_no_trade"])
    }
    jobs = [
        (root, p, v, arm + i, s)
        for p, arm in PRICES.items()
        for i, v in enumerate(VERSIONS)
        for s in SEEDS
    ]
    print("24 路核对 108 局中的零量股票日", flush=True)
    with ProcessPoolExecutor(24) as pool:
        rows = [x for group in pool.map(scan_idle, jobs) for x in group]
    for x in rows:
        if (
            expected.pop(
                tuple(x[k] for k in ("price", "version", "seed", "code", "date"))
            )
            != x["missing_bid"]
        ):
            raise ValueError(f"与分时缺买一不符 {x}")
    if expected:
        raise ValueError("缺少已标注的零量股票日")
    write(out, rows)
    print("零量股票日核验通过", len(rows))
