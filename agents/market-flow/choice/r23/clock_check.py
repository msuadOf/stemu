"""对期限为一天的 ActiveTrader 卖单，核对等满一分钟时进度是否已封顶。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from sync import CODES, SEEDS, write


def check(lines, events):
    totals = Counter(sales=0, capped=0, pure=0, all_capped=0)
    sales = {}
    for line in lines:
        if not line.startswith("Y,S,"):
            continue
        _, _, t, stock, owner, buy, style, _, _, _, patience = line.strip().split(",")
        if buy == "1":
            continue
        key = int(t), int(stock), int(owner)
        if buy != "0" or key in sales:
            raise ValueError(f"卖出方向或同拍唯一性异常 {key}")
        intraday = style == "ActiveTrader"
        capped = int(patience) <= 10000
        sales[key] = intraday, capped
        if intraday:
            totals["sales"] += 1
            totals["capped"] += int(capped)
    for keys in events:
        if not keys or not keys <= sales.keys():
            raise ValueError(f"缺少同步卖出户提交记录 {keys}")
        if all(sales[k][0] for k in keys):
            totals["pure"] += 1
            totals["all_capped"] += int(all(sales[k][1] for k in keys))
    return totals


def scan(job):
    root, arm, seed, events = job
    with (root / f"arm-{arm}/{seed}.log").open() as f:
        return arm, check(f, events)


def run(root):
    events = defaultdict(list)
    with (root / "risk-results/events.csv").open() as f:
        for r in csv.DictReader(f):
            a = int(r["arm"])
            if a in (17, 317) and r["side"] == "S" and int(r["chasing"]) >= 2:
                t = (int(r["day"]) - 1) * 255 + int(r["tick"])
                keys = {
                    (t, CODES.index(r["code"]), int(owner))
                    for owner in r["chasing_ids"].split("/")
                }
                if len(keys) != int(r["chasing"]):
                    raise ValueError(f"同步卖出户数不一致 {r}")
                events[a, int(r["seed"])].append(keys)
    jobs = [(root, a, s, events[a, s]) for a in (17, 317) for s in SEEDS]
    results = defaultdict(Counter)
    with ProcessPoolExecutor(24) as pool:
        for a, counts in pool.map(scan, jobs):
            results[a].update(counts)
    with (root / "sync.csv").open() as f:
        pure = Counter()
        for row in csv.DictReader(f):
            if row["side"] == "S" and set(row["group"].split("/")) == {"ActiveTrader"}:
                pure[int(row["arm"])] += int(row["events"])
    with (root / "learning-results/styles.csv").open() as f:
        expected = {
            int(row["arm"]): int(row["submitted"])
            for row in csv.DictReader(f)
            if row["style"] == "ActiveTrader" and row["side"] == "S"
        }
    for a in (17, 317):
        if results[a]["sales"] != expected[a] or results[a]["pure"] != pure[a]:
            raise ValueError(f"同步次数或总卖出提交数核对失败 {a}")
    write(root / "clock.csv", [dict(arm=a, **results[a]) for a in (17, 317)])


if __name__ == "__main__":
    run(Path(sys.argv[1]))
