"""种子 2001 的 000812。对照八版 40 日盘口、实际买腿、隔夜批次和风险承担者。"""

import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
R26 = HERE.parents[1] / "r26"
sys.path.insert(0, str(R26))
from concentration import orders  # noqa: E402
from tail.tail import (  # noqa: E402
    MEASURES,
    audit,
    exit_bounds,
    follow,
    long_window,
    read_days,
    write,
)

VERSIONS = (
    "both",
    "baseNew",
    "learn",
    "learnNew",
    "main",
    "mainNew",
    "visible",
    "visibleNew",
)
OWNERS = range(501, 526)
WINDOWS = ((1, 40), (21, 25), (26, 39), (26, 40))


def buyer_mix(qty):
    if 512 not in qty or any(o not in OWNERS or n < 0 for o, n in qty.items()):
        raise ValueError("机构编号或做 T 份额异常")
    total = sum(qty.values())
    high = max(qty.values())
    return dict(
        buyers=sum(n > 0 for n in qty.values()),
        leader="+".join(str(o) for o in sorted(qty) if qty[o] == high)
        if total
        else None,
        top_pct=100 * high / total if total else None,
        share512_pct=100 * qty[512] / total if total else None,
        hhi=sum(n * n for n in qty.values()) / (total * total) if total else None,
    )


def order_flow(r):
    tickets, accepted, filled, active, auction = (
        r[k] for k in ("tickets", "accepted", "filled", "active", "auction")
    )
    if (
        bool(accepted) != bool(tickets)
        or min(tickets, active, auction) < 0
        or not active + auction <= filled <= accepted
    ):
        raise ValueError(f"做 T 受理与成交不符 {r}")
    return dict(
        tickets=tickets,
        accepted=accepted,
        filled=filled,
        active=active,
        passive=filled - active - auction,
        auction=auction,
        avg_size=accepted / tickets if tickets else None,
        fill_pct=100 * filled / accepted if accepted else None,
    )


def validate_orders(ledger, deals, owners):
    for d in range(1, 41):
        for o in owners:
            flow = order_flow(deals.get((d, o), Counter()))
            if flow["filled"] != ledger[d, o, 0]["T"]:
                raise ValueError(f"做 T 实际买入量与逐户交割不符 {d} {o}")


def book_window(rows):
    x = audit.aggregate(rows)
    if not rows or x["days"] != len(rows):
        raise ValueError("盘口统计日历不符")
    longest = absent = streak = no_ticket = 0
    for r in rows:
        streak = streak + 1 if r["touch"] else 0
        no_ticket = no_ticket + 1 if not r["accepted"] else 0
        longest = max(longest, streak)
        absent = max(absent, no_ticket)
    return dict(
        **{k: x[k] for k in MEASURES}, streak=longest, no_bid_ticket_streak=absent
    )


def holding_pnl(start, end, first_close, last_close, cost, net):
    """第 26–40 日该股持仓市值变化加期间净现金流，不假设能按期末收盘成交。"""
    return end * last_close - start * first_close - cost + net


def cuts(chosen, closes):
    # 第 40 日可估值，但不能将该日新增纳入次日退出率。
    rows = [audit.aggregate(x) for x in zip(*chosen, strict=True)]
    bounds = audit.aggregate(exit_bounds(x) for x in chosen)
    r = long_window(rows, closes)
    if not (
        bounds["min_exit"] <= r["sold_final"] <= bounds["max_exit"]
        and bounds["min_next"] <= r["next_sold"] <= bounds["max_next"]
    ):
        raise ValueError("新增退出超出本户实际成交范围")
    total = follow.value(audit.aggregate(rows[25:]), closes[-1])
    buy = total["end_qty"] + total["sold_final"]
    if (
        r["holding25"] + buy - r["all_sales"] != r["holding40"]
        or r["eligible"] != r["T"] + r["P"]
        or r["eligible"] != r["end_qty"] + r["sold_final"]
    ):
        raise ValueError("两窗口持仓或动机未守恒")
    return dict(
        **r,
        **bounds,
        bought_through40=buy,
        pnl_through40=total["lifetime_pnl"],
        open_pnl_through40=total["end_pnl"],
    )


def price_path(origin, closes):
    if not closes or min(origin, *closes) <= 0:
        raise ValueError("初始价或收盘价缺失")
    down = up = streak = longest = 0
    previous = peak = origin
    drawdown = 0
    for price in closes:
        down += price < previous
        up += price > previous
        streak = streak + 1 if price < previous else 0
        longest = max(longest, streak)
        previous = price
        peak = max(peak, price)
        drawdown = max(drawdown, 100 * (peak - price) / peak)
    return dict(
        origin=origin,
        down=down,
        up=up,
        longest_down=longest,
        return_pct=100 * (closes[-1] - origin) / origin,
        drawdown_pct=drawdown,
    )


def other_accounts(lines):
    for line in lines:
        if line.startswith("O,"):
            v = line.split(",")
            if v[3] == "0" and v[4] != "N" and v[5] == "T" and v[8] == v[9]:
                raise ValueError(f"做 T 买入存在同户成交 {line}")
        yield line


def opening(rows):
    first = rows[0]
    if first["holding"] < first["eligible"]:
        raise ValueError("首日卖出超出开局持仓")
    return first["holding"] - first["eligible"] + first["day_sell"]


