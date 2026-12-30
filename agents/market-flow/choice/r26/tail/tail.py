"""退出学习的盘口与库存复核。仅读取模拟成交及交割，指标不参与决策。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r25/loss"))
import audit  # noqa: E402
import follow  # noqa: E402
from exposure import accounts, validate  # noqa: E402
from r20.metrics.metrics import CODES, SEEDS, HEADER, write  # noqa: E402

VERSIONS = ("both", "learn")
MEASURES = "days two zero no_trade touch qty bid60 frozen60 missing_bid ask_only both_missing starts15 rebid15 traded15 stalled15 T_all".split()


def book(rows):
    """按连续拍末记录，午休前后分别计算连续缺档。"""
    if len(rows) != 237:
        raise ValueError("缺少连续竞价截面")
    absent = quiet = 0
    r = Counter(days=1)
    for expected, (tick, bid, ask, qty, buy, sell) in enumerate(rows, 16):
        if (
            tick != expected
            or min(qty, buy, sell) < 0
            or buy + sell > qty
            or any(p is not None and p <= 0 for p in (bid, ask))
            or (bid is not None and ask is not None and bid >= ask)
        ):
            raise ValueError(f"分时数据异常 {tick} {bid} {ask} {qty}")
        if tick == 136:
            absent = quiet = 0
        r["two"] += bool(buy and sell)
        r["zero"] += not qty
        absent = absent + 1 if bid is None else 0
        quiet = quiet + 1 if bid is None and not qty else 0
        if absent >= 60:
            r["bid60"] = 1
        if quiet >= 60:
            r["frozen60"] = 1
        if bid is None:
            r["missing_bid"] += 1
            r["both_missing" if ask is None else "ask_only"] += 1
    # 缺买盘的第一拍有卖一，随后同一半日内还有完整 15 拍。观察窗不重叠。
    for half in (rows[:120], rows[120:]):
        after = 0
        for i in range(len(half) - 15):
            if i < after or half[i][1] is not None or half[i][2] is None:
                continue
            if i and half[i - 1][1] is None:
                continue
            after = i + 16
            future = half[i + 1 : after]
            bid_back = any(t[1] is not None for t in future)
            traded = any(t[3] for t in future)
            r["starts15"] += 1
            r["rebid15"] += bid_back
            r["traded15"] += traded
            r["stalled15"] += not bid_back and not traded
    return r


def thin(data, field="bid60"):
    return {(c, d) for c, d in data if d > 1 and data[c, d - 1][field]}


def combine(a, b, scope):
    if not a or a.keys() != b.keys():
        raise ValueError("日期或证券不全")
    if scope == "all":
        keys = a.keys()
    elif scope in ("gap", "thin"):
        field = "missing_bid" if scope == "gap" else "bid60"
        keys = thin(a, field) & thin(b, field)
    elif scope == "fall":
        keys = [k for k in a if a[k]["fall"] and b[k]["fall"]]
    else:
        raise ValueError(f"未知窗口 {scope}")
    return [audit.aggregate(r[k] for k in keys) for r in (a, b)]


def difference(a, b):
    if not a or a.keys() != b.keys():
        raise ValueError("比较缺少股票日")
    changes = {}
    for key in ("touch", "bid60", "frozen60", "no_trade"):
        changes["new_" + key] = sum(bool(b[k][key]) and not a[k][key] for k in a)
        changes["lost_" + key] = sum(bool(a[k][key]) and not b[k][key] for k in a)
    return changes


def link(rows, cohorts, dates):
    expected = {(c, dates[d - 1]) for c, d in rows if d < len(dates)}
    if expected != cohorts.keys():
        raise ValueError("次日可观察的日历不一致")
    for (c, d), r in rows.items():
        if d < len(dates):
            cohort = cohorts[c, dates[d - 1]].copy()
            if r["no_trade"] != cohort["no_trade"] or r["touch"] != cohort["lower"]:
                raise ValueError(f"成交日与次日分批的日线不一致 {c} {d}")
            # 当日零成交已由日线统计。次日分批覆盖前 24 日，不应重复累计。
            del cohort["no_trade"]
            r.update(cohort)
            if r["T"] != r["T_all"]:
                raise ValueError(f"机构买入成交量与次日分批不一致 {c} {d}")


def totals(x):
    if not x["next_sold"] <= x["max_next"] <= x["eligible"]:
        raise ValueError("次日退出超出可归属股数")
    return {
        **{k: x[k] for k in MEASURES},
        "max_next": x["max_next"],
        **audit.summarize(x),
    }


def overnight_ceiling(ledger, day, stock):
    return sum(
        min(ledger[day, owner, stock]["buy"], ledger[day + 1, owner, stock]["sell"])
        for owner in range(501, 526)
    )


def read_days(stem, days):
    daily = {}
    with stem.with_suffix(".csv").open() as f:
        for r in csv.DictReader(f):
            key = r["code"], r["date"]
            if key in daily or int(r["seed"]) != int(stem.name):
                raise ValueError(f"重复日线或种子不符 {key}")
            daily[key] = int(r["qty"]), int(r["lower_qty"])
    dates = sorted({d for _, d in daily})
    if len(dates) != days or daily.keys() != {(c, d) for c in CODES for d in dates}:
        raise ValueError(f"日线股票或日期缺失 {stem}")
    ticks = defaultdict(list)
    volume = Counter()
    with stem.with_suffix(".minute").open() as f:
        reader = csv.reader(f)
        if next(reader) != HEADER:
            raise ValueError("分钟表头不符")
        for d, date, c, t, _, _, q, _, bid, ask, _, buy, sell in reader:
            d, t, q = int(d), int(t), int(q)
            if not 1 <= d <= days or dates[d - 1] != date or c not in CODES:
                raise ValueError(f"分时交易日错位 {date} {c}")
            volume[c, d] += q
            if 16 <= t <= 252:
                ticks[c, d].append(
                    (
                        t,
                        int(bid) if bid else None,
                        int(ask) if ask else None,
                        q,
                        int(buy),
                        int(sell),
                    )
                )
    with stem.with_suffix(".log").open() as f:
        ledger = accounts(f, days)
    rows = {}
    for i, c in enumerate(CODES):
        for d, date in enumerate(dates, 1):
            qty, lower = daily[c, date]
            if volume[c, d] != qty or not 0 <= lower <= qty:
                raise ValueError(f"日线与分钟、触跌量不符 {stem} {c} {d}")
            x = book(ticks[c, d])
            x.update(
                qty=qty,
                touch=int(bool(lower)),
                no_trade=int(not qty),
                max_next=overnight_ceiling(ledger, d, i) if d < days else 0,
                T_all=sum(ledger[d, o, i]["T"] for o in range(501, 526)),
            )
            rows[c, d] = x
    return dates, rows, ledger


def scan(job):
    root, arm, seed = job
    dates, rows, _ = read_days(root / f"arm-{arm}/{seed}", 25)
    _, _, _, cohorts = audit.scan((root.parent, root.name, arm, seed))
    link(rows, cohorts, dates)
    return (arm, seed), dates, rows


def matrix(root, out):
    if out.exists():
        raise ValueError(f"已有结果 {out}")
    expected = {}
    with (root / "metrics-results/metrics_seeds.csv").open() as f:
        for row in csv.DictReader(f):
            key = int(row["arm"]), int(row["seed"]), row["code"]
            if key in expected:
                raise ValueError(f"重复分组 {key}")
            expected[key] = row
    jobs = [(root, a, s) for a in (16, 17, 316, 317) for s in SEEDS]
    print(f"盘口与次日交割核验 {len(jobs)} 局，24 路", flush=True)
    runs = {}
    with ProcessPoolExecutor(24) as pool:
        for (arm, seed), dates, rows in pool.map(scan, jobs):
            for code in ("all", *CODES):
                x = audit.aggregate(
                    r for (c, _), r in rows.items() if code in ("all", c)
                )
                ref = expected.pop((arm, seed, code))
                validate(x, ref)
                for k in "days two zero qty no_trade lower".split():
                    if int(ref[k]) != x["touch" if k == "lower" else k]:
                        raise ValueError(f"与 R20 不符 {arm} {seed} {code} {k}")
            runs[arm, seed] = dates, rows
    if expected:
        raise ValueError("存在未核对的资金分组")
    groups, trace, changes, signs, touches = [], [], [], [], []
    for price, arm in (("original", 16), ("200", 316)):
        for c in ("all", *CODES):
            pairs = []
            for seed in SEEDS:
                dates, a = runs[arm, seed]
                other_dates, b = runs[arm + 1, seed]
                if dates != other_dates:
                    raise ValueError(f"版本日期不一致 {price} {seed}")
                pair = [
                    {k: x for k, x in m.items() if c == "all" or k[0] == c}
                    for m in (a, b)
                ]
                pairs.append(pair)
                if c == "all":
                    for (code, day), x in a.items():
                        y = b[code, day]
                        if x["touch"] or y["touch"]:
                            for name, z in zip(VERSIONS, (x, y), strict=True):
                                touches.append(
                                    dict(
                                        price=price,
                                        seed=seed,
                                        code=code,
                                        day=day,
                                        version=name,
                                        **{k: z[k] for k in MEASURES if k != "days"},
                                    )
                                )
            key = dict(price=price, code=c)
            delta = audit.aggregate(difference(*pair) for pair in pairs)
            changes.append(dict(**key, **delta))
            for scope in ("all", "gap", "thin", "fall"):
                samples = [[], []]
                gross = [Counter(), Counter()]
                for s, pair in zip(SEEDS, pairs, strict=True):
                    for i, x in enumerate(combine(*pair, scope)):
                        gross[i].update(x)
                        row = totals(x)
                        samples[i].append(row)
                        if c == "all" and scope == "all":
                            trace.append(
                                dict(**key, seed=s, version=VERSIONS[i], **row)
                            )
                for v, x in zip(VERSIONS, gross, strict=True):
                    groups.append(dict(**key, scope=scope, version=v, **totals(x)))
                if scope == "all":
                    for field in "two zero touch bid60 frozen60 missing_bid no_trade T_all sold_bp total_bp sold_pct".split():
                        signs.append(
                            dict(**key, field=field, **audit.paired(*samples, field))
                        )
    out.mkdir()
    for name, rows in (
        ("groups", groups),
        ("pairs", signs),
        ("changes", changes),
        ("seeds", trace),
    ):
        write(out / (name + ".csv"), rows)
    if touches:
        write(out / "touches.csv", touches)
    print(f"盘口与交割通过 {len(jobs) * 6} 分组", flush=True)


def exit_bounds(rows):
    """逐户给出实际成交允许的归属上下界，不预设 FIFO。"""
    if len(rows) != 40:
        raise ValueError("退出上下界需要 40 日交割")
    base = rows[24]["holding"]
    open_qty = 0
    x = Counter(min_exit=max(0, sum(r["day_sell"] for r in rows[25:]) - base))
    for r, n in zip(rows[25:39], rows[26:], strict=True):
        buy, sold = r["eligible"], n["day_sell"]
        x["min_next"] += max(0, sold - (r["holding"] - buy))
        x["max_next"] += min(buy, sold)
        open_qty += buy
        hit = min(open_qty, sold)
        open_qty -= hit
        x["max_exit"] += hit
    return x


def long_window(rows, closes):
    if len(rows) != 40 or len(closes) != 40:
        raise ValueError("需要完整 40 日路径")
    x = audit.aggregate(rows[25:39])
    return dict(
        holding25=rows[24]["holding"],
        holding40=rows[39]["holding"],
        close40=closes[-1],
        all_sales=sum(r["day_sell"] for r in rows[25:]),
        **{
            k: v
            for k, v in audit.summarize(x).items()
            if k in "eligible T P next_sold sold_pct sold_bp open_bp total_bp".split()
        },
        **follow.value(x, closes[-1]),
    )


def run_long(stem):
    groups, closes = follow.read(stem)
    dates, books, ledger = read_days(stem, 40)
    for owner, rows in groups.items():
        rows[-1].update(day_sell=ledger[40, owner, 0]["sell"])
    return groups, closes, dates, books


def extended(root, out):
    if out.exists():
        raise ValueError(f"已有结果 {out}")
    print("两组 40 日分时与成交核对并行", flush=True)
    summary, trace = [], []
    with ProcessPoolExecutor(2) as pool:
        stems = [root / v / "2001" for v in VERSIONS]
        a, b = pool.map(run_long, stems)
    if a[2] != b[2]:
        raise ValueError("两版长局日期不符")
    for v, (groups, closes, _, books) in zip(VERSIONS, (a, b), strict=True):
        for owner in ("all", *groups):
            chosen = groups.values() if owner == "all" else [groups[owner]]
            rows = [audit.aggregate(x) for x in zip(*chosen, strict=True)]
            key = dict(version=v, owner=owner)
            bounds = audit.aggregate(exit_bounds(x) for x in chosen)
            result = long_window(rows, closes)
            if not (
                bounds["min_exit"] <= result["sold_final"] <= bounds["max_exit"]
                and bounds["min_next"] <= result["next_sold"] <= bounds["max_next"]
            ):
                raise ValueError(f"批次退出超出交割允许的范围 {key}")
            summary.append(dict(**key, **result, **bounds))
            if owner in ("all", 512):
                for d, row in enumerate(rows, 1):
                    z = books["000812", d]
                    trace.append(
                        dict(
                            **key,
                            day=d,
                            close=closes[d - 1],
                            **{k: z[k] for k in MEASURES if k != "days"},
                            holding=row["holding"],
                            day_sell=row["day_sell"],
                            new_T=row["T"] if d < 40 else None,
                            new_P=row["P"] if d < 40 else None,
                            next_sold=row["next_sold"] if d < 40 else None,
                            **follow.value(row, closes[-1]),
                        )
                    )
    out.mkdir()
    write(out / "long.csv", summary)
    write(out / "long_days.csv", trace)


if __name__ == "__main__":
    mode, path, target = sys.argv[1:]
    {"matrix": matrix, "long": extended}[mode](Path(path), Path(target))
