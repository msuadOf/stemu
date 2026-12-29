"""R20 沿用 R18，使用分时、日线及机构交割核算。沿用 R14 的占款与 R15、R16 的分时定义。"""

import argparse
import csv
import sys
from collections import Counter, defaultdict, deque
from concurrent.futures import ProcessPoolExecutor
from math import fsum
from pathlib import Path
from statistics import mean, pstdev

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from r17.shape import measure, quantile, write  # noqa: E402

SEEDS = (7, 13, 42, 89, 503, 607, 709, *range(2001, 2021))
ARMS = (16, 17, 316, 317)
CODES = ("000812", "002156", "300260", "600101", "600610")
FIELDS = "prev float high low upper lower upper_qty lower_qty close qty".split()
HEADER = "day,date,code,tick,prev,last,qty,amount,bid,ask,own,buy,sell".split(",")
LEDGER = "peak available buy cost eligible released basis end reserve next_sold next_cost next_net".split()
DRIFT = "flow_buy drift_up flow_sell drift_down".split()
CALM = "calm calm_buy calm_sell calm_up calm_down".split() + DRIFT


def ratio(n, d):
    return n / d if d else None


def cv(counts):
    return ratio(pstdev(counts), mean(counts)) if len(counts) > 1 else None


def book(fills, inventory, days):
    """按机构、证券、交易日分批。先冲销旧批，余下卖出归于原始底仓。"""
    records = {i: Counter() for i in range(len(CODES))}
    flows = defaultdict(lambda: defaultdict(Counter))
    empty = Counter()
    for (owner, i), holding in inventory.items():
        row = records[i]
        lots = deque()
        outstanding = 0
        for day in range(1, days + 1):
            r = fills.get((day, owner, i), empty)
            buy, cost, sell = r["buy"], r["cost"], r["sell"]
            if sell > holding:
                raise ValueError(f"卖出超过隔夜仓位 {day} {owner} {i}")
            holding += buy - sell
            row["available"] += outstanding
            for group in ("all", i):
                flows[group][day][owner] += cost - r["proceeds"]
            while lots and sell:
                date, qty, amount = lots.popleft()
                hit = min(qty, sell)
                # 部分冲销成本按 R14 向上取整到分，次日归因收入按当天户股卖出均值向下取整。
                basis = (amount * hit + qty - 1) // qty
                row.update(released=hit, basis=basis)
                if date == day - 1:
                    row.update(
                        next_sold=hit,
                        next_cost=basis,
                        next_net=r["proceeds"] * hit // r["sell"],
                    )
                if qty > hit:
                    lots.appendleft((date, qty - hit, amount - basis))
                sell -= hit
                outstanding -= hit
            if buy:
                lots.append((day, buy, cost))
                row.update(buy=buy, cost=cost, eligible=buy if day < days else 0)
                outstanding += buy
        row.update(end=outstanding, reserve=sum(cost for _, _, cost in lots))
    records["all"] = Counter()
    for i in range(len(CODES)):
        r = records[i]
        if (
            r["released"] + r["end"] != r["buy"]
            or r["basis"] + r["reserve"] != r["cost"]
        ):
            raise ValueError(f"机构新增库存或成本不守恒 {i}")
        records["all"].update(r)
    for i, r in records.items():
        net = Counter()
        for d in range(1, days + 1):
            net.update(flows[i][d])
            r["peak"] = max(r["peak"], sum(x for x in net.values() if x > 0))
    return records


def efficiency(r, two, bp, days):
    profit = r["next_net"] - r["next_cost"]
    return dict(
        wan_min=ratio(r["peak"], 1_000_000 * two),
        yuan_bp=ratio(r["peak"], 100 * bp),
        turns=ratio((days - 1) * r["released"], r["available"]),
        unsold_pct=ratio(100 * r["end"], r["buy"]),
        next_pct=ratio(100 * r["next_sold"], r["eligible"]),
        next_profit=profit,
        next_return_bp=ratio(10000 * profit, r["next_cost"]),
    )


