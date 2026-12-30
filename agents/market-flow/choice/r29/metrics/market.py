"""R29 双价逐种子核验。只按真实分钟与成交分布比较，不以交割收益作筛选。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from math import sqrt
from pathlib import Path
from statistics import median

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r20.metrics.metrics import CODES, HEADER, SEEDS, write  # noqa: E402

PRICES = {"original": 16, "200": 316}
VERSIONS = {"main": "both", "ask": "learn"}
TAIL = (
    "days two zero qty missing_bid both_missing bid60 frozen60 no_trade touch".split()
)
FIELDS = [*TAIL, "full_gap", "no_two", "upper", "cv"]
CRISIS = ("frozen60", "no_trade", "full_gap", "touch")


def cross_cv(values):
    if len(values) != len(CODES) or min(values) < 0:
        raise ValueError("跨股 CV 需要完整五股非负计数")
    total = sum(values)
    if not total:
        return None
    return sqrt(len(values) * sum(x * x for x in values) - total * total) / total


def keyed(rows, fields):
    index = {}
    for row in rows:
        key = tuple(row[k] for k in fields)
        if key in index:
            raise ValueError(f"重复分组 {key}")
        index[key] = row
    return index


def read(path):
    with path.open() as f:
        return list(csv.DictReader(f))


def condition(qty, frozen, gap):
    if qty < 0 or frozen not in (0, 1) or not 60 * frozen <= gap <= 237:
        raise ValueError("成交或缺档计数越界")
    return int(qty == 0), int(gap == 237)


def streak(tick, has_bid, qty, gap, frozen):
    if tick == 136:
        gap = frozen = 0
    return (0 if has_bid else gap + 1, 0 if has_bid or qty else frozen + 1)


def scan(job):
    root, arm, seed = job
    stem = root / f"arm-{arm}" / str(seed)
    daily = keyed(read(stem.with_suffix(".csv")), ["code", "date"])
    dates = sorted({d for _, d in daily})
    if len(dates) != 25 or daily.keys() != set(product(CODES, dates)):
        raise ValueError(f"日线缺失 {stem}")
    # 独立扫描，不让午休前后或不同交易日拼接成 60 拍。
    rows = defaultdict(Counter)
    last = Counter()
    since_bid = Counter()
    since_trade_or_bid = Counter()
    with stem.with_suffix(".minute").open() as f:
        reader = csv.reader(f)
        if next(reader) != HEADER:
            raise ValueError(f"分时表头异常 {stem}")
        for day, date, code, t, _, _, qty, _, bid, ask, own, buy, sell in reader:
            day, t, qty, own, buy, sell = map(int, (day, t, qty, own, buy, sell))
            key = code, date
            if (
                not 1 <= day <= 25
                or dates[day - 1] != date
                or key not in daily
                or t != last[key] + 1
            ):
                raise ValueError(f"日期或拍序异常 {stem} {key} {t}")
            last[key] = t
            row = rows[key]
            row["qty"] += qty
            if not 16 <= t <= 252:
                continue
            if own or min(qty, buy, sell) < 0 or buy + sell > qty:
                raise ValueError(f"成交归因异常 {stem} {key} {t}")
            since_bid[key], since_trade_or_bid[key] = streak(
                t, bool(bid), qty, since_bid[key], since_trade_or_bid[key]
            )
            row["bid60"] |= int(since_bid[key] >= 60)
            row["frozen60"] |= int(since_trade_or_bid[key] >= 60)
            row["missing_bid"] += not bid
            row["both_missing"] += not bid and not ask
            row["two"] += bool(buy and sell)
            row["zero"] += not qty
    for key, bar in daily.items():
        x = rows[key]
        if last[key] != 255 or int(bar["seed"]) != seed or x["qty"] != int(bar["qty"]):
            raise ValueError(f"日量、拍数或种子不符 {stem} {key}")
        x["days"] = 1
        x["touch"] = int(int(bar["lower_qty"]) > 0)
        x["upper"] = int(int(bar["upper_qty"]) > 0)
        x["no_two"] = int(not x["two"])
        x["no_trade"], x["full_gap"] = condition(
            x["qty"], x["frozen60"], x["missing_bid"]
        )
    return (arm, seed), rows


def transitions(left, right):
    counts = Counter(zip(left, right, strict=True))
    if counts.keys() - set(product((0, 1), repeat=2)):
        raise ValueError("股票日危机状态异常")
    return counts[0, 1], counts[1, 0], counts[1, 1]


def compare(left, right):
    diffs = [
        b - a
        for a, b in zip(left, right, strict=True)
        if a is not None and b is not None
    ]
    return (
        sum(d < 0 for d in diffs),
        diffs.count(0),
        sum(d > 0 for d in diffs),
        len(left) - len(diffs),
        median(diffs) if diffs else None,
        min(diffs, default=None),
        max(diffs, default=None),
    )


def check(expected, got, fields, key):
    for field in fields:
        source = "lower" if field == "touch" and "touch" not in expected else field
        if int(expected[source]) != got[field]:
            raise ValueError(
                f"原始分钟不符 {key} {field} {expected[source]} {got[field]}"
            )


def summarize(rows, code):
    sums = Counter()
    two = Counter()
    for (_, c, _), row in rows.items():
        if code in ("all", c):
            sums.update(row)
            two[c] += row["two"]
    if code == "all" and set(two) != set(CODES):
        raise ValueError("跨股缺证券")
    return {k: sums[k] for k in FIELDS if k != "cv"} | {
        "cv": cross_cv(list(two.values())) if code == "all" else None
    }


def audit(root, out):
    arms = [a + offset for a in PRICES.values() for offset in (0, 1)]
    print(
        f"并行 24 路核对 {len(SEEDS) * len(arms)} 局，逐拍重建分时和股票日", flush=True
    )
    with ProcessPoolExecutor(24) as pool:
        data = dict(pool.map(scan, [(root, a, s) for a, s in product(arms, SEEDS)]))
    metrics = {}
    tail = {}
    for granularity, suffix, keys in [(True, "_seeds", ["seed"]), (False, "", [])]:
        metrics[granularity] = keyed(
            read(root / "metrics-results" / f"metrics{suffix}.csv"),
            ["arm", *keys, "code"],
        )
        name = "seeds" if granularity else "groups"
        tail[granularity] = keyed(
            [
                r
                for r in read(root / "tail" / f"{name}.csv")
                if granularity or r["scope"] == "all"
            ],
            ["price", "version", *keys, "code"],
        )
    result, pairs, shifts, alerts = [], [], [], []
    for price, arm in PRICES.items():
        full = [
            {(s, c, d): x for s in SEEDS for (c, d), x in data[arm + i, s].items()}
            for i in (0, 1)
        ]
        if full[0].keys() != full[1].keys():
            raise ValueError(f"日历不对齐 {price}")
        for (s, c, d), a in sorted(full[0].items()):
            b = full[1][s, c, d]
            if any(a[k] or b[k] for k in CRISIS):
                alerts.append(
                    dict(
                        price=price,
                        seed=s,
                        code=c,
                        date=d,
                        **{
                            f"{v}_{k}": r[k]
                            for v, r in zip(VERSIONS, (a, b), strict=True)
                            for k in (*CRISIS, "two", "missing_bid")
                        },
                    )
                )
        by_seed = defaultdict(list)
        for seed in (*SEEDS, "all"):
            individual = seed != "all"
            key = (str(seed),) if individual else ()
            blocks = [
                {k: v for k, v in x.items() if not individual or k[0] == seed}
                for x in full
            ]
            for code in ("all", *CODES):
                for offset, (version, label) in enumerate(VERSIONS.items()):
                    row = summarize(blocks[offset], code)
                    check_key = (price, version, seed, code)
                    ref = metrics[individual].pop((str(arm + offset), *key, code))
                    check(
                        ref,
                        row,
                        "days two zero qty no_trade touch upper".split(),
                        check_key,
                    )
                    if ref["cv"] != (
                        "" if row["cv"] is None else str(round(row["cv"], 6))
                    ):
                        raise ValueError(f"跨股 CV 不符 {check_key}")
                    if code == "all" or not individual:
                        check(
                            tail[individual].pop((price, label, *key, code)),
                            row,
                            TAIL,
                            check_key,
                        )
                    if individual and code == "all":
                        by_seed[version].append(row)
                    if code == "all" or not individual:
                        result.append(
                            dict(
                                price=price,
                                version=version,
                                seed=seed,
                                code=code,
                                **row,
                            )
                        )
                if individual and code != "all":
                    continue
                shift = dict(price=price, seed=seed, code=code)
                keys = [k for k in blocks[0] if code in ("all", k[1])]
                for field in CRISIS:
                    for label, n in zip(
                        ("new", "lost", "kept"),
                        transitions(*[[x[k][field] for k in keys] for x in blocks]),
                        strict=True,
                    ):
                        shift[f"{label}_{field}"] = n
                shifts.append(shift)
        for field in FIELDS:
            a, b = ([r[field] for r in by_seed[v]] for v in VERSIONS)
            less, same, more, na, med, low, high = compare(a, b)
            pairs.append(
                dict(
                    price=price,
                    field=field,
                    less=less,
                    same=same,
                    more=more,
                    na=na,
                    median_delta=med,
                    min_delta=low,
                    max_delta=high,
                    median_main=median(a) if None not in a else None,
                    median_ask=median(b) if None not in b else None,
                )
            )
    if any(x for groups in (metrics, tail) for x in groups.values()):
        raise ValueError("重复或残余分组")
    out.mkdir()
    for name, rows in [
        ("market", result),
        ("paired", pairs),
        ("transitions", shifts),
        ("alerts", alerts),
    ]:
        if rows:
            write(out / f"{name}.csv", rows)
    print(f"核验通过，共 {len(result)} 组，{len(alerts)} 个需复盘股票日")


if __name__ == "__main__":
    audit(Path(sys.argv[1]), Path(sys.argv[2]))
