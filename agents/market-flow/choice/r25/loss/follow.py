"""R25 对 200 元组、种子 2001 的 000812 延长至 40 日，核实恢复后的持仓风险。"""

import csv
import sys
from collections import Counter, deque
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from audit import aggregate, summarize, write
from exposure import accounts, cohort

VERSIONS = ("uniform", "decay", "pace", "both")


def lifetime(days, first):
    """first 为第一日收盘持仓。按新增隔夜批次先入先出，核对每次实际卖出。"""
    holding = first - days[0]["buy"] + days[0]["sell"]
    queue = deque()
    rows = []
    for i, r in enumerate(days):
        remaining = r["sell"]
        if remaining > holding:
            raise ValueError(f"卖出超过隔夜持仓 第 {i + 1} 日")
        holding += r["buy"] - remaining
        while queue and remaining:
            lot = queue[0]
            qty, cost = lot["end_qty"], lot["end_cost"]
            hit = min(remaining, qty)
            basis = (hit * cost + qty - 1) // qty
            lot.update(
                sold_basis=basis, sold_final=hit, net_final=r["net"] * hit // r["sell"]
            )
            lot["end_qty"] -= hit
            lot["end_cost"] -= basis
            remaining -= hit
            if hit == qty:
                queue.popleft()
        row = Counter(holding=holding, end_qty=r["buy"], end_cost=r["cost"])
        rows.append(row)
        if r["buy"]:
            queue.append(row)
    for i, (r, lot) in enumerate(zip(days, rows, strict=True)):
        if (
            lot["sold_final"] + lot["end_qty"] != r["buy"]
            or lot["sold_basis"] + lot["end_cost"] != r["cost"]
        ):
            raise ValueError(f"批次成本或数量不守恒 第 {i + 1} 日")
    return rows


def value(x, close):
    pnl = x["end_qty"] * close - x["end_cost"]
    total = pnl + x["net_final"] - x["sold_basis"]
    basis = x["sold_basis"] + x["end_cost"]
    return dict(
        **{
            k: x[k]
            for k in ("sold_final", "sold_basis", "net_final", "end_qty", "end_cost")
        },
        end_pnl=pnl,
        lifetime_pnl=total,
        lifetime_bp=10000 * total / basis if basis else None,
    )


def read(stem):
    with stem.with_suffix(".csv").open() as f:
        bars = [x for x in csv.DictReader(f) if x["code"] == "000812"]
    if (
        len(bars) != 40
        or sorted(set(r["date"] for r in bars)) != [r["date"] for r in bars]
        or int(bars[0]["prev"]) != 7550
        or any(x["seed"] != "2001" for x in bars)
    ):
        raise ValueError(f"缺少日期或版本错误 {stem}")
    closes = [int(r["close"]) for r in bars]
    with stem.with_suffix(".log").open() as f:
        ledger = accounts(f, 40)
    roster = {}
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith("I,1,000812,0,Inst,"):
                fields = line.split(",")
                owner = int(fields[5])
                if owner in roster:
                    raise ValueError(f"重复名册 {stem} {owner}")
                roster[owner] = int(fields[8])
    if roster.keys() != set(range(501, 526)):
        raise ValueError(f"首日名册不齐 {stem}")
    out = {}
    for owner, first in roster.items():
        days = [ledger.get((d, owner, 0), Counter()) for d in range(1, 41)]
        lots = lifetime(days, first)
        for r, x, y in zip(lots[:-1], cohort(days, closes), days[:-1], strict=True):
            if (
                r["sold_final"] < x["next_sold"]
                or r["end_qty"] > x["eligible"] - x["next_sold"]
            ):
                raise ValueError(f"期末退出核验不符 {stem} {owner}")
            r.update(x)
            r.update(day_sell=y["sell"])
        out[owner] = lots
    return out, closes


def analyze(root, out):
    if out.exists():
        raise ValueError(f"拒绝覆盖 {out}")
    summary, trace = [], []
    with ProcessPoolExecutor(4) as pool:
        paths = [root / "long" / v / "2001" for v in VERSIONS]
        for v, (rows, closes) in zip(VERSIONS, pool.map(read, paths), strict=True):
            for owner in ("all", *rows):
                subset = rows.values() if owner == "all" else [rows[owner]]
                daily = [aggregate(parts) for parts in zip(*subset, strict=True)]
                x = aggregate(daily[25:39])
                key = dict(version=v, code="000812", seed=2001, owner=owner)
                stats = summarize(x)
                summary.append(
                    dict(
                        **key,
                        start=26,
                        end=39,
                        holding25=daily[24]["holding"],
                        holding40=daily[39]["holding"],
                        close40=closes[-1],
                        **{
                            k: stats[k]
                            for k in "eligible T P next_sold sold_pct next_cost next_net sold_bp open_cost mark open_bp total_bp".split()
                        },
                        **value(x, closes[-1]),
                    )
                )
                if owner in ("all", 512):
                    for day in range(26, 40):
                        b = daily[day - 1]
                        trace.append(
                            dict(
                                **key,
                                day=day,
                                close=closes[day - 1],
                                next_close=closes[day],
                                **{
                                    k: b[k]
                                    for k in "holding day_sell eligible T P next_sold next_cost next_net open_cost mark".split()
                                },
                                **value(b, closes[-1]),
                            )
                        )
    out.mkdir()
    write(out / "long.csv", summary)
    write(out / "long_days.csv", trace)


if __name__ == "__main__":
    root = Path(sys.argv[1])
    print("40 日单种子延长，4 路", flush=True)
    analyze(root, root / "loss-long")