def read_ledger(lines, bars, days):
    fills = defaultdict(Counter)
    inventory, capital = {}, {}
    seen = set()
    closes = {}
    totals = Counter()
    for line in lines:
        if line.startswith(b"I,"):
            _, d, code, i, kind, owner, p, size, qty, cash, _, _ = (
                line.decode().strip().split(",")
            )
            owner, i, qty, cash = map(int, (owner, i, qty, cash))
            if not (
                d == "1"
                and kind == "Inst"
                and 501 <= owner <= 525
                and 0 <= i < 5
                and CODES[i] == code
                and min(qty, cash) >= 0
                and (owner, i) not in inventory
                and int(p) == bars[1, i]["prev"]
                and int(size) == bars[1, i]["float"]
                and capital.setdefault(owner, cash) == cash
            ):
                raise ValueError(f"机构首日名册异常 {owner} {i}")
            inventory[owner, i] = qty
        elif line.startswith(b"A,"):
            _, date, code, _, two, _, buy, sell = line.decode().strip().split(",")
            if (date, code) in closes:
                raise ValueError(f"重复收盘记录 {date} {code}")
            closes[date, code] = int(two), int(buy), int(sell)
        elif line.startswith(b"L,"):
            d, owner, i, side, qty, gross, fee = map(int, line[2:].split(b","))
            key = d, owner, i, side
            if key in seen:
                raise ValueError(f"重复的机构交割 {key}")
            seen.add(key)
            totals[d, i, side] += qty
            bar = bars[d, i]
            if not (
                1 <= d <= days
                and 501 <= owner <= 525
                and 0 <= i < 5
                and side in (0, 1)
                and qty > 0
                and fee >= 0
                and bar["low"] * qty <= gross <= bar["high"] * qty
                and totals[d, i, side] <= bar["qty"]
            ):
                raise ValueError(f"机构交割与日线不符 {key}")
            if side == 0:
                fills[d, owner, i].update(buy=qty, cost=gross + fee)
            else:
                fills[d, owner, i].update(sell=qty, proceeds=gross - fee)
    if len(inventory) != 125:
        raise ValueError(f"缺少首日机构名册，仅 {len(inventory)} 行")
    for (day, stock), bar in bars.items():
        bar.update(inst_buy=totals[day, stock, 0], inst_sell=totals[day, stock, 1])
        key = bar["date"], bar["code"]
        if key in closes and closes[key] != (bar["two"], bar["buy"], bar["sell"]):
            raise ValueError(f"成交方向与分时不符 {key}")
    if closes.keys() != {(r["date"], r["code"]) for r in bars.values()}:
        raise ValueError("缺少收盘记录或日期、股票不符")
    # I 在第一日交易结束时采样。用实际交割倒推开局资产，对同一价格、同一种子的实验臂核对。
    for (d, owner, i), r in fills.items():
        if d == 1:
            inventory[owner, i] += r["sell"] - r["buy"]
            capital[owner] += r["cost"] - r["proceeds"]
    if min(*inventory.values(), *capital.values()) < 0:
        raise ValueError("开局机构资产为负")
    return book(fills, inventory, days), (inventory, capital)


def drift(rows, start):
    """半日内按不重叠的 15 分钟观察，要求三个五分钟子段均同向净主动。"""
    count = [0, 0, 0, 0]
    last = start
    for lo, hi in ((15, 135), (135, 252)):
        for t in range(lo, hi - 14, 15):
            net, changes = [], []
            for j in range(t, t + 15, 5):
                block = rows[j : j + 5]
                net.append(sum(r[7] - r[8] for r in block))
                end = next((r[1] for r in reversed(block) if r[1] is not None), last)
                changes.append(end - last)
                last = end
            for column, sign in ((0, 1), (2, -1)):
                if all(n * sign > 0 for n in net):
                    count[column] += 1
                    count[column + 1] += int(
                        all(delta * sign >= 0 for delta in changes)
                        and sum(delta != 0 for delta in changes) >= 2
                    )
    return tuple(count)


def opening(rows, prev, stats):
    """平开只用集合真实成交，比较截至连续竞价结束的方向。"""
    result = dict.fromkeys(CALM, 0)
    start = rows[9][1]
    if start is not None and abs(start - prev) * 10000 <= 10 * prev:
        result["calm"] = 1
        result.update(zip(DRIFT, drift(rows, start), strict=True))
        last = next((r[1] for r in reversed(rows[15:252]) if r[1] is not None), start)
        if stats["buy"] > stats["sell"]:
            result.update(calm_buy=1, calm_up=int(last > start))
        elif stats["buy"] < stats["sell"]:
            result.update(calm_sell=1, calm_down=int(last < start))
    return result


