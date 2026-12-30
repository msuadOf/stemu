"""R35 从实际观察、限价、订单送达和逐笔成交重建所有连续竞价无量分钟。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from statistics import median

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r31/retail"))
from retail import CODES, SEEDS, PATIENT, parse, check, cross, day, stamp, write  # noqa: E402

VERSIONS = ("base", "bp_offset", "retail_2x", "combo")
STAGES = "idle keep cancel unavailable failed invalid size wait no_other cage cost reference cross".split()
SUBMITTED = "wait no_other cage cost reference cross".split()
ROLES = "retail institution hot".split()
KEYS = [
    *ROLES,
    "original",
    "original_want",
    "switched",
    "initial_buy",
    "initial_sell",
    "initial_idle",
    "initial_reversed",
    "want_buy",
    "want_sell",
    *STAGES,
    "one_cent_guard",
    "any_reference",
    "any_failed",
    "any_cost",
    "RB",
    "RS",
    "TB",
    "TS",
    "PB",
    "PS",
    "HB",
    "HS",
    "wait_later",
    "failed_up",
    "failed_down",
    "failed_up_profit",
    "end_up",
    "end_down",
    "retail_orders",
    "institution_orders",
    "hot_orders",
    "buy",
    "sell",
    "one",
    "far",
    "empty",
    "later_filled",
    "later_shares",
]
FLAGS = "both penny no_buy no_sell none_arrived no_retail no_institution no_hot no_target no_new two_sides one_side guard_min wait_min pending_min fail_min".split()


def span(t):
    return 16 <= stamp(t) <= 252


def total_runs(ticks):
    runs = []
    last = 0
    for t in ticks:
        check(t > last and span(t), t, last)
        if t != last + 1 or stamp(t) == 136:
            runs.append(0)
        runs[-1] += 1
        last = t
    return runs


def add_observer(who, t, i, o):
    prior = who.get((t, i), 0)
    bit = 1 << o
    check(not prior & bit, t, i, o)
    who[t, i] = prior | bit


def distance(side, price, bid, ask):
    check(
        side in ("Buy", "Sell") and price > 0 and min(bid, ask) >= 0,
        side,
        price,
        bid,
        ask,
    )
    return (
        (ask - price if ask else None)
        if side == "Buy"
        else (price - bid if bid else None)
    )


def order_stage(side, price, bid, ask, rejection=None):
    gap = distance(side, price, bid, ask)
    if rejection is not None:
        check(rejection == "PriceCageExceeded", rejection)
        return "rejected"
    check(gap is None or gap > 0, side, price, bid, ask)
    return "empty" if gap is None else "one" if gap == 1 else "far"


def decision_guard(r):
    # 保留同一意图中的报价反事实，即使旧单复核或数量约束优先阻止了申报。
    if not r.want or not r.anchor:
        return ""
    if not r.take and not r.quote:
        return "failed"
    if not r.take or not cross(r, r.quote) or r.reason not in PATIENT:
        return ""
    guard = (
        min(r.quote, r.anchor + r.budget)
        if r.want > 0
        else max(r.quote, r.anchor - r.budget)
    )
    cost = r.cost if r.want < 0 and r.reason in ("TakeProfit", "BreakEvenRelief") else 0
    check(not r.limit or r.limit == max(guard, cost), r)
    if cost > r.bid:
        return "cost"
    return "" if cross(r, guard) else "reference"


def order_role(o, plan):
    check(1 <= o <= 531, o)
    if o <= 500:
        return "R"
    if o > 525:
        return "H"
    return "T" if plan is None else "P"


def density(base, denser):
    check(
        base["minutes"] == denser["minutes"] > 0 and base["all_retail"] > 0,
        base,
        denser,
    )
    result = dict(arrival_ratio=round(denser["all_retail"] / base["all_retail"], 4))
    for prefix, c in (("original", base), ("dense", denser)):
        result[prefix + "_visits_per_minute"] = round(c["all_retail"] / c["minutes"], 4)
        result[prefix + "_idle_pct"] = round(
            100 * (1 - c["active_arrivals"] / c["all_retail"]), 4
        )
        result[prefix + "_orders_per_minute"] = round(
            c["retail_sent"] / c["minutes"], 4
        )
        for field in ("attended", "with_target", "with_new"):
            result[prefix + "_" + field + "_pct"] = round(
                100 * c[field] / c["minutes"], 4
            )
    return result


def classify(r):
    # 先按实际进入的分支归属。旧单复核即使也算了参考价，不能重复计作新单被保护。
    if not r.want:
        return "idle"
    if r.pending:
        return "cancel" if r.cancel else "keep"
    if not r.eligible:
        return "unavailable"
    check(r.anchor > 0 and r.budget > 0, r)
    if not r.quote:
        check(not r.intents and not r.limit and not r.take, r)
        return "failed"
    if not r.limit:
        check(not r.intents, r)
        return "invalid"
    if not r.intents:
        return "size"
    if not r.take:
        check(not cross(r, r.quote) and not cross(r, r.limit), r)
        return "wait"
    if not (r.ask if r.want > 0 else r.bid):
        return "no_other"
    if not cross(r, r.quote):
        check(not cross(r, r.limit), r)
        return "cage"
    guard = decision_guard(r)
    if guard:
        return guard
    check(cross(r, r.limit), r)
    return "cross"


def sealed(bid, ask, lower, upper):
    check(
        0 < lower < upper
        and (not bid or lower <= bid <= upper)
        and (not ask or lower <= ask <= upper),
        bid,
        ask,
        lower,
        upper,
    )
    if bid == upper and not ask:
        return "up"
    if ask == lower and not bid:
        return "down"
    return ""


def read_minutes(stem):
    limits = {}
    with stem.with_suffix(".csv").open() as f:
        for r in csv.DictReader(f):
            k = r["date"], r["code"]
            check(k not in limits, k)
            limits[k] = int(r["lower"]), int(r["upper"])
    check(len(limits) == 125, stem)
    minutes = {}
    with stem.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            d, p = int(r["day"]), int(r["tick"])
            check(1 <= d <= 25 and 1 <= p <= 255, r)
            t = (d - 1) * 255 + p
            if not span(t):
                continue
            key = t, CODES.index(r["code"])
            qty, bid, ask = int(r["qty"]), int(r["bid"] or 0), int(r["ask"] or 0)
            check(
                key not in minutes
                and min(qty, bid, ask) >= 0
                and (not bid or not ask or ask > bid),
                r,
            )
            low, high = limits[r["date"], r["code"]]
            minutes[key] = dict(
                qty=qty,
                bid=bid,
                ask=ask,
                lower=low,
                upper=high,
                seal=sealed(bid, ask, low, high),
            )
    check(len(minutes) == 25 * 237 * 5, stem, len(minutes))
    return minutes


def read(stem):
    minutes = read_minutes(stem)
    zero = {k: Counter() for k, r in minutes.items() if not r["qty"]}
    # 机构和游资共用同一户的多种策略。每户每拍每股只认一次观察。
    observers = {}
    retail = {}
    transition = {}
    attended, with_target, with_new = set(), set(), set()
    quotes = {}
    orders = {}
    roles = {}
    arrivals = {}
    rejected = {}
    aborted = set()
    pending_by_owner = Counter()
    submitted = Counter()
    fills = Counter()
    events = Counter()
    totals = Counter()
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith(("P29,", "H31,")):
                tag, t, a, b, _ = line.split(",", 4)
                t = int(t)
                if not span(t):
                    continue
                if tag == "H31":
                    o, i = int(a), int(b)
                    check(526 <= o <= 531, line)
                    role = "hot"
                else:
                    i, o = int(a), int(b)
                    check(501 <= o <= 525, line)
                    role = "institution"
                add_observer(observers, t, i, o)
                totals[role] += 1
                if (t, i) in zero:
                    zero[t, i][role] += 1
            elif line.startswith("R31,"):
                _, raw, _ = line.split(",", 2)
                t = int(raw)
                if not span(t):
                    continue
                r = parse(line)
                owner = t, r.owner
                k = t, r.code
                check(owner not in retail, owner)
                retail[owner] = (r.code, r.intents)
                totals["retail"] += 1
                totals["active_arrivals"] += int(bool(r.want))
                totals["retail_sent"] += r.intents
                attended.add(k)
                if r.want:
                    with_target.add(k)
                if r.intents:
                    with_new.add(k)
                if (t, r.orig) in zero:
                    c = zero[t, r.orig]
                    c["original"] += 1
                    c["original_want"] += int(bool(r.delta))
                    c["switched"] += int(r.code != r.orig)
                if k not in zero:
                    continue
                c = zero[k]
                c["retail"] += 1
                c[
                    "initial_buy"
                    if r.delta > 0
                    else "initial_sell"
                    if r.delta < 0
                    else "initial_idle"
                ] += 1
                c["initial_reversed"] += int(r.orig == r.code and r.want * r.delta < 0)
                if r.want:
                    c["want_buy" if r.want > 0 else "want_sell"] += 1
                guard = decision_guard(r)
                if guard:
                    c["any_" + guard] += 1
                stage = classify(r)
                c[stage] += 1
                if stage == "failed":
                    book = minutes[k]
                    at = sealed(r.bid, r.ask, book["lower"], book["upper"])
                    if at == "up" and r.want < 0:
                        c["failed_up"] += 1
                        c["failed_up_profit"] += int(r.reason == "TakeProfit")
                    if at == "down" and r.want > 0:
                        c["failed_down"] += 1
                if stage == "reference" and r.budget == 1:
                    c["one_cent_guard"] += 1
                if r.intents:
                    quotes[owner] = r
            elif line.startswith("N31,"):
                _, t, oid, phase, raw, side, q, b, a = line.split(",")
                if phase != "Continuous":
                    continue
                t, oid = int(t), int(oid)
                k = t, oid >> 32
                if k not in zero:
                    continue
                check(
                    raw.startswith("Fixed(")
                    and raw.endswith(")")
                    and oid not in arrivals,
                    line,
                )
                arrivals[oid] = (t, int(raw[6:-1]), side, int(q), int(b), int(a))
            elif line.startswith("J31,"):
                _, oid, reason = line.strip().split(",")
                oid = int(oid)
                if oid in arrivals:
                    check(oid not in rejected, oid)
                    rejected[oid] = reason
            elif line.startswith("F31,"):
                _, d, p, raw = line.split(",", 3)
                t = (int(d) - 1) * 255 + int(p)
                ((kind, x),) = json.loads(raw).items()
                i = x["code"]
                k = t, i
                q = int(x["qty"])
                if kind == "Execution":
                    if span(t):
                        fills[k] += q
                    for leg in ("maker", "taker"):
                        oid = x[leg]
                        if oid in orders:
                            check(t > orders[oid][0] and i == oid >> 32, t, x)
                            transition[oid] += q
                    continue
                if kind == "Terminated":
                    if x["reason"] == "Aborted":
                        aborted.add(x["order"])
                    continue
                check(kind == "Submitted", line)
                if not span(t):
                    continue
                o, oid = int(x["account"]), x["order"]
                if o <= 500:
                    pending_by_owner[t, o, i] += 1
                if k not in zero:
                    continue
                check(oid not in orders and i == oid >> 32, line)
                orders[oid] = (t, o, x["side"], q)
                roles[oid] = order_role(o, x["plan"])
                transition[oid] = 0
            elif line.startswith("O,"):
                cells = line.split(",")
                d, p, i = map(int, cells[1:4])
                t = (d - 1) * 255 + p
                if not span(t):
                    continue
                k = t, i
                if cells[4] == "N":
                    if k in zero:
                        submitted[
                            t, i, int(cells[8]), cells[5], cells[6], int(cells[7])
                        ] += 1
                else:
                    check(cells[4] in ("B", "S"), line)
                    events[k] += int(cells[7])
    check(all(totals[r] > 0 for r in ROLES) and orders.keys() == arrivals.keys(), stem)
    for k, r in minutes.items():
        check(fills[k] == events[k] == r["qty"], stem, k, r, fills[k], events[k])
    for (t, o), (i, n) in retail.items():
        check(pending_by_owner.pop((t, o, i), 0) == n, t, o, i, n)
    check(not pending_by_owner, stem)
    for oid, (t, o, side, q) in orders.items():
        i = oid >> 32
        c = zero[t, i]
        at, px, arr_side, arr_qty, bid, ask = arrivals[oid]
        check((at, arr_side, arr_qty) == (t, side, q), oid, arrivals[oid])
        key = t, i, o, roles[oid], side[0], q
        c[roles[oid] + side[0]] += 1
        submitted[key] -= 1
        check(submitted[key] >= 0, key)
        if oid in rejected:
            check(oid in aborted and not transition[oid], oid)
        c[order_stage(side, px, bid, ask, rejected.get(oid))] += 1
        c["buy" if side == "Buy" else "sell"] += 1
        if o <= 500:
            r = quotes[t, o]
            check(
                (r.want > 0) == (side == "Buy") and (px == r.limit or r.intents > 1),
                oid,
                r,
            )
            c["retail_orders"] += 1
            check(0 <= transition[oid] <= q, oid, q, transition[oid])
            c["later_filled"] += int(transition[oid] > 0)
            c["wait_later"] += int(transition[oid] > 0 and not r.take)
            c["later_shares"] += transition[oid]
        else:
            check(observers.get((t, i), 0) & (1 << o), t, i, o)
            c["institution_orders" if o <= 525 else "hot_orders"] += 1
    check(not any(submitted.values()), stem)
    totals.update(
        attended=len(attended), with_new=len(with_new), with_target=len(with_target)
    )
    check(with_new <= with_target <= attended, stem)
    # 在该夹具下每次机构、游资观察都覆盖五股，缺行会使到达统计产生系统偏差。
    for t, i in minutes:
        check(observers.get((t, i), 0) == observers.get((t, 0), 0), stem, t, i)
    return minutes, zero, totals


def flags(c, bid, ask):
    check(c["retail"] == sum(c[k] for k in STAGES), c)
    check(c["retail"] == c["idle"] + c["want_buy"] + c["want_sell"], c)
    check(
        c["buy"] + c["sell"]
        == c["one"] + c["empty"] + c["far"] + c["rejected"]
        == sum(c[k + "_orders"] for k in ROLES),
        c,
    )
    check(sum(c[k] for k in SUBMITTED) <= c["retail_orders"], c)
    return dict(
        both=int(bool(bid and ask)),
        penny=int(bool(bid and ask - bid == 1)),
        no_buy=int(not bid),
        no_sell=int(not ask),
        none_arrived=int(not any(c[k] for k in ROLES)),
        no_retail=int(not c["retail"]),
        no_institution=int(not c["institution"]),
        no_hot=int(not c["hot"]),
        no_target=int(not c["want_buy"] and not c["want_sell"]),
        no_new=int(not c["buy"] and not c["sell"]),
        two_sides=int(bool(c["buy"] and c["sell"])),
        one_side=int(bool(c["buy"]) != bool(c["sell"])),
        guard_min=int(c["reference"] > 0),
        wait_min=int(c["wait"] > 0),
        pending_min=int(bool(c["keep"] or c["cancel"])),
        fail_min=int(c["failed"] > 0),
    )


def describe(values):
    check(values, "缺少分布")
    data = sorted(values)
    return dict(
        n=len(data),
        avg=round(sum(data) / len(data), 4),
        p50=median(data),
        p90=data[(9 * len(data) - 1) // 10],
        maximum=data[-1],
    )


def process(job):
    root, out, v, a, s = job
    stem = root / v / f"arm-{a}" / str(s)
    minutes, zero, totals = read(stem)
    summary = Counter()
    per_code = defaultdict(Counter)
    lengths = defaultdict(list)
    histograms = defaultdict(Counter)
    metadata = dict(version=v, arm=a, seed=s)
    # 主四组无此配置，保留原始明细格式。开笼后单列已发出但未入簿的申报。
    fields = KEYS + FLAGS + (["rejected"] if v.startswith("cage_") else [])
    with (out / f"{v}-{a}-{s}.csv").open("x") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["day", "tick", "code", "bid", "ask", *fields])
        for (t, i), c in sorted(zero.items()):
            code = CODES[i]
            a_min = minutes[t, i]
            bid, ask = a_min["bid"], a_min["ask"]
            lengths[i].append(t)
            if a_min["seal"]:
                c["end_" + a_min["seal"]] += 1
            c.update(flags(c, bid, ask))
            w.writerow([day(t), stamp(t), code, bid, ask, *(c[k] for k in fields)])
            for role in ROLES:
                histograms[role][c[role]] += 1
            summary.update(c)
            per_code[i].update(c)
    for i, values in lengths.items():
        check(i in range(5), i)
        histograms["runs"].update(total_runs(values))
    check(sum(n * v for n, v in histograms["runs"].items()) == len(zero), stem)
    check(not summary["rejected"] or "rejected" in fields, stem)
    summary["zero"] = len(zero)
    summary["minutes"] = len(minutes)
    summary["seal_minutes"] = sum(bool(r["seal"]) for r in minutes.values())
    for role in ROLES:
        summary["all_" + role] = totals[role]
    summary.update(
        {
            k: totals[k]
            for k in (
                "active_arrivals",
                "retail_sent",
                "attended",
                "with_target",
                "with_new",
            )
        }
    )
    codes = []
    for i, name in enumerate(CODES):
        c = per_code[i]
        codes.append(
            dict(
                **metadata,
                code=name,
                zero=len(lengths[i]),
                **{k: c[k] for k in KEYS + FLAGS},
            )
        )
    return metadata, summary, histograms, codes


def main(root, out, archive, versions=VERSIONS):
    import itertools

    out.mkdir()
    archive.mkdir()
    jobs = [
        (root, out, v, a, s)
        for v, a, s in itertools.product(versions, (16, 316), SEEDS)
    ]
    print("14 路并行对账", len(jobs), "局", flush=True)
    seeds = []
    codes = []
    combined = defaultdict(Counter)
    dist = defaultdict(Counter)
    columns = [
        "minutes",
        "zero",
        "seal_minutes",
        "all_retail",
        "all_institution",
        "all_hot",
        "active_arrivals",
        "retail_sent",
        "attended",
        "with_target",
        "with_new",
        *KEYS,
        *FLAGS,
    ]
    with ProcessPoolExecutor(14) as pool:
        for m, summary, hist, by_code in pool.map(process, jobs):
            v, a = m["version"], m["arm"]
            seeds.append(dict(**m, **{k: summary[k] for k in columns}))
            combined[v, a].update(summary)
            codes.extend(by_code)
            for role, values in hist.items():
                dist[v, a, role].update(values)
    write(archive, "seeds.csv", seeds)
    write(archive, "stocks.csv", codes)
    totals = []
    for (v, a), c in combined.items():
        check(
            c["minutes"] == 207375
            and c["zero"] == c["no_new"] + c["one_side"] + c["two_sides"],
            v,
            a,
            c,
        )
        totals.append(
            dict(
                version=v,
                arm=a,
                percent=round(c["zero"] / c["minutes"] * 100, 4),
                unsealed_zero_pct=round(
                    (c["zero"] - c["end_up"] - c["end_down"])
                    / (c["minutes"] - c["seal_minutes"])
                    * 100,
                    4,
                ),
                **{k: c[k] for k in columns},
            )
        )
    write(archive, "totals.csv", totals)
    rates = []
    for a in (16, 316):
        for x, y in (("base", "retail_2x"), ("bp_offset", "combo")):
            rates.append(
                dict(
                    arm=a,
                    parent=x,
                    version=y,
                    **density(combined[x, a], combined[y, a]),
                )
            )
    write(archive, "density.csv", rates)
    distributions = []
    buckets = []
    for (v, a, name), hist in dist.items():
        m = dict(version=v, arm=a, field=name)
        distributions.append(dict(**m, **describe(list(hist.elements()))))
        for value, count in sorted(hist.items()):
            buckets.append(dict(**m, value=value, count=count))
    write(archive, "distribution.csv", distributions)
    write(archive, "histogram.csv", buckets)
    print("全部对账通过", flush=True)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
