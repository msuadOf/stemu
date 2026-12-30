"""逐笔连通 600101 的报价、入簿前盘口、实际成交和终止。价格为分，数量为股。"""

from collections import Counter
from concurrent.futures import ProcessPoolExecutor
import csv
import io
import json
from pathlib import Path
import re
import sys


def liquidity(side, price, bid, ask):
    if side == "Buy":
        return int(0 < ask <= price)
    if side == "Sell":
        return int(0 < price <= bid)
    raise ValueError(f"未知方向 {side}")


def check(ok, *context):
    if not ok:
        raise ValueError(context)


def unpack(item):
    if isinstance(item, str):
        return item, {}
    check(len(item) == 1, item)
    return next(iter(item.items()))


class Tape:
    def __init__(self):
        self.placed = {}
        self.orders = {}

    def enter(self, tick, key, phase, route, side, qty, bid, ask):
        check(key not in self.placed and key not in self.orders and qty > 0, key, qty)
        fixed = re.fullmatch(r"Fixed\((-?\d+)\)", route)
        check(fixed or route in ("Highest", "Lowest", "Market"), route)
        self.placed[key] = dict(
            when=tick,
            order=key,
            phase=phase,
            side=side,
            qty=qty,
            price=int(fixed[1]) if fixed else "",
            route=route,
            bid=bid or "",
            ask=ask or "",
        )

    def accept(self, key, price, down, up):
        order = self.placed[key]
        check(
            "rejection" not in order and down <= price <= up and price > 0, key, price
        )
        check(order["price"] in ("", price), key, price, order)
        order.update(price=price, rejection="", lower=down, upper=up)

    def reject(self, key, reason):
        order = self.placed[key]
        check("rejection" not in order and reason, key, reason)
        order.update(rejection=reason, lower="", upper="")

    def fact(self, day, tick, event):
        name, data = unpack(event)
        check(data["code"] == 3 and int(data["qty"]) > 0, event)
        qty = int(data["qty"])
        if name == "Execution":
            for side, key in (("Buy", "taker"), ("Sell", "maker")):
                row = self.orders[data[key]]
                p = int(data["price_cents"])
                check(
                    row["day"] == day
                    and row["side"] == side
                    and not row["reason"]
                    and qty <= row["remaining"],
                    row,
                    event,
                )
                check(
                    0 < p <= row["price"] if side == "Buy" else p >= row["price"] > 0,
                    event,
                    row,
                )
                active = data["side"]
                check(active in (None, "Buy", "Sell"), event)
                field = (
                    "auction"
                    if active is None
                    else "aggressive"
                    if active == side
                    else "passive"
                )
                if field == "aggressive":
                    check(row["tick"] == tick and row["marketable"] == 1, row, event)
                row[field] += qty
                row["remaining"] -= qty
                if row["remaining"] == 0:
                    row.update(reason="Filled", closed_at=tick)
            return
        key = data["order"]
        account = int(data["account"])
        if name == "Terminated":
            row = self.orders[key]
            reason, why = unpack(data["reason"])
            check(
                row["day"] == day
                and row["tick"] <= tick
                and row["account"] == account
                and row["remaining"] == qty
                and not row["reason"],
                event,
                row,
            )
            check((reason == "Aborted") == bool(row["rejection"]), event, row)
            row.update(reason=reason, closed_at=tick, review=why.get("reason", ""))
            return
        check(name == "Submitted", name)
        order = self.placed.pop(key)
        check(
            order.pop("when") == 255 * (day - 1) + tick
            and order["side"] == data["side"]
            and order["qty"] == qty,
            key,
            day,
            tick,
            order,
            data,
        )
        check("rejection" in order, order)
        marketable = ""
        if order["phase"] == "Continuous" and not order["rejection"]:
            marketable = liquidity(
                order["side"], order["price"], order["bid"] or 0, order["ask"] or 0
            )
        motive, details = unpack(data["motive"])
        source = {
            "InstitutionPlan": "P",
            "Retail": "R",
            "Hot": "H",
            "InstitutionIntraday": "T",
        }[motive]
        check((source == "P") == bool(data["plan"]), data)
        self.orders[key] = dict(
            day=day,
            tick=tick,
            account=account,
            source=source,
            **order,
            marketable=marketable,
            aggressive=0,
            passive=0,
            auction=0,
            closed_at="",
            reason="",
            remaining=qty,
            review="",
            original=details.get("reason", ""),
            style=details.get("style", ""),
            plan=data["plan"]["sequence"] if data["plan"] else "",
        )

    def finish(self):
        check(not self.placed, len(self.placed))
        for r in self.orders.values():
            check(
                r["reason"]
                and sum(r[k] for k in ("aggressive", "passive", "auction", "remaining"))
                == r["qty"],
                r,
            )
            check((r["marketable"] == 1) == (r["aggressive"] > 0), r)
        return list(self.orders.values())


