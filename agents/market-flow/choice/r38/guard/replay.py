"""核对确认样本第 7 日 600101 的连续竞价相邻成交及此前差异。"""

import csv
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


def check_guard(row):
    _, _, _, _, side, *values = row
    old, new, last, bid, ask, risk = map(int, values)
    if side == "Buy" and old >= ask > 0 and new < old:
        anchor = max(bid, last)
        sign = 1
    elif side == "Sell" and 0 < old <= bid and new > old:
        anchor = min(ask or last, last)
        sign = -1
    else:
        raise ValueError(f"未跨价或方向异常 {row}")
    allowance = max(1, anchor // 1000) + max(
        1, anchor * min(5, max(1, risk // 200)) // 10000
    )
    if new != anchor + sign * allowance:
        raise ValueError(f"分价让步额与个人预算不符 {row}")


def activity(trades):
    return (
        len(trades),
        len({r[2] for r in trades}),
        sum(int(r[7]) for r in trades),
        sum(int(r[7]) for r in trades if r[2] == "77"),
        sum(r[8] == r[9] for r in trades),
    )


def worst_drop(trades):
    # O 记录的第 6、7 列分别是买卖腿来源，按主动方向取其中一列。
    drops = []
    for before, after in zip(trades, trades[1:]):
        if int(before[2]) < 136 <= int(after[2]):
            continue
        a, b = int(before[12]), int(after[12])
        if b < a:
            role = {"B": after[5], "S": after[6]}[after[4]]
            drops.append(
                (
                    (b - a) * 100 / a,
                    int(before[2]),
                    int(after[2]),
                    a,
                    b,
                    role,
                    int(after[7]),
                )
            )
    return min(drops, key=lambda x: x[0], default=None)


def divergence(base, candidate, trade=False):
    if len(base) != len(candidate):
        raise ValueError("分钟记录数不同")
    for a, b in zip(base, candidate):
        if a[:4] != b[:4]:
            raise ValueError(f"分钟键错位 {a[:4]} {b[:4]}")
        # 只对照分钟末笔、股数和金额，不把只改挂单的拍计作成交差异。
        different = a[5:8] != b[5:8] if trade else a != b
        if different:
            return int(b[0]), int(b[3]), b[2]
    return None


def selected_events(path):
    # 只筛出个人复核记录与指定股日的连续竞价逐笔，保持引擎输出顺序。
    result = subprocess.run(
        ["rg", "^TG38,|^O,7,[0-9]+,3,[BS],", str(path)],
        text=True,
        capture_output=True,
        check=False,
    )
    # rg 的退出码 1 表示扫描成功且没有命中，其他非零码均须上报。
    if result.returncode != 1:
        result.check_returncode()
    return list(csv.reader(result.stdout.splitlines()))


def read_arm(path):
    with path.with_suffix(".minute").open() as stream:
        reader = csv.reader(stream)
        schema = next(reader)
        rows = list(reader)
    if schema != "day,date,code,tick,prev,last,qty,amount,bid,ask,own,buy,sell".split(
        ","
    ):
        raise ValueError(f"分钟列变化 {path}")
    if len(rows) != 25 * 255 * 5:
        raise ValueError(f"缺少分钟 {path}")
    guard, trades = [], []
    for row in selected_events(path.with_suffix(".log")):
        if row[0] == "TG38":
            check_guard(row)
            guard.append(row)
        else:
            trades.append(row)
    target = [
        r for r in rows if r[0] == "7" and r[2] == "600101" and 15 < int(r[3]) <= 252
    ]
    if sum(int(r[6]) for r in target) != sum(int(r[7]) for r in trades):
        raise ValueError(f"逐笔与分钟股数不符 {path}")
    return rows, guard, trades


def run(root):
    arms = ("combo", "guard_only", "queue_only", "t_cost_guard")
    with ThreadPoolExecutor(len(arms)) as pool:
        cases = list(
            pool.map(read_arm, [root / a / "arm-16" / "536622037" for a in arms])
        )
    base = cases[0][0]
    with Path(__file__).with_name("case-minute.csv").open() as stream:
        expected = list(csv.reader(stream))[1:]
    if expected != [
        r for r in base if r[0] == "7" and r[2] == "600101" and 56 <= int(r[3]) <= 79
    ]:
        raise ValueError("combo 未复现 R37 反例")
    for arm, (rows, guard, trades) in zip(arms, cases):
        if guard and arm in ("combo", "queue_only"):
            raise ValueError(f"未开启复核却记录到 TG38 {arm}")
        print(
            arm, "收紧次数", len(guard), "买方次数", sum(r[4] == "Buy" for r in guard)
        )
        print("首次复核", min(guard, key=lambda r: int(r[1]), default=None))
        print(
            "首次分钟差异",
            divergence(base, rows),
            "首次成交汇总差异",
            divergence(base, rows, True),
        )
        print(
            "连续竞价笔数、分钟数、成交股数、第 77 拍成交股数、同户笔数",
            activity(trades),
        )
        print("日内最大连续竞价相邻下跳", worst_drop(trades))


if __name__ == "__main__":
    run(Path(sys.argv[1]))
