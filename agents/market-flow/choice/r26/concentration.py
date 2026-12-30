"""分解 000812 的做 T 买单，区分本人订单规模变化和其他机构接单份额变化。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from response import write


def orders(lines):
    data = defaultdict(Counter)
    outstanding = {}
    for line in lines:
        if not line.startswith("O,"):
            continue
        v = line.strip().split(",")
        if v[3] != "0" or v[5] != "T" or v[4] == "N" and v[6] != "B":
            continue
        day, qty, owner = map(int, (v[1], v[7], v[8]))
        t = int(v[2] if v[4] == "N" else v[10])
        k = day, owner, t
        r = data[day, owner]
        if not (501 <= owner <= 525 and 1 <= day <= 40 and qty > 0):
            raise ValueError(f"委托越界 {line}")
        if v[4] == "N":
            if k in outstanding:
                raise ValueError(f"重复委托 {line}")
            outstanding[k] = qty
            r.update(tickets=1, accepted=qty)
        else:
            if v[4] not in ("A", "B", "S") or outstanding.get(k, 0) < qty:
                raise ValueError(f"做 T 买入成交与受理不符 {line}")
            outstanding[k] -= qty
            r.update(
                filled=qty,
                auction=qty if v[4] == "A" else 0,
                active=qty if v[4] == "B" else 0,
            )
    return data


def scan(path):
    with path.open() as f:
        return orders(f)


def summarize(root):
    names = ("both", "learn")
    rows = []
    with (root / "tail-long/long_days.csv").open() as f:
        ledger = {
            (r["version"], int(r["day"]), r["owner"]): r for r in csv.DictReader(f)
        }
    with ProcessPoolExecutor(2) as pool:
        runs = pool.map(scan, [root / "long" / v / "2001.log" for v in names])
        for version, data in zip(names, runs, strict=True):
            for start, end in ((1, 20), (21, 25), (26, 39), (40, 40)):
                for label in ("512", "others"):
                    total = Counter()
                    participants = set()
                    for d in range(start, end + 1):
                        part = Counter()
                        for o in range(501, 526):
                            if (o == 512) == (label == "512"):
                                part.update(data[d, o])
                                if data[d, o]["filled"]:
                                    participants.add(o)
                        total.update(part)
                        if d < 40:
                            mine = int(ledger[version, d, "512"]["new_T"])
                            all_t = int(ledger[version, d, "all"]["T_all"])
                            if part["filled"] != (
                                mine if label == "512" else all_t - mine
                            ):
                                raise ValueError(f"成交与库存不符 {d} {label}")
                    rows.append(
                        dict(
                            version=version,
                            start=start,
                            end=end,
                            owner=label,
                            buyers=len(participants),
                            **{
                                k: total[k]
                                for k in (
                                    "tickets",
                                    "accepted",
                                    "filled",
                                    "active",
                                    "auction",
                                )
                            },
                        )
                    )
    write(root / "response/concentration.csv", rows)


if __name__ == "__main__":
    summarize(Path(sys.argv[1]))
