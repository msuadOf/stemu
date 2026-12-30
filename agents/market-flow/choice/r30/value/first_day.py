"""核查 27 组首日报告及中性投入成本下的静态开业预算。"""

import json
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from audit import CODES, SEEDS, SHARES, write
from detail import event
from value import rhe


def opening(i):
    """按 company/assembly.rs 的数字复算开业前两步。没有假定企业实际交易必按中性成本执行。"""
    code, total = CODES[i], SHARES[i]
    key = 0xCBF29CE484222325
    for b in code.encode("ascii"):
        key = ((key ^ b) * 0x100000001B3) % 2**64
    multiple = 1 + key % 6
    demand = max(100, total * 4 * multiple // (40 * 250))
    price = 2400 + (key >> 16) % 5 * 100
    raw = 5 * demand * price
    cash = total * 30 // 100 * 100
    purchase = raw + rhe(raw * 1300, 10_000)
    return dict(
        code=code,
        shares=total,
        cash=cash,
        multiple=multiple,
        units=demand,
        unit_price=price,
        first_purchase=purchase,
        admin=demand * 100,
        conversion=demand * 800,
    )


def scan(job):
    root, path, seed = job
    reports = {}
    rows = []
    for arm in (16, 316):
        stem = path / f"day1/arm-{arm}/{seed}"
        original = root / f"base/arm-{arm}/{seed}"
        for suffix in (".csv", ".minute", ".plans"):
            p = stem.with_suffix(suffix).read_bytes()
            with original.with_suffix(suffix).open("rb") as full:
                if not p or full.read(len(p)) != p:
                    raise ValueError(f"首日轨迹不同 {stem} {suffix}")
        count = 0
        seen = set()
        replay = []
        with stem.with_suffix(".log").open() as f:
            for line in f:
                if line.startswith(("I,1,", "O,1,", "L,1,")):
                    replay.append(line)
                if line.startswith("W30,"):
                    data = json.loads(line[4:])
                    row = event(data, False)
                    i = data[1]
                    seen.add(i)
                    count += 1
                    new = i not in reports
                    if reports.setdefault(i, data[6]) != data[6]:
                        raise ValueError(f"不同年报 {seed} {i}")
                    if new:
                        rows.append(
                            dict(
                                seed=seed,
                                code=CODES[i],
                                report_id=row["period_id"],
                                revenue=row["revenue"],
                                profit=row["profit"],
                                free=row["free"],
                            )
                        )
        with original.with_suffix(".log").open() as f:
            if not replay or replay != [
                line for line in f if line.startswith(("I,1,", "O,1,", "L,1,"))
            ]:
                raise ValueError(f"首日申报、成交或估值快照不同 {stem}")
        if not count or seen != set(range(5)):
            raise ValueError(f"报告不齐 {seed} {arm} {seen}")
    return sorted(rows, key=lambda r: r["code"])


def main(root, path, output):
    with ProcessPoolExecutor(16) as pool:
        rows = [
            r
            for batch in pool.map(scan, [(root, path, s) for s in SEEDS])
            for r in batch
        ]
    if len(rows) != len(SEEDS) * len(CODES):
        raise ValueError("年报条数与夹具不符")
    write(output / "opening.csv", [opening(i) for i in range(5)])
    write(output / "first_day.csv", rows)
    for code in CODES:
        sample = [r for r in rows if r["code"] == code]
        print(
            code,
            "零营收",
            sum(r["revenue"] == 0 for r in sample),
            "归母亏损",
            sum(r["profit"] < 0 for r in sample),
            "FCFE 非正",
            sum(r["free"] <= 0 for r in sample),
        )


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]))
