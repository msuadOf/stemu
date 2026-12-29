"""按机构实际主动成交定位分时变化，保留同期其他成交，不能解读为单笔因果效应。"""

import csv
import sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from statistics import mean

from gallery import prior


def measure(last, tick, side):
    if side not in ("Buy", "Sell") or last[tick] is None:
        raise ValueError(f"主动成交方向或最新价异常 {tick} {side}")
    start, end = (16, 135) if tick <= 135 else (136, 252)
    if tick + 5 > end:
        return None

    def visible(t):
        return next(
            (last[i] for i in range(t, start - 1, -1) if last[i] is not None), None
        )

    before = visible(tick - 1)
    if before is None:
        return None
    sign = 1 if side == "Buy" else -1
    return sign * (last[tick] - before), sign * (visible(tick + 5) - before)


def events(job):
    root, seed = job
    path = root / "dual" / str(seed)
    prices = defaultdict(dict)
    with path.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            prices[r["day"], r["code"]][int(r["tick"])] = (
                int(r["last"]) if r["last"] else None
            )
    result = []
    seen = set()
    with path.with_suffix(".orders").open() as f:
        for r in csv.DictReader(f):
            if r["kind"] != "Inst" or not int(r["active"]):
                continue
            t, qty = int(r["tick"]), int(r["accepted"])
            key = r["day"], r["code"], t
            if key in seen:
                raise ValueError(f"机构主动成交同拍多单，需要另行区分 {seed} {key}")
            seen.add(key)
            observed = measure(prices[key[:2]], t, r["side"])
            if observed is None:
                continue
            size = (
                "300-1000"
                if 300 <= qty <= 1000
                else "5000-10000"
                if 5000 <= qty <= 10000
                else "other"
            )
            result.append((r["code"], size, r["side"], *observed))
    return result


def main(root):
    print(f"分时成交核对 {len(prior.SEEDS)} 路", flush=True)
    grouped = defaultdict(list)
    with ProcessPoolExecutor(len(prior.SEEDS)) as pool:
        for rows in pool.map(events, [(root, s) for s in prior.SEEDS]):
            for code, size, side, now, later in rows:
                for c in (code, "all"):
                    for s in (side, "all"):
                        grouped[c, size, s].append((now, later))
    records = []
    for (code, size, side), pairs in sorted(grouped.items()):
        now, later = zip(*pairs, strict=True)
        records.append(
            dict(
                code=code,
                accepted_range=size,
                side=side,
                samples=len(now),
                now_cents=mean(now),
                after5_cents=mean(later),
                same_direction=sum(x > 0 for x in now),
                still_ahead=sum(x > 0 for x in later),
            )
        )
    prior.write(root / "impact.csv", records)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
