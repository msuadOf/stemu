"""核实原价 2001 中 ActiveTrader 已过买入线但仍空仓无计划的两段观察。"""

import csv
import sys
from pathlib import Path

from cycles import net_exit
from roster import write


def reconcile(qty, initial, legs, start, end):
    gross = [0, 0]
    fees = 0
    for day, side, q, value, fee in legs:
        if not start <= day <= end:
            continue
        if (
            side not in (0, 1)
            or q <= 0
            or value <= 0
            or fee < 0
            or (day == end and side == 0)
        ):
            raise ValueError("退出日混入其他回合或交割字段非法")
        gross[side] += value
        fees += fee
        qty += q if not side else -q
    if qty:
        raise ValueError("本段交割未与清仓相符")
    net = net_exit(initial, *gross, fees)
    return dict(
        first_day=start,
        last_day=end,
        initial_cents=initial,
        buy_cents=gross[0],
        sell_cents=gross[1],
        fees_cents=fees,
        net_cents=net,
        cooldown_days=int(net > 0),
    )


def day(t):
    return (t - 1) // 255 + 1


def main(root, opening, events, out):
    with opening.open() as f:
        (row,) = csv.DictReader(f)
    qty = int(row["qty"])
    cost = int(row["invested_cents"]) - int(row["recovered_cents"])
    with events.open() as f:
        episodes = [
            r
            for r in csv.DictReader(f)
            if r["version"] == "base"
            and r["arm"] == "16"
            and r["seed"] == "2001"
            and r["owner"] == "515"
            and r["code"] == "600101"
        ]
    if len(episodes) != 2 or int(episodes[0]["start"]) != qty:
        raise ValueError("核验样本有变")
    legs = []
    waits = []
    with (root / "detail/base/arm-16/2001.log").open() as f:
        for line in f:
            if line.startswith("L,"):
                _, d, o, i, s, q, gross, fee = line.rstrip().split(",")
                if (o, i) == ("515", "3"):
                    legs.append(tuple(map(int, (d, s, q, gross, fee))))
            elif line.startswith("P29,"):
                _, t, i, o, style, score, ready, cutoff, held, direction, *_ = (
                    line.rstrip().split(",")
                )
                if (
                    style == "ActiveTrader"
                    and held == "0"
                    and direction == "none"
                    and 16 <= (int(t) - 1) % 255 + 1 <= 252
                    and int(score) >= int(cutoff)
                ):
                    if (o, i, ready) != ("515", "3", "unused"):
                        raise ValueError(line)
                    waits.append(int(t))
    result = []
    start = 1
    for episode in episodes:
        exit_tick = int(episode["exit_tick"])
        end = day(exit_tick)
        period = reconcile(qty, cost, legs, start, end)
        entry = int(episode["entry_tick"])
        sent = int(episode["first_sent"])
        if not (exit_tick < sent <= entry and day(sent) == day(entry) == end + 1):
            raise ValueError("下一个交易日的买回时序不符")
        inside = [t for t in waits if exit_tick < t < sent]
        if not inside or any(day(t) >= end + period["cooldown_days"] for t in inside):
            raise ValueError("仍有未解释的过线不建仓")
        result.append(
            dict(
                **period,
                exit_tick=exit_tick,
                waits=len(inside),
                first_wait=min(inside),
                last_wait=max(inside),
                sent=sent,
                entry=entry,
            )
        )
        qty = cost = 0
        start = end + 1
    if sum(r["waits"] for r in result) != len(waits):
        raise ValueError("过线不建仓的记录未能全部归因")
    write(out, result)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
