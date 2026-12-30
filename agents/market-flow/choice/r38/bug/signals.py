"""从 R37 wait_budget 日表重算可识别的开盘信号，与前一有量日实际边界对照。"""
import csv
import sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path


def assess(rows):
    active = []
    for day, row in enumerate(rows, 1):
        if len(active) >= 2:
            prev, last = active[-2:]
            close = last["close"]
            ret = (close - prev["close"]) / prev["close"]
            down = ret <= -0.095 or (close == last["low"] and ret <= -0.07)
            yield day, down, close == last["lower"], ret >= 0.095, close == last["upper"]
        if row["qty"] > 0:
            active.append(row)


def opening(stream):
    gaps = {}
    for row in csv.DictReader(stream):
        if row["tick"] != "10":
            continue
        key = int(row["day"]), row["code"]
        if key in gaps or int(row["qty"]) < 0 or int(row["prev"]) <= 0:
            raise ValueError(f"开盘记录异常 {row}")
        if int(row["qty"]) and int(row["last"]) <= 0:
            raise ValueError(f"开盘成交价异常 {row}")
        gaps[key] = int(row["last"]) - int(row["prev"]) if int(row["qty"]) else None
    return gaps


def summarize(task):
    batch, arm, path = task
    stocks = defaultdict(list)
    with path.open() as stream:
        for row in csv.DictReader(stream):
            if row["seed"] != path.stem:
                raise ValueError(f"{path} 的种子不一致")
            stocks[row["code"]].append(row)
    if len(stocks) != 5:
        raise ValueError(f"{path} 应有五只股票")
    with path.with_suffix(".minute").open() as stream:
        gaps = opening(stream)
    if set(gaps) != {(day, code) for day in range(1, 26) for code in stocks}:
        raise ValueError(f"{path} 开盘记录与股票日不符")
    result = []
    for code, rows in sorted(stocks.items()):
        dates = [row["date"] for row in rows]
        if len(dates) != 25 or dates != sorted(set(dates)):
            raise ValueError(f"{path} {code} 应有 25 个递增的交易日")
        bars = [{k: int(row[k]) for k in ("close", "low", "lower", "upper", "qty")} for row in rows]
        days = list(assess(bars))
        # 三列依次计信号、实际收板和两者交集，便于发现漏报。
        counts = [n for i in (1, 3) for n in
                  (sum(d[i] for d in days), sum(d[i + 1] for d in days),
                   sum(d[i] and d[i + 1] for d in days))]
        fills = [gaps[d[0], code] for d in days if d[1] and gaps[d[0], code] is not None]
        result.append((batch, arm, path.stem, code, len(days), *counts,
                       len(fills), sum(g < 0 for g in fills), sum(fills),
                       " ".join(str(d[0]) for d in days if d[1])))
    return result


if __name__ == "__main__":
    root = Path(sys.argv[1])
    tasks = []
    for batch, base in (("main", root), ("confirm", root / "confirm")):
        for arm in (16, 316):
            paths = sorted((base / "wait_budget" / f"arm-{arm}").glob("*.csv"))
            if len(paths) != 7:
                raise ValueError(f"{base} 价档 {arm} 应有七局")
            tasks.extend((batch, arm, path) for path in paths)
    with ProcessPoolExecutor(max_workers=8) as pool:
        tables = list(pool.map(summarize, tasks))
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow("batch arm seed code known down lower both_down up upper both_up down_opened down_gap_negative down_gap_cents down_days".split())
    for table in tables:
        writer.writerows(table)
