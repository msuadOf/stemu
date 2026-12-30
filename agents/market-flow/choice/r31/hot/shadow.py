"""仅在已有下跌信号的动量卖单上复原当时公开五档，剔除本人后重判。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import csv
import json
import sys
from life import check, write, absolute, CODES, SEEDS


def visible(book, owner, bids):
    levels = sorted({p for p, _, _ in book}, reverse=bids)[:5]
    levels_qty = Counter()
    for p, o, q in book:
        if o != owner:
            levels_qty[p] += q
    return [(p, levels_qty[p]) for p in levels if levels_qty[p] > 0]


def imbalance(bids, asks):
    b = sum(q for _, q in bids)
    a = sum(q for _, q in asks)
    return (b - a) / (b + a) if a + b else 0


def counter(bids, asks, lower, upper, last, trapped):
    if not bids:
        # 这里只复核远离跌停的新空买盘。跌停新封单的厚度需另查。
        if asks and (last <= lower or asks[0][0] == lower):
            return "lower", 0
        if asks and trapped:
            return "rescue", min(asks[0][0] + 1, upper)
        return "wait", 0
    if imbalance(bids, asks) < -0.55 or bids[0][0] <= lower + 2:
        return "wait", 0
    return "sell", bids[0][0]


def read(folder, name):
    with (folder / name).open() as f:
        return list(csv.DictReader(f))


def inspect(row, book, own, arm, seed):
    o = int(row["owner"])
    bids, asks = book
    b, a = visible(bids, None, True), visible(asks, None, False)
    check(b and b[0] == (int(row["bid"]), int(row["bq"])), row, b)
    check((a[0] if a else (0, 0)) == (int(row["ask"]), int(row["aq"])), row, a)
    check(imbalance(b, a) == float(row["imbalance"]), row, b, a)
    be, ae = visible(bids, o, True), visible(asks, o, False)
    # 隐藏第六档不补入公开五档。另列若重新发布五档时的最优价，仅用于审计。
    all_ext = sorted({p for p, owner, q in bids if owner != o}, reverse=True)
    cost = int(row["cost"]) if row["cost"] else 0
    size, last = int(row["size"]), int(row["px"])
    trapped = (
        int(row["held"]) >= max(size * 2, 500)
        and cost > 0
        and (last - cost) / cost <= -0.07
    )
    action, px = counter(be, ae, int(row["floor"]), int(row["cap"]), last, trapped)
    if action == "rescue":
        # 其他股票同拍已提出的买单金额按两倍含费估计，检查余款足够本次全量自救。
        check(int(row["cash"]) > 2 * (own + px * (size * 3 // 200) * 100), row, px)
    return dict(
        arm=arm,
        seed=seed,
        tick=row["tick"],
        owner=o,
        code=row["code"],
        bid=b[0][0],
        depth=b[0][1],
        own_bid=sum(q for p, owner, q in bids if p == b[0][0] and owner == o),
        own_ask=sum(q for p, owner, q in asks if a and p == a[0][0] and owner == o),
        best_external=be[0][0] if be else 0,
        best_any=all_ext[0] if all_ext else 0,
        external_ask=ae[0][0] if ae else 0,
        imbalance=imbalance(b, a),
        external_imbalance=imbalance(be, ae),
        actual=row["signal"],
        action=action,
        price=px,
    )


def replay(job):
    root, out, arm, seed = job
    folder = out / f"{arm}-{seed}"
    chosen = defaultdict(list)
    idx = defaultdict(int)
    for order in read(folder, "orders.csv"):
        if order["side"] == "Buy":
            idx[order["tick"], order["owner"]] += int(order["price"]) * int(
                order["qty"]
            )
    for row in read(folder, "signals.csv"):
        t = int(row["tick"])
        if (
            16 <= (t - 1) % 255 + 1 <= 252
            and row["signal"] in ("sell", "dump")
            and "Sell" in row["proposal"]
        ):
            chosen[t].append(row)
    ticks = sorted(chosen, reverse=True)
    result = []
    orders = {}
    prices = {}

    def drain(t):
        while ticks and ticks[-1] <= t:
            for r in chosen[ticks.pop()]:
                rows = [[], []]
                i = CODES.index(r["code"])
                for stock, o, side, p, q in orders.values():
                    if i == stock:
                        rows[int(side == "Sell")].append((p, o, q))
                result.append(inspect(r, rows, idx[r["tick"], r["owner"]], arm, seed))

    with (root / f"base/arm-{arm}/{seed}.log").open() as f:
        for line in f:
            if not ticks:
                break
            if line.startswith("K31,"):
                _, k, p, _, _ = line.split(",")
                prices[int(k)] = int(p)
            if not line.startswith("F31,"):
                continue
            _, d, m, raw = line.split(",", 3)
            drain(absolute(int(d), int(m)))
            ((kind, r),) = json.loads(raw).items()
            q = int(r["qty"])
            if kind == "Submitted":
                k = r["order"]
                if k in prices:
                    orders[k] = [
                        r["code"],
                        int(r["account"]),
                        r["side"],
                        prices.pop(k),
                        q,
                    ]
                continue
            if kind == "Terminated":
                k = r["order"]
                if r["reason"] != "Aborted":
                    check(orders.pop(k)[4] == q, r)
                continue
            check(kind == "Execution", r)
            for k in (r["maker"], r["taker"]):
                orders[k][4] -= q
                check(orders[k][4] >= 0, k)
                if orders[k][4] == 0:
                    del orders[k]
    drain(6376)
    return result


if __name__ == "__main__":
    root, out, target = map(Path, sys.argv[1:])
    print("14 路复核动量卖出前的五档及个人未成交量", flush=True)
    with ProcessPoolExecutor(14) as pool:
        results = list(
            pool.map(replay, [(root, out, a, s) for a in (16, 316) for s in SEEDS])
        )
    rows = [r for part in results for r in part]
    write(target, rows)
    print(Counter((r["arm"], r["action"]) for r in rows))
