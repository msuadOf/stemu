"""R25 用买卖腿、机构交割及次日收盘复核追跌后的成交风险。"""

from collections import Counter, defaultdict


def accounts(lines, days=25):
    """动机来自成交买腿，逐户逐股逐日核对双腿现金流。"""
    ledger = defaultdict(Counter)
    confirmed = {}
    for line in lines:
        if line.startswith("O,"):
            fields = line.strip().split(",")
            if fields[4] == "N":
                continue
            if len(fields) != 15 or fields[4] not in ("A", "B", "S"):
                raise ValueError(f"非预期逐笔格式 {line}")
            day, stock, qty, price = map(
                int, (fields[1], fields[3], fields[7], fields[12])
            )
            if not (1 <= day <= days and 0 <= stock < 5 and min(qty, price) > 0):
                raise ValueError(f"非预期逐笔量价或日序 {line}")
            for side in (0, 1):
                kind = fields[5 + side]
                owner = int(fields[8 + side])
                if (kind in ("P", "T")) != (501 <= owner <= 525):
                    raise ValueError(f"机构动机不符 {line}")
                if kind in ("P", "T"):
                    r = ledger[day, owner, stock]
                    gross = qty * price
                    if side == 0:
                        r.update(buy=qty, buy_gross=gross)
                        r[kind] += qty
                        r[kind + "_gross"] += gross
                    else:
                        r.update(sell=qty, sell_gross=gross)
        elif line.startswith("L,"):
            day, owner, stock, side, qty, gross, fee = map(int, line[2:].split(","))
            key = day, owner, stock, side
            if not (
                key not in confirmed
                and side in (0, 1)
                and qty > 0
                and gross > 0
                and fee >= 0
            ):
                raise ValueError(f"机构交割重复或金额异常 {line}")
            confirmed[key] = qty, gross, fee
    for k, r in ledger.items():
        for side, name in enumerate(("buy", "sell")):
            if r[name]:
                payment = confirmed.pop((*k, side), None)
                if not payment or payment[:2] != (r[name], r[name + "_gross"]):
                    raise ValueError(f"逐笔与交割量价不符 {k} {side} {payment}")
                _, gross, fee = payment
                if side == 0:
                    r["cost"] = gross + fee
                else:
                    r["net"] = gross - fee
    if confirmed:
        raise ValueError(f"交割无逐笔 {next(iter(confirmed))}")
    return ledger


def cohort(days, closes):
    """卖出先冲销 T 日之前剩余的新增批次，独立复核 R20 的 FIFO。"""
    if len(days) != len(closes):
        raise ValueError("收盘和交割日历不同")
    older = 0
    for t, (r, n) in enumerate(zip(days[:-1], days[1:], strict=True)):
        older = max(0, older - r["sell"])
        q, cost = r["buy"], r["cost"]
        sold = min(q, max(0, n["sell"] - older))
        basis = (cost * sold + q - 1) // q if q else 0
        proceeds = n["net"] * sold // n["sell"] if sold else 0
        close = closes[t + 1]
        balance = q - sold
        # 同一户同一股，前日做 T 买入已浮亏，次日再次以更低均价买到。
        prev = days[t - 1] if t else None
        cheaper = bool(
            prev
            and prev["T"]
            and r["T"]
            and prev["T_gross"] > closes[t - 1] * prev["T"]
            and r["T_gross"] * prev["T"] < prev["T_gross"] * r["T"]
        )
        adding = (
            cheaper
            and r["T"] > prev["T"]
            and q > r["sell"]
            and prev["buy"] > prev["sell"]
        )
        pure = q > 0 and q == r["T"]
        yield Counter(
            cheaper_rows=int(cheaper),
            cheaper_qty=r["T"] if cheaper else 0,
            add_rows=int(adding),
            add_qty=r["T"] if adding else 0,
            pure_qty=q if pure else 0,
            pure_sold=sold if pure else 0,
            pure_cost=basis if pure else 0,
            pure_net=proceeds if pure else 0,
            eligible=q,
            next_sold=sold,
            next_cost=basis,
            next_net=proceeds,
            open_cost=cost - basis,
            mark=balance * close,
            loss_exposure=balance if balance * close < cost - basis else 0,
            T=r["T"],
            P=r["P"],
            T_gross=r["T_gross"],
            P_gross=r["P_gross"],
            T_mark=r["T"] * close,
            P_mark=r["P"] * close,
        )
        older += q


def drawdown(rows, i):
    """买入日之前三个有成交且连续收跌日的最低价。"""
    prev = rows[i - 3 : i]
    if i >= 3 and all(r["qty"] and r["close"] < r["prev"] for r in prev):
        return min(r["low"] for r in prev)
    return None


def compare(a, b, scope):
    if not a or a.keys() != b.keys():
        raise ValueError("配对缺少同种子同日同股记录")
    if scope not in ("all", "fall", "common"):
        raise ValueError(f"未知连跌样本 {scope}")
    out = []
    for src, other in ((a, b), (b, a)):
        totals = Counter()
        for k, x in src.items():
            if scope == "all" or x["fall"] and (scope == "fall" or other[k]["fall"]):
                totals.update(x)
        out.append(totals)
    return out


def describe(x):
    def bp(profit, cost):
        return 10000 * profit / cost if cost else None

    sold = x["next_net"] - x["next_cost"]
    opened = x["mark"] - x["open_cost"]
    return dict(
        pure_bp=bp(x["pure_net"] - x["pure_cost"], x["pure_cost"]),
        sold_bp=bp(sold, x["next_cost"]),
        open_bp=bp(opened, x["open_cost"]),
        total_bp=bp(sold + opened, x["next_cost"] + x["open_cost"]),
        T_mark_bp=bp(x["T_mark"] - x["T_gross"], x["T_gross"]),
        P_mark_bp=bp(x["P_mark"] - x["P_gross"], x["P_gross"]),
    )


def validate(x, expected):
    for k in ("eligible", "next_sold", "next_cost", "next_net"):
        if x[k] != int(expected[k]):
            raise ValueError(f"R20 逐股核对不符 {k} {x[k]} {expected[k]}")