def read(job):
    root, arm, seed, days = job
    stem = root / f"arm-{arm}" / str(seed)
    daily = {}
    with stem.with_suffix(".csv").open() as data:
        for r in csv.DictReader(data):
            key = r["date"], r["code"]
            if int(r["seed"]) != seed or key in daily:
                raise ValueError(f"种子不符或日线重复 {stem} {key}")
            daily[key] = {name: int(r[name]) for name in FIELDS}
    dates = sorted({d for d, _ in daily})
    if len(dates) != days or set(daily) != {(d, c) for d in dates for c in CODES}:
        raise ValueError(f"日期或股票缺失 {stem}")
    bars = {
        (d, i): daily[date, c]
        for d, date in enumerate(dates, 1)
        for i, c in enumerate(CODES)
    }
    ticks = defaultdict(list)
    with stem.with_suffix(".minute").open() as data:
        reader = csv.reader(data)
        if next(reader) != HEADER:
            raise ValueError(f"分时表头不符 {stem}")
        for d, date, c, t, prev, last, q, m, bid, ask, own, buy, sell in reader:
            if (
                not 1 <= int(d) <= days
                or date != dates[int(d) - 1]
                or int(prev) != daily[date, c]["prev"]
            ):
                raise ValueError(f"分时交易日或前收错位 {stem} {date} {c}")
            ticks[int(d), CODES.index(c)].append(
                (
                    int(t),
                    int(last) if last else None,
                    int(q),
                    int(m),
                    int(bid) if bid else None,
                    int(ask) if ask else None,
                    int(own),
                    int(buy),
                    int(sell),
                )
            )
    for (d, i), bar in bars.items():
        rows = ticks[d, i]
        stats = measure(rows)
        prev = bar["prev"]
        lo, hi = bar["low"], bar["high"]
        if not (
            prev > 0
            and bar["float"] > 0
            and bar["qty"] == stats["qty"]
            and 0 < bar["lower"] <= lo <= bar["close"] <= hi <= bar["upper"]
            and (stats["close"] if stats["qty"] else prev) == bar["close"]
            and (
                d == 1
                or (
                    prev == bars[d - 1, i]["close"]
                    and bar["float"] == bars[d - 1, i]["float"]
                )
            )
            and min(bar["upper_qty"], bar["lower_qty"]) >= 0
            and bar["upper_qty"] + bar["lower_qty"] <= bar["qty"]
            and bool(bar["upper_qty"]) == (hi == bar["upper"] and bar["qty"] > 0)
            and bool(bar["lower_qty"]) == (lo == bar["lower"] and bar["qty"] > 0)
            and all(
                (p is None or lo <= p <= hi) and lo * q <= m <= hi * q
                for _, p, q, m, *_ in rows
            )
        ):
            raise ValueError(f"日线、分钟、金额或触板字段不符 {stem} {d} {i}")
        bar.update(opening(rows, prev, stats))
        bar.update(
            {
                k: stats[k]
                for k in (
                    "zero",
                    "two",
                    "buy",
                    "sell",
                    "cross",
                    "flat",
                    "silent",
                    "visible",
                    "own",
                    "peak_pct",
                )
            }
        )
        bar.update(date=dates[d - 1], code=CODES[i], day=d, seed=seed)
    with stem.with_suffix(".log").open("rb") as log:
        ledgers, assets = read_ledger(log, bars, days)
    return arm, seed, list(bars.values()), ledgers, assets


def summary(rows, ledger, days):
    two = Counter()
    for r in rows:
        two[r["code"]] += r["two"]
    volume = fsum(10000 * r["qty"] / r["float"] for r in rows)
    visible = [r["cross"] for r in rows if r["visible"]]
    peak = [r["peak_pct"] for r in rows if r["peak_pct"] is not None]
    totals = {
        k: sum(r[k] for r in rows)
        for k in ["zero", "two", "qty", "own", "cross", *CALM]
    }
    return dict(
        days=len(rows),
        zero_pct=100 * totals["zero"] / (237 * len(rows)),
        **totals,
        cv=cv(list(two.values())),
        no_trade=sum(r["qty"] == 0 for r in rows),
        flat60=sum(r["flat"] >= 60 for r in rows),
        silent60=sum(r["silent"] >= 60 for r in rows),
        cross_p50=quantile(visible, 50),
        no_cross=visible.count(0),
        peak_pct_p50=quantile(peak, 50),
        upper=sum(r["upper_qty"] > 0 for r in rows),
        lower=sum(r["lower_qty"] > 0 for r in rows),
        bp=volume,
        **{k: ledger[k] for k in LEDGER},
        **efficiency(ledger, totals["two"], volume, days),
    )