def crosscheck(reference, records):
    initial = {}
    for line in records:
        tag, owner, idx, qty = line.strip().split(",")
        if tag != "J27":
            raise ValueError(f"开局记录格式错误 {line}")
        if idx == "0":
            o = int(owner)
            if o in initial:
                raise ValueError(f"重复开局记录 {line}")
            initial[o] = int(qty)
    if reference != initial:
        raise ValueError(f"开局记录与首日交割不一致 {initial} {reference}")


def prehistory(chosen):
    # 第 25 日持仓可能已经明显不同，分开看前段和危机五日的实际成交来源。
    days = [audit.aggregate(x) for x in zip(*chosen, strict=True)]
    early = audit.aggregate(days[:20])
    middle = audit.aggregate(days[20:25])
    start = opening(days)
    for r in days[:25]:
        start += r["T"] + r["P"] - r["day_sell"]
        if start != r["holding"]:
            raise ValueError("前 25 日买卖动机与持仓不符")
    return dict(
        early_t=early["T"],
        early_p=early["P"],
        early_sell=early["day_sell"],
        holding20=days[19]["holding"],
        middle_t=middle["T"],
        middle_p=middle["P"],
        middle_sell=middle["day_sell"],
    )


def scan(stem):
    groups, closes = follow.read(stem)
    dates, books, ledger = read_days(stem, 40)
    with stem.with_suffix(".log").open() as f:
        deals = orders(other_accounts(f))
    initial = {o: opening(groups[o]) for o in OWNERS}
    if stem.parent.name.endswith("New"):
        with stem.with_suffix(".log").open() as f:
            crosscheck(initial, (line for line in f if line.startswith("J27,")))
    validate_orders(ledger, deals, OWNERS)
    for o, rows in groups.items():
        rows[-1].update(day_sell=ledger[40, o, 0]["sell"])
    daily = []
    for d, (date, close) in enumerate(zip(dates, closes, strict=True), 1):
        book = books["000812", d]
        day = audit.aggregate(deals[d, o] for o in OWNERS)
        if day["filled"] != book["T_all"]:
            raise ValueError(f"日内买腿不符 {stem} {date}")
        daily.append(
            dict(
                date=date,
                day=d,
                close=close,
                **{k: book[k] for k in MEASURES},
                **order_flow(day),
                **buyer_mix({o: deals[d, o]["filled"] for o in OWNERS}),
                mine_accepted=deals[d, 512]["accepted"],
                mine_filled=deals[d, 512]["filled"],
                mine_held=groups[512][d - 1]["holding"],
            )
        )
    markets = []
    for start, end in WINDOWS:
        qty = {
            o: sum(deals[d, o]["filled"] for d in range(start, end + 1)) for o in OWNERS
        }
        window = daily[start - 1 : end]
        # 排除日期字符串和不可相加的派生比例。
        activity = [
            Counter(
                {
                    k: r[k]
                    for k in [
                        *MEASURES,
                        "tickets",
                        "accepted",
                        "active",
                        "auction",
                        "filled",
                    ]
                }
            )
            for r in window
        ]
        markets.append(
            dict(
                start=start,
                end=end,
                close=closes[end - 1],
                **price_path(
                    closes[start - 2] if start > 1 else 7550, closes[start - 1 : end]
                ),
                **book_window(activity),
                **order_flow(audit.aggregate(activity)),
                **buyer_mix(qty),
            )
        )
    owners = []
    for owner in ("all", *OWNERS):
        selected = OWNERS if owner == "all" else (owner,)
        chosen = [groups[o] for o in selected]
        r = cuts(chosen, closes)
        flow = order_flow(
            audit.aggregate(deals[d, o] for d in range(26, 40) for o in selected)
        )
        cash = audit.aggregate(ledger[d, o, 0] for d in range(26, 41) for o in selected)
        if (
            r["T"] != flow["filled"]
            or r["bought_through40"] != cash["buy"]
            or r["all_sales"] != cash["sell"]
        ):
            raise ValueError(f"成交与交割不符 {stem} {owner}")
        pnl = holding_pnl(
            r["holding25"],
            r["holding40"],
            closes[24],
            closes[39],
            cash["cost"],
            cash["net"],
        )
        owners.append(
            dict(
                owner=owner,
                opening=sum(initial[o] for o in selected),
                **prehistory(chosen),
                **r,
                **flow,
                position_pnl=pnl,
            )
        )
    return dates, owners, markets, daily


def run(root, out):
    if out.exists():
        raise FileExistsError(out)
    print(f"种子 2001 高价 40 日核对，{len(VERSIONS)} 路", flush=True)
    tables = {"owners": [], "markets": [], "days": []}
    calendar = opening_by_owner = None
    with ProcessPoolExecutor(len(VERSIONS)) as pool:
        runs = pool.map(scan, [root / name / "2001" for name in VERSIONS])
        for name, (dates, *result) in zip(VERSIONS, runs, strict=True):
            if calendar is not None and dates != calendar:
                raise ValueError(f"日期错位 {name}")
            calendar = dates
            initial = {r["owner"]: r["opening"] for r in result[0]}
            if opening_by_owner is not None and opening_by_owner != initial:
                raise ValueError(f"不同版本开局持仓未对齐 {name}")
            opening_by_owner = initial
            for table, rows in zip(tables.values(), result, strict=True):
                table.extend(dict(version=name, **r) for r in rows)
    out.mkdir()
    for table, rows in tables.items():
        write(out / f"{table}.csv", rows)
        print(f"{table} 核验 {len(rows)} 行")


if __name__ == "__main__":
    run(Path(sys.argv[1]), Path(sys.argv[2]))
