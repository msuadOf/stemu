"""R31 复核已知财报到个人评分，再独立逐笔对账分时和日表。"""

import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(HERE / p) for p in ("r30/stats", "r30/value", "r29")]
from recount import scan, pool  # noqa: E402
from value import amounts, quote, cents, rhe, score  # noqa: E402
from upstream import check_replay, write  # noqa: E402

SEEDS = (7, 13, 89, 503, 2001, 2004, 2018)
VERSIONS = ("base", "guard", "trend", "review")
FIELDS = "revenue net_income_to_parent equity_to_parent opening_equity_to_parent operating_cf investing_cf financing_cf net_new_borrowings".split()
KEYS = "two two_owners one_owner missing_bid both_missing frozen60 quoted60 penny60 no_trade upper lower jump100 pairs sweep100 sweeps active own B_R S_R B_H S_H B_T S_T B_P S_P".split()


def compare_reports(low, high):
    if not low or low.keys() != high.keys():
        raise ValueError("两档报告身份不符")
    for k, fields in low.items():
        expected = tuple(None if v is None else rhe(v * 20_000, 755) for v in fields)
        if high[k] != expected:
            raise ValueError(f"财报金额尺度错位 {k} {expected} {high[k]}")


def comparison(low, high):
    if not low or low.keys() != high.keys():
        raise ValueError("种子不齐")
    delta = [high[k] - v for k, v in low.items()]
    return dict(
        delta=sum(delta),
        less=sum(v < 0 for v in delta),
        same=delta.count(0),
        more=sum(v > 0 for v in delta),
        median=median(delta),
    )


def slices(rows):
    groups = defaultdict(list)
    for (seed, code, _), record in rows.items():
        for key in [("all", "all"), (seed, "all"), ("all", code)]:
            groups[key].append(record)
    return groups.items()


def event(data):
    _, i, shares, method, assumptions, growth, facts, outcome = data
    if shares <= 0 or facts["scope"] != {"Standalone": i}:
        raise ValueError(f"报表范围或股数不符 {data}")
    profit = cents(facts["net_income_to_parent"])
    free = sum(
        cents(facts[k]) for k in ("operating_cf", "investing_cf", "financing_cf")
    )
    if cents(facts["net_new_borrowings"]) < cents(facts["financing_cf"]):
        raise ValueError("无法分解利息")
    values = amounts(method, assumptions, growth, profit, free)
    if isinstance(values, str):
        if outcome != {"Unavailable": {"reason": values}}:
            raise ValueError(f"不可用原因不符 {data}")
        return [i, method, growth, None]
    # 财报金额已经换算，估值不得再次放大。
    total, low, high = quote(values, shares, False)
    seen = outcome["Available"]
    bounds = seen["per_share"]
    if (total, low, high) != (
        cents(seen["total_equity_estimate"]),
        int(bounds["pessimistic"]),
        int(bounds["optimistic"]),
    ):
        raise ValueError(f"估值复算不符 {data}")
    return [i, method, growth, [total, low, high]]


def verify(path):
    current, reports = {}, {}
    n = Counter()
    with path.open() as f:
        for line in f:
            if line.startswith("W30,"):
                data = json.loads(line[4:])
                row = event(data)
                current[data[0], data[1]] = row
                facts = data[6]
                k = data[1], facts["report_id"], data[2]
                prior = facts["prior_revenue"]
                values = tuple(cents(facts[key]) for key in FIELDS) + (
                    None if prior == "NoHistory" else cents(prior["Comparative"]),
                )
                if reports.setdefault(k, values) != values:
                    raise ValueError(f"本人已知的同一财报金额不符 {k}")
                n["updates"] += 1
            elif line.startswith("V30,"):
                t, i, o, _, price, belief, actual, weight = json.loads(line[4:])
                a = current[o, i]
                bounds = a[3]
                if belief != a:
                    raise ValueError(f"个人估值与本人已知报告不一致 {line}")
                expected = score(price, *bounds[1:]) if bounds else None
                if actual != expected:
                    raise ValueError(f"基本面评分复算错误 {line}")
                n["checked"] += 1
                if 16 <= (t - 1) % 255 + 1 <= 252 and weight and bounds:
                    n["valid"] += 1
                    n["floor"] += int(actual == -10000)
                    n["ceiling"] += int(actual == 10000)
    if len(reports) < 5 or not n["valid"]:
        raise ValueError(f"缺少有效财报样本 {path}")
    return reports, n


def one(job):
    root, v, arm, seed = job
    stem = root / v / f"arm-{arm}" / str(seed)
    if v == "base" and arm == 16:
        check_replay(stem, root.parent / "astra-r30/base/arm-16" / str(seed))
    reports, n = verify(stem.with_suffix(".log"))
    _, rows = scan((root / v, arm, seed))
    if len(rows) != 125:
        raise ValueError(f"缺少股票日 {stem}")
    return (v, arm, seed), reports, n, rows


def main(root, out):
    jobs = [(root, v, a, s) for v in VERSIONS for a in (16, 316) for s in SEEDS]
    print(f"{len(jobs)} 局，14 路复核分时、委托、成交和评分", flush=True)
    groups = defaultdict(dict)
    reports = {}
    valuation = []
    with ProcessPoolExecutor(14) as executor:
        for (v, a, s), facts, n, rows in executor.map(one, jobs):
            if a == 316:
                compare_reports(reports[v, 16, s], facts)
            if v != "base" and facts != reports["base", a, s]:
                raise ValueError(f"实验改变已知报告 {v} {a} {s}")
            reports[v, a, s] = facts
            valuation.append(dict(version=v, arm=a, seed=s, **n))
            groups[v, a].update({(s, c, d): r for (c, d), r in rows.items()})
    stats = []
    by_seed = defaultdict(dict)
    for (v, a), rows in groups.items():
        for (seed, code), rs in slices(rows):
            totals = pool(rs)
            if code == "all" and seed != "all":
                for field in KEYS:
                    by_seed[v, a, field][seed] = totals[field]
            row = dict(
                version=v,
                arm=a,
                seed=seed,
                code=code,
                days=len(rs),
                **{k: totals[k] for k in KEYS},
            )
            stats.append(row)
            if code == seed == "all":
                print(row)
    paired = [
        dict(version=v, arm=a, field=k, **comparison(by_seed["base", a, k], values))
        for (v, a, k), values in by_seed.items()
        if v != "base"
    ]
    out.mkdir()
    write(out / "scores.csv", valuation)
    write(out / "market.csv", stats)
    write(out / "paired.csv", paired)
    write(
        out / "daily.csv",
        [
            dict(version=v, arm=a, seed=s, code=c, date=d, **{k: r[k] for k in KEYS})
            for (v, a), rows in groups.items()
            for (s, c, d), r in rows.items()
        ],
    )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
