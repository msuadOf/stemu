"""按 R22 逐笔事实重建 000812 每日开盘承接，独立核对在途账和隔夜账。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path


def closing_signal(prev, close, low):
    """复核 OpeningEstimate 的次日估价条件，和当日真实触跌分别报告。"""
    ret = close / prev - 1
    return ret <= -0.095 or (close == low and ret <= -0.07)


def origin(m):
    if m == "InstitutionIntraday":
        return "T"
    if not isinstance(m, dict) or len(m) != 1:
        raise ValueError(f"未知委托动机 {m}")
    return {"Hot": "H", "Retail": "R", "InstitutionPlan": "P"}[next(iter(m))]


def inventory(held, bought, sold):
    if set(bought) - set(held) or set(sold) - set(held):
        raise ValueError("交割账户不在机构名册")
    if any(sold.get(i, 0) > q for i, q in held.items()):
        raise ValueError("机构卖出超过隔夜量")
    return {i: q + bought.get(i, 0) - sold.get(i, 0) for i, q in held.items()}


class Book:
    def __init__(self):
        self.orders = {}
        self.live = {}
        self.filled = Counter()
        self.execs = Counter()

    def apply(self, tick, fact):
        ((kind, j),) = fact.items()
        q = int(j["qty"])
        if q <= 0:
            raise ValueError("变化量非正")
        if kind == "Execution":
            bo, so = j["taker"], j["maker"]
            b, s = self.orders[bo], self.orders[so]
            if b["side"] != "Buy" or s["side"] != "Sell":
                raise ValueError("买卖腿反向")
            self.execs.update({bo: q, so: q})
            side = {"Buy": "B", "Sell": "S", None: "A"}[j["side"]]
            return [
                side,
                b["role"],
                s["role"],
                q,
                int(b["account"]),
                int(s["account"]),
                b["tick"],
                s["tick"],
                int(j["price_cents"]),
                bo,
                so,
            ]
        key = j["order"]
        user = int(j["account"])
        if kind == "Submitted":
            if key in self.orders:
                raise ValueError("重复受理")
            role = origin(j["motive"])
            self.orders[key] = dict(j, tick=tick, role=role)
            self.live[key] = q
            return ["N", role, j["side"][0], q, user]
        if (
            kind not in ("Filled", "Terminated")
            or user != int(self.orders[key]["account"])
            or q > self.live[key]
            or (kind == "Terminated" and q != self.live[key])
        ):
            raise ValueError("受理归属或余量错配")
        if kind == "Filled":
            self.filled[key] += q
        self.live[key] -= q
        if self.live[key] == 0:
            del self.live[key]

    def audit(self, resting, lower):
        remaining = {}
        result = Counter()
        for k, user, side, price, q in resting:
            o = self.orders[k]
            if (
                (int(o["account"]), o["side"]) != (user, side)
                or k in remaining
                or price < lower
            ):
                raise ValueError("逐笔与在途快照身份或价格不符")
            remaining[k] = q
            result[side] += q
            if side == "Sell":
                if price == lower:
                    result[o["role"]] += q
                    if motive(o) == "Panic/PositionRisk/Exit":
                        result["panic"] += q
                if o["role"] == "P":
                    result["plan_sell"] += q
        if remaining != self.live:
            raise ValueError("逐笔与在途快照余量不符")
        return result


def sources(root, arm):
    f = root / f"arm-{arm}" / "2001"
    with f.with_suffix(".csv").open() as src:
        bars = [r for r in csv.DictReader(src) if r["code"] == "000812"]
    if (
        len(bars) != 25
        or any(r["seed"] != "2001" for r in bars)
        or int(bars[0]["prev"]) != 7550
    ):
        raise ValueError("种子、股票日或初价不符")
    tape = defaultdict(list)
    ledger = Counter()
    with f.with_suffix(".log").open() as log:
        for line in log:
            if not line.startswith(("O,", "L,")):
                continue
            r = line.strip().split(",")
            if r[3] != "0":
                continue
            if r[0] == "O":
                tape[int(r[1]), int(r[2])].append(r[4:])
            else:
                d, i, _, side, q, _, _ = map(int, r[1:])
                ledger[d, i, side] += q
    return bars, tape, ledger


def motive(o):
    if o["role"] != "R":
        return o["role"]
    r = o["motive"]["Retail"]
    return "/".join(r[k] for k in ("style", "reason", "action"))


def first_execution(arm, day, tick, book, trade):
    b, s = book.orders[trade[-2]], book.orders[trade[-1]]
    return dict(
        arm=arm,
        day=day,
        tick=tick,
        price=trade[8],
        quantity=trade[3],
        active=trade[0],
        buyer=trade[4],
        buy_tick=b["tick"],
        buy_reason=motive(b),
        seller=trade[5],
        sell_tick=s["tick"],
        sell_reason=motive(s),
        buy_order=trade[-2],
        sell_order=trade[-1],
    )


def scan(job):
    raw, target, arm = job
    bars, tape, ledger = sources(raw, arm)
    days, first = [], []
    prior = None
    with (target / f"{arm}.jsonl").open() as f:
        rows = map(json.loads, f)
        for d, bar in enumerate(bars, 1):
            head = next(rows)
            if d != head["day"] or head["date"] != bar["date"]:
                raise ValueError("日历未对齐")
            held = {i: q for i, q, _ in head["owners"]}
            if (
                set(held) != set(range(501, 526))
                or len(head["owners"]) != 25
                or (prior is not None and prior != held)
            ):
                raise ValueError(f"隔夜库存错配 {arm} {d}")
            book = Book()
            orders, buys, sells = Counter(), Counter(), Counter()
            lower = int(bar["lower"])
            first_day = None
            prices = []
            call_orders = {}
            no_bid = no_ask = total = touched = auction = 0
            for tick in range(1, 256):
                row = next(rows)
                if (row["day"], row["tick"]) != (d, tick):
                    raise ValueError("重放拍序不符")
                record = []
                for event in row["facts"]:
                    trade = book.apply(tick, event)
                    if trade is None:
                        continue
                    record.append(list(map(str, trade)))
                    if trade[0] == "N":
                        orders["new", trade[1], trade[2]] += trade[3]
                        continue
                    if first_day is None:
                        first_day = first_execution(arm, d, tick, book, trade)
                        first_day["seller_limit_t9"] = call_orders.get(trade[-1])
                        first_day["buyer_limit_t9"] = call_orders.get(trade[-2])
                        first.append(first_day)
                    _, b, s, q, bid, sid, _, _, price, _, _ = trade
                    prices.append(price)
                    if b in "PT":
                        buys[bid] += q
                    if s in "PT":
                        sells[sid] += q
                    orders["fill", b, "B"] += q
                    orders["fill", s, "S"] += q
                    if price == lower:
                        touched += q
                    if tick == 10:
                        auction += q
                    total += q
                if record != tape.pop((d, tick), []):
                    raise ValueError(f"重放与历史受理或成交不一致 {arm} {d} {tick}")
                m = row["market"]
                if tick in (9, 15):
                    snapshot = book.audit(row["resting"], lower)
                    if tick == 9:
                        call = snapshot
                        call_orders = {k: p for k, _, _, p, _ in row["resting"]}
                    else:
                        start = snapshot
                        start_ask = m["best_ask"]
                        start_bid = m["best_bid"]
                # 连续竞价拍前共 237 个截面。第 252 拍末已进入收盘集合的可见性过滤。
                if 15 <= tick < 252:
                    depth = Counter()
                    for k, q in book.live.items():
                        depth[book.orders[k]["side"]] += q
                    if any(
                        sum(q for _, q in m[field]) != depth[side]
                        for field, side in (("bids", "Buy"), ("asks", "Sell"))
                    ):
                        raise ValueError(f"拍末公开盘口数量不符 {arm} {d} {tick}")
                    no_bid += not m["bids"]
                    no_ask += not m["asks"]
            if book.execs != book.filled or (total, touched) != (
                int(bar["qty"]),
                int(bar["lower_qty"]),
            ):
                raise ValueError("成交腿、日线或触跌量不符")
            if prices and (min(prices), max(prices), prices[-1]) != tuple(
                int(bar[k]) for k in ("low", "high", "close")
            ):
                raise ValueError(f"收盘或高低价不一致 {arm} {d}")
            for user in held:
                if (buys[user], sells[user]) != (
                    ledger.pop((d, user, 0), 0),
                    ledger.pop((d, user, 1), 0),
                ):
                    raise ValueError("机构分户交割不平")
            prior = inventory(held, buys, sells)
            days.append(
                dict(
                    arm=arm,
                    day=d,
                    date=bar["date"],
                    prev=bar["prev"],
                    lower=lower,
                    close=bar["close"],
                    low=bar["low"],
                    signal_for_next=int(
                        closing_signal(
                            int(bar["prev"]), int(bar["close"]), int(bar["low"])
                        )
                    )
                    if prices
                    else None,
                    min_inst_cash=min(c for _, _, c in head["owners"]),
                    volume=total,
                    at_lower=touched,
                    overnight=sum(held.values()),
                    inst_buy=sum(buys.values()),
                    inst_sell=sum(sells.values()),
                    t9_buy=call["Buy"],
                    t9_sell=call["Sell"],
                    t9_retail_lower=call["R"],
                    t9_panic_lower=call["panic"],
                    t9_plan_lower=call["P"],
                    auction=auction,
                    t15_bid=start_bid,
                    t15_ask=start_ask,
                    t15_buy=start["Buy"],
                    t15_sell=start["Sell"],
                    t15_plan_sell=start["plan_sell"],
                    t15_retail_lower=start["R"],
                    t15_plan_lower=start["P"],
                    no_bid=no_bid,
                    no_ask=no_ask,
                    **{
                        f"{k}_{role}_{side}": orders[k, role, side]
                        for k in ("new", "fill")
                        for role in "PTHR"
                        for side in "BS"
                    },
                )
            )
        if next(rows, None) is not None or tape or ledger:
            raise ValueError("重放或原始数据超出样本范围")
    return days, first


if __name__ == "__main__":
    raw, target = map(Path, sys.argv[1:])
    with ProcessPoolExecutor(2) as pool:
        a, b = pool.map(scan, [(raw, target, arm) for arm in (316, 317)])
    for name, rows in zip(("daily", "first"), [a[0] + b[0], a[1] + b[1]], strict=True):
        with (target / f"{name}.csv").open("w") as f:
            writer = csv.DictWriter(f, fieldnames=rows[0], lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
