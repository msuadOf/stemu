"""限定 R38 的 500 散户、25 日、255 拍夹具。逐单复核开盘集合，不混入第 11 拍起的申报。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path
from statistics import median

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r31/retail"))
from retail import CODES, check, write, day, stamp  # noqa: E402


def gap_bp(prev, opening):
    return None if opening is None else 10000 * (opening - prev) / prev


def band(price, lower, prev):
    if price is None:
        return "market"
    if price == lower:
        return "floor"
    if price < prev:
        return "below"
    return "flat" if price == prev else "above"


def limit(raw, row):
    if raw == "Market":
        return None
    if raw in ("Highest", "Lowest"):
        return row["upper" if raw == "Highest" else "lower"]
    check(raw.startswith("Fixed(") and raw.endswith(")"), raw)
    return int(raw[6:-1])


def scan(lines, days):
    arrivals, orders, rejected = {}, {}, set()
    total = Counter()
    for line in lines:
        if line.startswith("N31,") and ",CallAuction," in line:
            _, t, oid, _, raw, side, qty, _, _ = line.split(",")
            t, oid = int(t), int(oid)
            if stamp(t) <= 10:
                check(oid not in arrivals, t, oid)
                arrivals[oid] = day(t), stamp(t), side, int(qty), raw
        elif line.startswith("J31,"):
            oid = int(line.split(",", 2)[1])
            if oid in arrivals:
                rejected.add(oid)
        elif line.startswith("F31,"):
            _, d, t, body = line.split(",", 3)
            d, t = int(d), int(t)
            if t > 10:
                continue
            ((kind, x),) = json.loads(body).items()
            check(0 <= x["code"] < len(CODES), x)
            code, q = CODES[x["code"]], int(x["qty"])
            check(q > 0 and t >= 1, x)
            row = days[d, code]
            if kind == "Execution":
                p = int(x["price_cents"])
                check(t == 10 and x["side"] is None and row["opening"] == p, x)
                for leg, side in [("taker", "Buy"), ("maker", "Sell")]:
                    order = orders[x[leg]]
                    check(
                        (order["day"], order["code"], order["side"], order["state"])
                        == (d, code, side, "accepted"),
                        x,
                        order,
                    )
                    limit_price = order["price"]
                    check(
                        limit_price is not None
                        and (limit_price >= p if side == "Buy" else limit_price <= p),
                        x,
                        order,
                    )
                    order["filled"] += q
                    check(order["filled"] <= order["qty"], x, order)
                total[d, code] += q
                continue
            oid, account = x["order"], int(x["account"])
            if kind == "Terminated":
                order = orders[oid]
                check(
                    (
                        order["day"],
                        order["code"],
                        order["account"],
                        order["qty"],
                        order["filled"],
                        order["state"],
                    )
                    == (d, code, account, q, 0, "accepted")
                    and t >= order["tick"],
                    x,
                )
                why = x["reason"]
                check(
                    why in ("Aborted", "Voluntary", "Reprice")
                    or (isinstance(why, dict) and "RetailReview" in why),
                    x,
                )
                order["state"] = "rejected" if why == "Aborted" else "cancelled"
                continue
            check(
                kind == "Submitted"
                and oid not in orders
                and oid >> 32 == x["code"]
                and 1 <= account <= 531,
                x,
            )
            side = x["side"]
            *route, raw = arrivals[oid]
            check(route == [d, t, side, q] and side in ("Buy", "Sell"), x)
            motive = x["motive"]
            if motive == "InstitutionIntraday":
                role, detail = motive, {}
            else:
                ((role, detail),) = motive.items()
            check(
                role
                in (
                    ["Retail"]
                    if account <= 500
                    else ["InstitutionIntraday", "InstitutionPlan"]
                    if account <= 525
                    else ["Hot"]
                ),
                x,
            )
            price = limit(raw, row)
            orders[oid] = dict(
                day=d,
                code=code,
                order=oid,
                tick=t,
                account=account,
                role=role,
                style=detail.get("style"),
                action=detail.get("action"),
                reason=detail.get("reason"),
                side=side,
                price=price,
                qty=q,
                filled=0,
                state="accepted",
                band=band(price, row["lower"], row["prev"]),
            )
    check(
        arrivals.keys() == orders.keys()
        and rejected == {o for o, v in orders.items() if v["state"] == "rejected"},
        "开盘送达、申报或拒单不一致",
    )
    for order in orders.values():
        if order["state"] != "rejected":
            row = days[order["day"], order["code"]]
            check(
                order["price"] is not None
                and row["lower"] <= order["price"] <= row["upper"],
                order,
            )
    for k, row in days.items():
        check(
            total[k] == row["qty"]
            and (total[k] > 0) == (row["opening"] is not None)
            and total[k] * (row["opening"] or 0) == row["amount"],
            k,
            row,
            total[k],
        )
    return list(orders.values())


def read(job):
    root, batch, version, arm, seed = job
    path = root / version / f"arm-{arm}/{seed}"
    dates = {}
    with path.with_suffix(".csv").open() as file:
        for row in csv.DictReader(file):
            k = row["date"], row["code"]
            check(k not in dates and int(row["seed"]) == seed, k)
            dates[k] = {f: int(row[f]) for f in ("prev", "upper", "lower")}
    days = {}
    with path.with_suffix(".minute").open() as file:
        for line in file:
            if ",10," not in line:
                continue
            d, date, code, t, prev, last, q, amount, *_ = line.split(",")
            if t == "10":
                k = int(d), code
                row = dates.pop((date, code))
                check(k not in days and int(prev) == row["prev"] > 0, k, row)
                days[k] = dict(
                    row,
                    opening=int(last) if int(q) else None,
                    qty=int(q),
                    amount=int(amount),
                )
    check(not dates and days.keys() == set(product(range(1, 26), CODES)), job)
    with path.with_suffix(".log").open() as file:
        orders = scan(file, days)
    return dict(batch=batch, version=version, arm=arm, seed=seed), days, orders


def scopes(code):
    yield "all"
    if code == "300260":
        yield code


def no_trade_reason(live):
    bids = [o["price"] for o in live if o["side"] == "Buy"]
    asks = [o["price"] for o in live if o["side"] == "Sell"]
    if bids and asks:
        check(max(bids) < min(asks), "双边限价可成交，但集合零量", live)
        return "no_cross"
    if bids:
        return "only_buy"
    return "only_sell" if asks else "empty"


def summaries(jobs):
    roles = defaultdict(Counter)
    gaps = defaultdict(list)
    cases = []
    missing = defaultdict(Counter)
    for head, days, orders in jobs:
        key = head["batch"], head["version"], head["arm"]
        seed = head["seed"]
        live = defaultdict(list)
        for order in orders:
            if order["state"] == "accepted":
                live[order["day"], order["code"]].append(order)
        for (d, code), row in days.items():
            bp = gap_bp(row["prev"], row["opening"])
            for scope in scopes(code):
                for sample in ("all", seed):
                    gaps[*key, scope, sample].append((bp, row))
                    if bp is None:
                        missing[*key, scope, sample][
                            no_trade_reason(live[d, code])
                        ] += 1
        for order in orders:
            d, code = order["day"], order["code"]
            row = days[d, code]
            bp = gap_bp(row["prev"], row["opening"])
            deep = bp is not None and bp <= -500
            if deep or (seed == 1397048164 and head["arm"] == 316 and code == "300260"):
                cases.append(
                    dict(
                        head,
                        prev=row["prev"],
                        lower=row["lower"],
                        opening=row["opening"],
                        gap_bp=round(bp, 4) if bp is not None else None,
                        **order,
                    )
                )
            for scope in scopes(code):
                for subset in range(1 + deep):
                    c = roles[*key, scope, subset, order["role"], order["side"]]
                    c["orders"] += 1
                    c["qty"] += order["qty"]
                    c[order["state"]] += 1
                    c[order["band"]] += 1
                    filled = order["filled"]
                    c["traded"] += int(filled > 0)
                    c["filled"] += filled
                    c["filled_" + order["band"]] += filled
                    if order["reason"] == "PositionRisk":
                        c["risk"] += 1
                        c["risk_filled"] += filled
    role_rows = []
    for (batch, version, arm, scope, deep, role, side), c in sorted(roles.items()):
        row = dict(
            batch=batch,
            version=version,
            arm=arm,
            scope=scope,
            deep=deep,
            role=role,
            side=side,
        )
        columns = "orders qty accepted cancelled rejected market floor below flat above traded filled filled_market filled_floor filled_below filled_flat filled_above risk risk_filled"
        role_rows.append(dict(row, **{col: c[col] for col in columns.split()}))
    gap_rows = []
    for (batch, version, arm, scope, seed), values in gaps.items():
        px = [v for v, _ in values if v is not None]
        unmatched = missing[batch, version, arm, scope, seed]
        gap_rows.append(
            dict(
                batch=batch,
                version=version,
                arm=arm,
                scope=scope,
                seed=seed,
                days=len(values),
                traded=len(px),
                empty=unmatched["empty"],
                only_buy=unmatched["only_buy"],
                only_sell=unmatched["only_sell"],
                no_cross=unmatched["no_cross"],
                negative=sum(v < 0 for v in px),
                positive=sum(v > 0 for v in px),
                deep=sum(v <= -500 for v in px),
                severe=sum(v <= -1000 for v in px),
                median_bp=round(median(px), 4) if px else None,
                min_bp=round(min(px), 4) if px else None,
                qty=sum(r["qty"] for _, r in values),
                net_cents=sum(
                    r["opening"] - r["prev"] for v, r in values if v is not None
                )
                if scope == "300260" and seed != "all"
                else None,
            )
        )
    return role_rows, gap_rows, cases


def main(root, out):
    jobs = []
    for batch, base, versions in [
        ("main", root, ("wait_budget", "auction_wait", "combo", "auction_reason")),
        ("confirm", root / "confirm", ("combo", "auction_reason")),
    ]:
        seeds = list(map(int, (base / "log/seeds").read_text().split()))
        check(len(seeds) == len(set(seeds)) == 7, seeds)
        jobs.extend(product([base], [batch], versions, [16, 316], seeds))
    print(f"{len(jobs)} 局，14 路复核开盘集合逐笔与分时", flush=True)
    with ProcessPoolExecutor(14) as pool:
        roles, gaps, cases = summaries(pool.map(read, jobs))
    out.mkdir()
    write(out, "roles.csv", roles)
    write(out, "gaps.csv", gaps)
    write(out, "cases.csv", cases)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