def summary(rows):
    both = sum(r["auction"] for r in rows)
    active = sum(r["aggressive"] for r in rows)
    check(both % 2 == 0 and active == sum(r["passive"] for r in rows), both, active)
    continuous = [r for r in rows if r["phase"] == "Continuous"]
    one = [r for r in continuous if r["bid"] and r["ask"] and r["ask"] - r["bid"] == 1]
    return dict(
        submitted=len(rows),
        continuous=len(continuous),
        rejected=sum(bool(r["rejection"]) for r in continuous),
        buys=sum(r["side"] == "Buy" for r in continuous),
        sells=sum(r["side"] == "Sell" for r in continuous),
        marketable=sum(r["marketable"] == 1 for r in continuous),
        one_tick=len(one),
        one_cross=sum(r["marketable"] == 1 for r in one),
        active_qty=active,
        auction_qty=both // 2,
        volume=both // 2 + active,
    )


def write(path, rows):
    f = io.StringIO()
    w = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
    w.writeheader()
    w.writerows(rows)
    data = f.getvalue().encode()
    if path.exists():
        check(path.read_bytes() == data, "两次逐笔诊断不一致", path)
    else:
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as out:
            out.write(data)


def read_tape(stem):
    tape = Tape()
    with stem.with_suffix(".log").open() as fp:
        for line in fp:
            if line.startswith("F30,"):
                _, day, tick, event = line.split(",", 3)
                tape.fact(int(day), int(tick), json.loads(event))
            elif line.startswith("N30,"):
                _, tick, key, phase, route, side, qty, bid, ask = line.strip().split(
                    ","
                )
                tape.enter(
                    int(tick),
                    int(key),
                    phase,
                    route,
                    side,
                    int(qty),
                    int(bid),
                    int(ask),
                )
            elif line.startswith("K30,"):
                tape.accept(*map(int, line.strip().split(",")[1:]))
            elif line.startswith("J30,"):
                _, key, reason = line.strip().split(",")
                tape.reject(int(key), reason)
    rows = tape.finish()
    with stem.with_suffix(".csv").open() as fp:
        daily = [r for r in csv.DictReader(fp) if r["code"] == "600101"]
    check(len(daily) == 25 and rows, stem)
    stats = []
    for day, bar in enumerate(daily, 1):
        subset = [r for r in rows if r["day"] == day]
        s = summary(subset)
        check(s["volume"] == int(bar["qty"]), stem, day, s, bar)
        stats.append(dict(day=day, date=bar["date"], **s))
    return rows, stats


def process(root, v, a, seed):
    key = Path(v) / f"arm-{a}" / str(seed)
    rows, stats = read_tape(root / "detail" / key)
    path = root / "tape" / key
    path.parent.mkdir(parents=True, exist_ok=True)
    write(path.with_suffix(".csv"), rows)
    write(path.with_suffix(".daily"), stats)
    picked = 11 if seed == 503 else 24
    subset = [r for r in rows if r["day"] == picked and r["phase"] == "Continuous"]
    print(
        v,
        a,
        seed,
        len(rows),
        stats[picked - 1],
        Counter((r["source"], r["reason"]) for r in subset),
        flush=True,
    )


if __name__ == "__main__":
    root = Path(sys.argv[1])
    jobs = [
        (root, v, a, seed)
        for v in sys.argv[2:]
        for a in (16, 316)
        for seed in (503, 2001)
    ]
    check(jobs, "需要指定轨迹")
    with ProcessPoolExecutor(min(12, len(jobs))) as pool:
        futures = [pool.submit(process, *job) for job in jobs]
        for f in futures:
            f.result()
