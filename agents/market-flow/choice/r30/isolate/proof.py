"""对本轮已完成的单次撤单重放再次确认日志、首笔委托和全天成交。"""

import csv
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from trial import check, publish


def unchanged(left, right, key):
    check(left.count(key) == right.count(key) == 1, key)
    k = left.index(key)
    check(
        k == right.index(key) and memoryview(left)[:k] == memoryview(right)[:k],
        "原始前缀改变",
        key,
    )
    return k


def agreed(r):
    if r["result"] == "not_eligible":
        return False
    check(
        r["result"] == "filled" and r["end"] == "Voluntary",
        "原有结果发生变化，需复查撤单和成交",
        r,
    )
    return True


def followup(rows, r):
    seen = [
        o
        for o in rows
        if o["source"] == "P"
        and int(o["tick"]) > int(r["tick"])
        and all(o[k] == r[k] for k in ("day", "account", "side", "plan"))
    ]
    check(seen, "未找到该次后续申报", r)
    first = seen[0]
    return dict(
        first_id=first["order"],
        first_qty=int(first["qty"]),
        first_aggressive=int(first["aggressive"]),
        orders=len(seen),
        total=sum(int(o["qty"]) - int(o["remaining"]) for o in seen),
        active=sum(int(o["aggressive"]) for o in seen),
    )


def split_volume(rows, total):
    def count(side, kind):
        return sum(int(r[kind]) for r in rows if r["side"] == side)

    buy = count("Buy", "aggressive")
    sell = count("Sell", "aggressive")
    call = count("Buy", "auction")
    check(
        call == count("Sell", "auction") and buy + sell + call == total,
        "成交与日量不符",
    )
    return dict(buy=buy, sell=sell, auction=call)


def confirm(job):
    root, r = job
    a, s, d = r["arm"], r["seed"], r["day"]
    original = root / "complete" / "base" / f"arm-{a}" / f"{s}.log"
    folder = root / "isolate" / f"{a}-{s}-{d}"
    time = (int(d) - 1) * 255 + int(r["tick"])
    serial = int(r["order"]) - (3 << 32)
    check(0 <= serial < 2**32, r)
    marker = f"CR30,{time},3,{r['account']},{r['plan']},{serial},".encode()
    k = unchanged(original.read_bytes(), (folder / f"{s}.log").read_bytes(), marker)
    with (folder / "orders.csv").open() as f:
        records = list(csv.DictReader(f))
        actual = followup(records, r)
        legs = split_volume(records, int(r["volume"]))
    check(
        actual["first_qty"] == int(r["new_qty"])
        and actual["total"] == int(r["same_plan_qty"])
        and actual["active"] == int(r["same_plan_aggressive"]),
        r,
        actual,
    )
    check(
        actual["first_qty"] == actual["first_aggressive"]
        and r["new_tick"] == r["first_trade"],
        r,
        actual,
    )
    return dict(
        arm=a,
        seed=s,
        day=d,
        account=r["account"],
        plan=r["plan"],
        bytes_before=k,
        wait=int(r["new_tick"]) - int(r["tick"]),
        **actual,
        **legs,
    )


if __name__ == "__main__":
    root = Path(sys.argv[1])
    jobs = []
    for arm in (16, 316):
        with (root / f"isolate/arm-{arm}.csv").open() as f:
            jobs.extend((root, r) for r in csv.DictReader(f) if agreed(r))
    check(len(jobs) == 9, "可复核的单次试验数变化", len(jobs))
    print("9 路逐字节比对及委托回溯", flush=True)
    with ProcessPoolExecutor(9) as pool:
        rows = list(pool.map(confirm, jobs))
    publish(root / "isolate/proof.csv", rows)
    print(len(rows), sum(r["first_qty"] for r in rows), sum(r["total"] for r in rows))