def comparison(group, left, right, code, fields):
    a, b = (
        {r["seed"]: r for r in group if r["arm"] == arm and r["code"] == code}
        for arm in (left, right)
    )
    if not a or a.keys() != b.keys():
        raise ValueError("种子配对不完整")
    out = dict(left=left, right=right, code=code, seeds=len(a))
    for k in fields:
        changes = [
            b[s][k] - a[s][k] for s in a if a[s][k] is not None and b[s][k] is not None
        ]
        out[k + "_less"] = sum(x < 0 for x in changes)
        out[k + "_same"] = changes.count(0)
        out[k + "_more"] = sum(x > 0 for x in changes)
        out[k + "_missing"] = len(a) - len(changes)
    return out


def day_stats(rows):
    """同一组内逐种子逐股重置连跌。振幅按当日成交高低差相对昨收计算。"""
    streak = Counter()
    longest = 0
    for r in rows:
        key = r["seed"], r["code"]
        streak[key] = streak[key] + 1 if r["qty"] and r["close"] < r["prev"] else 0
        longest = max(longest, streak[key])
    return dict(
        up=sum(r["qty"] > 0 and r["close"] > r["prev"] for r in rows),
        down=sum(r["qty"] > 0 and r["close"] < r["prev"] for r in rows),
        longest_down=longest,
        inst_sell=sum(r["inst_sell"] for r in rows),
        active_buy=sum(r["buy"] for r in rows),
        active_sell=sum(r["sell"] for r in rows),
        amplitude_p50_bp=quantile(
            [10000 * (r["high"] - r["low"]) / r["prev"] for r in rows if r["qty"]], 50
        ),
    )


def after_falls(rows):
    """同股连续至少三个有成交收跌日后的下一个交易日，每个日期最多一次。"""
    streak = Counter()
    events = {}
    for r in rows:
        code = r["code"]
        if streak[code] >= 3:
            events[code, r["date"]] = r
        streak[code] = streak[code] + 1 if r["qty"] and r["close"] < r["prev"] else 0
    return events


def support(block):
    """全日机构交割与连续期异户主动腿独立统计。无成交日保留在反弹率分母。"""
    n = len(block)
    up = sum(r["qty"] > 0 and r["close"] > r["prev"] for r in block)
    ib = sum(r["inst_buy"] for r in block)
    sell = sum(r["inst_sell"] for r in block)
    net_buy = sum(r["inst_buy"] > r["inst_sell"] for r in block)
    return dict(
        events=n,
        up=up,
        up_pct=ratio(100 * up, n),
        down=sum(r["qty"] > 0 and r["close"] < r["prev"] for r in block),
        no_trade=sum(r["qty"] == 0 for r in block),
        inst_buy=ib,
        inst_sell=sell,
        net=ib - sell,
        inst_buy_mean=ratio(ib, n),
        inst_sell_mean=ratio(sell, n),
        net_mean=ratio(ib - sell, n),
        net_buy_pct=ratio(100 * net_buy, n),
        active_buy=sum(r["buy"] for r in block),
        active_sell=sum(r["sell"] for r in block),
    )


def support_pairs(old, new, code, scope):
    common = old.keys() & new.keys()
    return [
        support(
            [
                row
                for k, row in group.items()
                if (code == "all" or row["code"] == code)
                and (scope == "own" or k in common)
            ]
        )
        for group in (old, new)
    ]


