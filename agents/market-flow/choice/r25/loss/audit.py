"""R25 逐股检查账户新增仓位次日退出、估值，以及三连跌后的流动性。"""

import csv
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from exposure import accounts, cohort, drawdown, compare, describe, validate

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r20.metrics.metrics import CODES, SEEDS, write  # noqa: E402

FIELDS = """events lower no_trade broken next_broken next_lower next_empty stale_qty
    cheaper_rows cheaper_qty add_rows add_qty pure_qty pure_sold pure_cost pure_net
    eligible next_sold next_cost next_net open_cost mark loss_exposure T P T_gross P_gross T_mark P_mark""".split()
ARMS = (17, 317)
DAYS = 25


def daily(bars, records):
    closes = [r["close"] for r in bars]
    rows = []
    for i, (x, y) in enumerate(zip(bars[:-1], bars[1:], strict=True)):
        floor = drawdown(bars, i)
        rows.append(
            Counter(
                events=1,
                fall=int(floor is not None),
                broken=int(floor is not None and x["qty"] > 0 and x["low"] < floor),
                next_broken=int(
                    floor is not None and y["qty"] > 0 and y["low"] < floor
                ),
                lower=int(x["lower_qty"] > 0),
                next_lower=int(y["lower_qty"] > 0),
                no_trade=int(not x["qty"]),
                next_empty=int(not y["qty"]),
            )
        )
    for ledger in records:
        for r, block in zip(rows, cohort(ledger, closes), strict=True):
            r.update(block)
    for r in rows:
        if r["next_empty"]:
            r["stale_qty"] = r["eligible"] - r["next_sold"]
    return rows


def aggregate(rows):
    # Counter 相加会丢弃零和负值。零股成交的净卖出收入可能小于零。
    total = Counter()
    for row in rows:
        total.update(row)
    return total


def summarize(x):
    sold = x["next_net"] - x["next_cost"]
    opened = x["mark"] - x["open_cost"]
    if x["eligible"] != x["T"] + x["P"]:
        raise ValueError("新增买入动机分解不守恒")
    return dict(
        **{k: x[k] for k in FIELDS},
        sold_pct=100 * x["next_sold"] / x["eligible"] if x["eligible"] else None,
        sold_pnl=sold,
        open_pnl=opened,
        total_pnl=sold + opened,
        **describe(x),
    )


def paired(a, b, field):
    counts = Counter()
    for x, y in zip(a, b, strict=True):
        v, w = x[field], y[field]
        if v is None or w is None:
            counts["missing"] += 1
        else:
            counts["less" if w < v else "more" if w > v else "same"] += 1
    return {k: counts[k] for k in ("less", "same", "more", "missing")}


def scan(job):
    root, version, arm, seed = job
    stem = root / version / f"arm-{arm}" / str(seed)
    with stem.with_suffix(".csv").open() as f:
        data = {}
        for x in csv.DictReader(f):
            key = x["date"], x["code"]
            if int(x["seed"]) != seed or key in data:
                raise ValueError(f"日线种子错误或重复 {stem} {key}")
            data[key] = {
                k: int(x[k]) for k in ("qty", "lower_qty", "prev", "low", "close")
            }
    dates = sorted({d for d, c in data})
    if len(dates) != DAYS or data.keys() != {(d, c) for d in dates for c in CODES}:
        raise ValueError(f"日历或股票缺失 {stem}")
    with stem.with_suffix(".log").open() as f:
        ledger = accounts(f)
    rows = {}
    for i, c in enumerate(CODES):
        bars = [data[d, c] for d in dates]
        records = (
            [ledger.get((d, o, i), Counter()) for d in range(1, DAYS + 1)]
            for o in range(501, 526)
        )
        for d, r in zip(dates[:-1], daily(bars, records), strict=True):
            rows[c, d] = r
    return version, arm, seed, rows


def audit(root, versions, out):
    if out.exists():
        raise ValueError(f"禁止覆盖 {out}")
    expected = {}
    for v in versions:
        with (root / v / "metrics-results/metrics_seeds.csv").open() as f:
            for x in csv.DictReader(f):
                arm = int(x["arm"])
                if arm not in ARMS:
                    continue
                key = v, arm, int(x["seed"]), x["code"]
                if key in expected:
                    raise ValueError(f"重复基准 {key}")
                expected[key] = x
    jobs = [(root, v, a, s) for v in versions for a in ARMS for s in SEEDS]
    print(f"逐笔归因与交割复算，共 {len(jobs)} 局，24 路", flush=True)
    rows = {}
    with ProcessPoolExecutor(24) as pool:
        for v, a, s, daily_rows in pool.map(scan, jobs):
            for code in (*CODES, "all"):
                block = {
                    k: r for k, r in daily_rows.items() if code == "all" or k[0] == code
                }
                key = v, a, s, code
                try:
                    validate(aggregate(block.values()), expected.pop(key))
                except ValueError as e:
                    raise ValueError(f"交割复核失败 {key}") from e
                rows[key] = block
    if expected:
        raise ValueError(f"未核验所有基准 {next(iter(expected))}")
    groups, signs, trace = [], [], []
    contrasts = (
        [(versions[0], versions[1])]
        if len(versions) == 2
        else [("uniform", "decay"), ("pace", "both"), ("uniform", "both")]
    )
    for left, right in contrasts:
        for a in ARMS:
            for code in ("all", *CODES):
                for scope in ("all", "fall", "common"):
                    pair = dict(left=left, right=right, arm=a, code=code, scope=scope)
                    by_seed = [[], []]
                    totals = [Counter(), Counter()]
                    for s in SEEDS:
                        blocks = compare(
                            rows[left, a, s, code], rows[right, a, s, code], scope
                        )
                        for n, block in enumerate(blocks):
                            totals[n].update(block)
                            row = summarize(block)
                            by_seed[n].append(row)
                            if code == "all":
                                trace.append(
                                    dict(
                                        **pair, version=(left, right)[n], seed=s, **row
                                    )
                                )
                    for v, block in zip((left, right), totals, strict=True):
                        groups.append(dict(**pair, version=v, **summarize(block)))
                    for k in "T cheaper_rows cheaper_qty add_rows add_qty pure_bp eligible next_sold sold_pct sold_bp open_bp total_bp T_mark_bp total_pnl broken lower".split():
                        signs.append(dict(**pair, field=k, **paired(*by_seed, k)))
    out.mkdir()
    write(out / "groups.csv", groups)
    write(out / "signs.csv", signs)
    write(out / "seeds.csv", trace)
    print(f"核对 {len(rows)} 个分组，输出 {out}")


if __name__ == "__main__":
    root = Path(sys.argv[1])
    if sys.argv[2:] == ["--control"]:
        audit(root, ("uniform", "pace"), root / "loss-control")
    elif not sys.argv[2:]:
        audit(root, ("uniform", "pace", "decay", "both"), root / "loss")
    else:
        raise ValueError("需要缓存根，可附加 --control")
