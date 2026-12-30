"""对照机构每次估值制作、综合分析和原始委托，定位饱和发生在哪一步。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from audit import CODES, SHARES, count_signal, initial, insert, report, write
from value import amounts, cents, quote, rhe, score, margins
from edges import EXTRA, compare, edge_counts, review, review_counts


def event(data, matched):
    """年报、个人假设与发行股数独立复算 W30，不将不可用写成 0。"""
    owner, i, shares, method, a, growth, facts, outcome = data
    if not (
        501 <= owner <= 525
        and 0 <= i < len(CODES)
        and facts["scope"] == {"Standalone": i}
        and shares == SHARES[i]
    ):
        raise ValueError(f"发行人或总股本不符 {data}")
    profit = cents(facts["net_income_to_parent"])
    free = sum(
        cents(facts[k]) for k in ("operating_cf", "investing_cf", "financing_cf")
    )
    if cents(facts["net_new_borrowings"]) < cents(facts["financing_cf"]):
        raise ValueError(f"无法分解利息 {data}")
    scenarios = amounts(method, a, growth, profit, free)
    central = low = high = other_low = other_high = None
    if isinstance(scenarios, str):
        if outcome != {"Unavailable": {"reason": scenarios}}:
            raise ValueError(f"估值不可用原因不符 {scenarios} {data}")
        status = scenarios
    else:
        central, low, high = quote(scenarios, shares, matched)
        _, other_low, other_high = quote(scenarios, shares, not matched)
        actual = outcome["Available"]
        per_share = actual["per_share"]
        if (central, low, high) != (
            cents(actual["total_equity_estimate"]),
            int(per_share["pessimistic"]),
            int(per_share["optimistic"]),
        ):
            raise ValueError(f"个人估值端点或总额不符 {data} {scenarios}")
        status = "valid"
    return dict(
        owner=owner,
        code=CODES[i],
        period_id=facts["report_id"],
        shares=shares,
        revenue=cents(facts["revenue"]),
        profit=profit,
        free=free,
        method=method,
        growth_bp=growth,
        **a,
        status=status,
        central=central,
        low=low,
        high=high,
        other_low=other_low,
        other_high=other_high,
    )


def participation(roster, reports, observed, continuous):
    """逐一核对名册与收报。没有到访的低频账户不能算成五条零分。"""
    if (
        set(roster) != set(range(501, 526))
        or reports != set(roster)
        or not continuous <= observed.keys()
        or any(
            o not in roster or roster[o] not in (style, None)
            for o, style in observed.items()
        )
    ):
        raise ValueError(f"名册、收报或风格不符 {roster} {reports} {observed}")

    def missing(owners):
        return "|".join(map(str, sorted(roster.keys() - owners)))

    return dict(unseen=missing(observed.keys()), no_continuous=missing(continuous))


def no_trade(rows, seed):
    """按完整日线含集合竞价的成交量选样，日序采用从零开始的下标。"""
    days, selected = [], set()
    n = 0
    for row in rows:
        d, i = divmod(n, len(CODES))
        if i == 0:
            days.append(row["date"])
        qty = int(row["qty"])
        if not (
            row["date"] == days[d]
            and CODES[i] == row["code"]
            and int(row["seed"]) == seed
            and qty >= 0
        ):
            raise ValueError(f"日线顺序、股票或种子不符 {seed} {row}")
        if not qty:
            selected.add((d, i))
        n += 1
    if n != 25 * len(CODES) or days != sorted(set(days)):
        raise ValueError(f"日线覆盖不全 {seed} {n} {days}")
    return selected


def upstream(stem, orders, candidates):
    """拍末缺买且无新买申报与成交，同时做 T 学习前没有正数候选。"""
    windows = set()
    total = 0
    with stem.with_suffix(".minute").open() as f:
        for row in csv.DictReader(f):
            t = int(row["tick"])
            if not 16 <= t <= 252:
                continue
            total += 1
            key = (int(row["day"]) - 1) * 255 + t, CODES.index(row["code"])
            if (
                not row["bid"]
                and not int(row["qty"])
                and key not in orders
                and key not in candidates
            ):
                if key in windows:
                    raise ValueError(f"窗口重复 {key}")
                windows.add(key)
    if total != 29_625:
        raise ValueError(f"连续竞价拍数异常 {total}")
    return windows


def verify_r29(root, group, windows, scores):
    """与历史 P29/D29 中记录的同一户同一拍直接对照。"""
    history = root.parent / "astra-r29" / group
    with (history / "trace/windows.csv").open() as f:
        old = {
            (int(row["tick"]), int(row["stock"]))
            for row in csv.DictReader(f)
            if row["window"] == "upstream"
        }
    if old != windows:
        raise ValueError(f"复算上游窗口与 R29 不同 {group}")
    with (history / "detail/2001.log").open() as f:
        for line in f:
            if not line.startswith("D29,"):
                continue
            fields = line.strip().split(",")
            key = tuple(map(int, fields[1:4]))
            prev = (
                int(fields[-1]),
                int(fields[4]) if fields[4] else None,
                int(fields[9]),
            )
            if scores.pop(key) != prev:
                raise ValueError(f"上轮分量、价格或权重不符 {key} {prev}")
    if scores:
        raise ValueError(f"缺少历史评分记录 {len(scores)}")


def run(job, folder="detail"):
    root, group, arm, seed = job
    stem = root / folder / f"{group}/arm-{arm}/{seed}"
    matched = arm == 316 and group == "value"
    historical = arm == 316 and group in ("base", "stress") and seed == 2001
    tags = dict(group=group, seed=seed, price="high" if arm == 316 else "original")
    orders, candidates, prices, shadow = set(), set(), {}, {}
    current, reports, profiles = {}, {}, {}
    decisions, previous, crossings = {}, {}, []
    roster, opening = {}, {}
    read_count = 0
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith("B30,"):
                _, sim, account, style, _ = line.split(",", 4)
                if int(sim) != seed:
                    raise ValueError(f"名册不是当前种子 {seed} {line}")
                insert(roster, int(account), style)
            elif line.startswith("I,1,"):
                insert(opening, *initial(line))
            elif line.startswith("W30,"):
                data = json.loads(line[4:])
                owner, i = data[:2]
                row = event(data, matched)
                current[owner, i] = row
                report_key = i, row["period_id"]
                if reports.setdefault(report_key, data[6]) != data[6]:
                    raise ValueError(f"同份公开财报内容不一致 {report_key}")
                read_count += 1
            elif line.startswith("V30,"):
                t, i, o, profile, p, belief, actual, w = json.loads(line[4:])
                style = profile["Institution"]
                if profiles.setdefault(o, style) != style:
                    raise ValueError(f"账户风格发生变化 {o}")
                if belief is None:
                    raise ValueError(f"机构未保存信念条目 {t, i, o}")
                item = current[o, i]
                v = (
                    [item["central"], item["low"], item["high"]]
                    if item["status"] == "valid"
                    else None
                )
                if belief != [i, item["method"], item["growth_bp"], v]:
                    raise ValueError(f"信念来源不一致 {t, i, o} {belief} {item}")
                projected = None
                if v:
                    if actual != score(p, v[1], v[2]):
                        raise ValueError(f"估值评分不符 {t, i, o} {actual} {p} {v}")
                    projected = (
                        score(p, item["other_low"], item["other_high"])
                        if arm == 316
                        else actual
                    )
                elif actual is not None:
                    raise ValueError(f"缺少估值却参与基本面评分 {t, i, o}")
                if historical:
                    insert(shadow, (t, i, o), (p, actual, w))
                if 16 <= (t - 1) % 255 + 1 <= 252:
                    insert(prices, (t, i, o), (style, p, actual, projected, item))
            elif line.startswith("P29,"):
                key, details = review(line)
                if 16 <= (key[0] - 1) % 255 + 1 <= 252:
                    insert(decisions, key, details)
            elif line.startswith("O,"):
                parts = line.split(",")
                if parts[4] == "N" and parts[6] == "B":
                    orders.add(
                        ((int(parts[1]) - 1) * 255 + int(parts[2]), int(parts[3]))
                    )
            elif line.startswith("Y,"):
                parts = line.split(",")
                if int(parts[5]) > 0:
                    candidates.add((int(parts[1]), int(parts[2])))
    if group == "stress" and not candidates:
        raise ValueError("缺少 R28 B 做 T 买入候选记录")
    windows = upstream(stem, orders, candidates)
    with stem.with_suffix(".csv").open() as f:
        quiet = no_trade(csv.DictReader(f), seed)
    if historical:
        verify_r29(root, group, windows, shadow)
    if len(opening) != 125:
        raise ValueError(f"首日机构快照不完整 {tags}")
    if group == "stress":
        # R28 B 的独立复现没有 B30，用 I 名册与 W30、V30、P29 交叉核验。
        roster = {owner: None for _, owner in opening}
    attendance = participation(
        roster, {o for o, _ in current}, profiles, {o for _, _, o in prices}
    )
    if (
        not prices
        or prices.keys() != decisions.keys()
        or set(i for i, _ in reports) != set(range(5))
        or set(Counter((t, o) for t, _, o in prices).values()) != {5}
    ):
        raise ValueError(f"观测不完整 {tags} {profiles}")
    bins = defaultdict(Counter)
    examples = {}
    ranges = defaultdict(set)
    for (tick, i, o), (style, price, actual, projected, item) in prices.items():
        scopes = ["all"]
        if ((tick - 1) // 255, i) in quiet:
            scopes.append("no_trade")
        if (tick, i) in windows:
            scopes.append("upstream")
        record = decisions[tick, i, o]
        extra = review_counts(record, style, item["status"])
        if actual is not None:
            ranges[o, i].add((item["low"], item["high"]))
            now = (tick, price, item["low"], item["high"], actual, record[1])
            crossing = compare(previous.get((o, i)), now, record[3])
            previous[o, i] = now
            extra.update(edge_counts(crossing))
            if crossing:
                crossings.append(
                    dict(**tags, code=CODES[i], owner=o, style=style, **crossing)
                )
            margin = margins(price, item["low"], item["high"])
        else:
            previous.pop((o, i), None)
        for scope in scopes:
            for which in ("all", CODES[i], style):
                c = bins[scope, which]
                count_signal(c, actual)
                c[item["status"]] += 1
                if extra:
                    c.update(extra)
                if actual is not None:
                    c.update(margin)
                    c["mapped_floor"] += int(projected == -10_000)
                    c["mapped_positive"] += int(projected > 0)
                    c["escaped"] += int(actual == -10_000 and projected > -10_000)
                    c["interval"] += int(item["low"] <= price <= item["high"])
            if seed == 2001 and actual is not None:
                key = (scope, i, style)
                if key not in examples:
                    mid = rhe(item["low"] + item["high"], 2)
                    examples[key] = dict(
                        **tags,
                        scope=scope,
                        tick=tick,
                        style=style,
                        **item,
                        current=price,
                        mid=mid,
                        relative_bp=rhe((mid - price) * 10_000, price),
                        score=actual,
                        mapped=projected,
                    )
    rows = []
    for (scope, which), c in sorted(bins.items()):
        stats = report(c)
        if stats["valid"] != c["valid"]:
            raise ValueError(f"分母不一致 {scope} {which}")
        rows.append(
            dict(
                **tags,
                scope=scope,
                item=which,
                **stats,
                interval=c["interval"],
                upper_one_cent_floor=c["upper_one_cent_floor"],
                lower_one_cent_ceiling=c["lower_one_cent_ceiling"],
                past_high_20=c["past_high_20"],
                past_low_20=c["past_low_20"],
                changed_unit_floor=c["mapped_floor"],
                changed_unit_positive=c["mapped_positive"],
                escaped_floor=c["escaped"],
                disabled=c["MethodDisabled"],
                nonpositive_profit=c["NonPositiveNetIncome"],
                nonpositive_value=c["NonPositiveValuationEstimate"],
                no_growth=c["GrowthPriorUnavailable"],
                **{k: c[k] for k in EXTRA},
            )
        )
    metadata = dict(
        **tags,
        valuations=read_count,
        **attendance,
        windows=len(windows),
        no_trade_days=len(quiet),
        series=len(ranges),
        revised=sum(len(values) > 1 for values in ranges.values()),
    )
    return rows, list(examples.values()), metadata, reports, crossings


def main(root, out, groups):
    jobs = [
        (root, g, a, seed)
        for g in groups
        for a in (16, 316)
        for seed in ([2001] if g == "stress" else [2001, 503])
    ]
    rows, examples, totals, source = [], [], [], {}
    with ProcessPoolExecutor(len(jobs)) as pool:
        for batch, samples, meta, reports, _ in pool.map(run, jobs):
            rows.extend(batch)
            examples.extend(samples)
            totals.append(meta)
            for key, v in reports.items():
                k = meta["seed"], *key
                if source.setdefault(k, v) != v:
                    raise ValueError(f"两档财报内容不一致 {k}")
    out.mkdir()
    write(out / "signals.csv", rows)
    write(out / "examples.csv", examples)
    write(out / "coverage.csv", totals)
    write(
        out / "financials.csv",
        [
            dict(
                seed=s,
                code=CODES[i],
                period_id=k,
                published=v["published_at"]["date"],
                shares=SHARES[i],
                **{
                    x: cents(v[x])
                    for x in (
                        "revenue",
                        "net_income_to_parent",
                        "operating_cf",
                        "investing_cf",
                        "financing_cf",
                    )
                },
            )
            for (s, i, k), v in sorted(source.items())
        ],
    )
    for r in rows:
        if r["item"] == "all":
            print(r)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