def write_support(events, arms, seeds, out):
    tables, pairs = [], []
    fields = "events up_pct inst_buy_mean inst_sell_mean net_mean net_buy_pct".split()
    for left, right in ((16, 17), (316, 317)):
        if left not in arms or right not in arms:
            continue
        for scope in ("own", "common"):
            by_seed = []
            for seed in (*seeds, "all"):
                groups = [
                    {
                        (s, *key): row
                        for s in (seeds if seed == "all" else [seed])
                        for key, row in events[arm, s].items()
                    }
                    for arm in (left, right)
                ]
                for code in ("all", *CODES):
                    for arm, result in zip(
                        (left, right), support_pairs(*groups, code, scope), strict=True
                    ):
                        record = dict(
                            arm=arm, scope=scope, seed=seed, code=code, **result
                        )
                        tables.append(record)
                        if seed != "all":
                            by_seed.append(record)
            for code in ("all", *CODES):
                pairs.append(
                    dict(scope=scope, **comparison(by_seed, left, right, code, fields))
                )
    if tables:
        write(out / "support.csv", tables)
        write(out / "support_pairs.csv", pairs)


def run(root, arms, seeds, days, out):
    jobs = [(root, arm, seed, days) for arm in arms for seed in seeds]
    workers = min(24, len(jobs))
    print(f"量化复核 {len(jobs)} 局，{workers} 路，每局 {days} 日", flush=True)
    initial = {}
    events = {}
    by_seed, tables, pairs = [], [], []
    daily, costs = defaultdict(list), defaultdict(Counter)
    with ProcessPoolExecutor(workers) as pool:
        for arm, seed, rows, ledgers, assets in pool.map(read, jobs):
            events[arm, seed] = after_falls(rows)
            keys = tuple(
                (r["date"], r["code"], r["float"], r["prev"] if r["day"] == 1 else None)
                for r in rows
            )
            pair = seed, arm // 100
            if initial.setdefault(pair, (assets, keys)) != (assets, keys):
                raise ValueError(f"机构开局、日历或流通股数不匹配 {arm} {seed}")
            expected = 755 if arm < 100 else 20000
            if rows[CODES.index("600610")]["prev"] != expected:
                raise ValueError(f"初价与组号不符 {arm} {seed}")
            for i, c in [("all", "all"), *enumerate(CODES)]:
                block = rows if c == "all" else [r for r in rows if r["code"] == c]
                daily[arm, c].extend(block)
                costs[arm, c].update(ledgers[i])
                by_seed.append(
                    dict(
                        arm=arm,
                        seed=seed,
                        code=c,
                        **summary(block, ledgers[i], days),
                        **day_stats(block),
                    )
                )
    for (arm, c), block in daily.items():
        tables.append(
            dict(
                arm=arm,
                code=c,
                **summary(block, costs[arm, c], days),
                **day_stats(block),
            )
        )
    for left, right in ((16, 17), (316, 317)):
        if left not in arms or right not in arms:
            continue
        for c in ("all", *CODES):
            pairs.append(
                comparison(
                    by_seed,
                    left,
                    right,
                    c,
                    "two zero cv upper lower peak buy wan_min yuan_bp turns next_pct next_profit next_return_bp unsold_pct cross flat60 silent60 no_trade up down longest_down inst_sell active_buy active_sell amplitude_p50_bp".split(),
                )
            )
    out.mkdir(parents=True, exist_ok=True)
    write_support(events, arms, seeds, out)
    write(out / "metrics.csv", tables)
    write(out / "metrics_seeds.csv", by_seed)
    if pairs:
        write(out / "metrics_pairs.csv", pairs)
    for r in tables:
        if r["code"] in ("all", "600610"):
            print(
                " ".join(
                    f"{k}={round(r[k], 4) if isinstance(r[k], float) else r[k]}"
                    for k in "arm code two zero_pct cv upper lower wan_min yuan_bp next_pct next_return_bp flat60 cross".split()
                )
            )


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("root", type=Path)
    cli.add_argument("--arms", type=int, nargs="+", default=ARMS)
    cli.add_argument("--seeds", type=int, nargs="+", default=SEEDS)
    cli.add_argument("--days", type=int, default=25)
    cli.add_argument(
        "--out", type=Path, help="默认写到实验目录的 metrics-results 子目录"
    )
    args = cli.parse_args()
    if (
        len(set(args.arms)) != len(args.arms)
        or len(set(args.seeds)) != len(args.seeds)
        or args.days < 1
    ):
        cli.error("组别或种子重复，或交易日数不足")
    run(
        args.root,
        args.arms,
        args.seeds,
        args.days,
        args.out or args.root / "metrics-results",
    )
