"""独立复算每次旧买价暂停，按真实成交还原买入时钟，保留路径与同拍影子判断的区别。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r20.metrics.metrics import write  # noqa: E402


def minute(day, tick):
    # 仅适用于本次 255 拍、开盘前 15 拍、收盘 3 拍的研究夹具。
    return 240 * (day - 1) + min(237, max(0, tick - 16)) * 240 // 237


def validate(buy, price, close, age, threshold):
    if (
        age < 0
        or min(buy, price, close, threshold) <= 0
        or (buy - price) * 10000 < threshold * buy
    ):
        raise ValueError("缺少原逆向暂停或时钟回拨")
    weight = max(0, 960000 - max(0, age - 240) * threshold)
    ref = min(close, buy) * 960000 + max(0, buy - close) * weight
    return int(price * 960000 * 10000 <= ref * (10000 - threshold))


def match_q(mask, other, stage):
    if not (mask & 8) or bool(mask & ~8) != bool(other):
        raise ValueError("原掩码与重放不一致")
    if other:
        return "other"
    return "buy" if stage in ("pause", "narrow_pause") else "no_buy"


def compare(left, right):
    def split(lines):
        ledger, retries = [], Counter()
        for row in lines:
            if row.startswith(("O,", "L,")):
                ledger.append(row)
            elif row.startswith("X,"):
                retries[row] += 1
        return ledger, retries

    a, b = split(left), split(right)
    if not a[0] or a != b:
        raise ValueError("委托成交、交割或重报偏离基线")


def verify(stem, original, days):
    for suffix in [".csv", ".minute", ".plans"]:
        r = original.with_suffix(suffix).read_bytes()
        data = stem.with_suffix(suffix).read_bytes()
        if not r or not data.startswith(r) or (days == 40 and data != r):
            raise ValueError(f"重放不同 {stem} {original} {suffix}")

    def selected(path):
        with path.with_suffix(".log").open() as f:
            for row in f:
                if row.startswith(("O,", "L,")) and int(row.split(",", 2)[1]) <= days:
                    yield row
                if row.startswith("X,") and int(row.split(",", 3)[2]) <= 255 * days:
                    yield row

    compare(selected(stem), selected(original))


def orders(lines):
    # 同拍按买入订单号聚合，依引擎顺序取最后一笔买入的整分均价。
    buys = defaultdict(lambda: [0, 0])
    tickets = Counter()
    fills = Counter()
    memories = {}
    for line in lines:
        if line.startswith("M,"):
            if line.count(",") == 4:
                continue  # R20 同拍双向成交摘要
            if line.count(",") != 11:
                raise ValueError(f"未知 M 记录 {line}")
            t, owner, *v = map(int, line.strip().split(",")[1:])
            if (t, owner) in memories:
                raise ValueError("同拍重复风险评估")
            memories[t, owner] = v
        if not line.startswith("O,"):
            continue
        v = line.strip().split(",")
        if v[3] != "0":
            continue
        day, tick, qty, owner = map(int, (v[1], v[2], v[7], v[8]))
        t = (day - 1) * 255 + tick
        if v[4] == "N":
            if v[5:7] == ["T", "B"]:
                tickets[t, owner] += qty
            continue
        if v[5] not in ("P", "T"):
            continue
        b = buys[owner, t, int(v[13])]
        b[0] += qty
        b[1] += qty * int(v[12])
        if v[5] == "T":
            fills[(day - 1) * 255 + int(v[10]), owner] += qty
    if any(q > tickets[k] for k, q in fills.items()):
        raise ValueError("真实买入超过受理股数")
    by_owner = defaultdict(list)
    for (owner, t, order), (qty, gross) in sorted(buys.items()):
        by_owner[owner].append((t, order, gross // qty))
    return memories, by_owner, tickets, fills


def before(rows):
    """连续拍结束的卖一只供下一拍诊断。首个连续拍不以空白集合字段推断盘口。"""
    by_tick = {}
    traded = set()
    for r in rows:
        if r["code"] != "000812":
            continue
        day, tick = int(r["day"]), int(r["tick"])
        if int(r["qty"]) > 0:
            traded.add(day)
        if 16 <= tick < 252:
            key = (day - 1) * 255 + tick + 1
            if key in by_tick:
                raise ValueError(f"盘口重号 {key}")
            by_tick[key] = (int(r["ask"]) if r["ask"] else None, day not in traded)
    return by_tick


def scan(job):
    root, mode = job
    stem = root / "long" / mode / "2001"
    verify(stem, root / mode / "arm-317/2001", 25)
    if mode in ("uniform", "pace"):
        verify(stem.with_name("low"), root / mode / "arm-17/2001", 25)
    q = {}
    if mode == "uniform":
        old = root / "../astra-r24/exit/long/runs/uniform/2001"
        verify(stem, old, 40)
        with old.with_suffix(".log").open() as f:
            for row in f:
                if row.startswith("Q,"):
                    v = row.strip().split(",")
                    if int(v[8]) & 8:
                        q[int(v[1]), int(v[2])] = v
    with stem.with_suffix(".log").open() as f:
        records, buys, tickets, fills = orders(f)
    if not records or (mode == "uniform" and q.keys() != records.keys()):
        raise ValueError(f"原暂停记录缺失 {mode} {len(q)} {len(records)}")
    with stem.with_suffix(".csv").open() as f:
        market = [r for r in csv.DictReader(f) if r["code"] == "000812"]
    if len(market) != 40:
        raise ValueError("缺少完整 40 日行情")
    with stem.with_suffix(".minute").open() as f:
        book = before(csv.DictReader(f))
    if len(book) != 40 * 236:
        raise ValueError("拍前盘口缺失")
    witnesses = []
    rows = []
    for day, m in enumerate(market, 1):
        for owner in (0, 512):

            def within(k):
                return (k[0] - 1) // 255 + 1 == day and owner in (0, k[1])

            stats = Counter(
                raw=0,
                fresh=0,
                released=0,
                other=0,
                buy=0,
                no_buy=0,
                blocked=0,
                accepted=0,
                filled=0,
                direct_qty=0,
                direct_filled=0,
                old5454=0,
            )
            for k, qty in tickets.items():
                if within(k):
                    stats.update(accepted=qty, filled=fills[k])
            for k, v in records.items():
                if not within(k):
                    continue
                t, account = k
                buy, stamp, now, price, close, threshold, revised, other, active = v
                tick = (t - 1) % 255 + 1
                prior = [b for b in buys[account] if b[0] < t]
                if not prior:
                    raise ValueError(f"没有本人买入 {mode} {k}")
                at, order, avg = prior[-1]
                age = now - stamp
                if (
                    minute(day, tick),
                    minute((at - 1) // 255 + 1, (at - 1) % 255 + 1),
                    avg,
                    int(m["prev"]),
                ) != (now, stamp, buy, close):
                    raise ValueError(
                        f"时钟或价格不同 {mode} {k} {prior[-1]} {v} {minute(day, tick)} {minute((at - 1) // 255 + 1, (at - 1) % 255 + 1)}"
                    )
                if validate(buy, price, close, age, threshold) != revised or active != (
                    revised if mode in ("decay", "both") else 1
                ):
                    raise ValueError(f"重评不一致 {k}")
                if (active or other) and tickets[k]:
                    raise ValueError(f"暂停期间仍报买 {k}")
                stats.update(
                    raw=1,
                    fresh=int(age <= 240),
                    blocked=active,
                    old5454=int(buy == 5454),
                )
                if mode == "uniform":
                    z = q[k]
                    if (buy, threshold, price) != tuple(map(int, (z[12], z[13], z[5]))):
                        raise ValueError(f"原观察或记忆改变 {k}")
                    outcome = match_q(int(z[8]), other, z[14])
                    if not revised:
                        stats[outcome] += 1
                if tickets[k] and owner == 0:
                    ask, empty = book[t] if tick > 16 else (None, None)
                    risk_at_ask = None
                    if ask is not None:
                        risk_at_ask = int(
                            (buy - ask) * 10000 >= threshold * buy
                            and validate(buy, ask, close, age, threshold)
                        )
                    witnesses.append(
                        dict(
                            mode=mode,
                            day=day,
                            tick=tick,
                            owner=account,
                            prior_order=order,
                            prior_buy=buy,
                            age=age,
                            threshold=threshold,
                            price=price,
                            close=close,
                            ask=ask,
                            no_trade_yet=empty,
                            pause_at_ask=risk_at_ask,
                            qty=tickets[k],
                            filled=fills[k],
                        )
                    )
                if not revised:
                    stats.update(
                        released=1, direct_qty=tickets[k], direct_filled=fills[k]
                    )
            rows.append(
                dict(
                    mode=mode,
                    day=day,
                    owner=owner,
                    close=m["close"],
                    volume=m["qty"],
                    touch=int(int(m["lower_qty"]) > 0),
                    **stats,
                )
            )
    return rows, witnesses


def run(root):
    with ProcessPoolExecutor(4) as pool:
        data = list(
            pool.map(scan, [(root, m) for m in ("uniform", "pace", "decay", "both")])
        )
    write(root / "witness.csv", [r for _, items in data for r in items])
    write(root / "clock.csv", [r for rows, _ in data for r in rows])


if __name__ == "__main__":
    run(Path(sys.argv[1]))
