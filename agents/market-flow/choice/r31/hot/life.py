"""R31 游资。按实际策略观察复算门槛，按委托跟踪成交，按账户复原库存。"""

from collections import namedtuple, Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import json
from pathlib import Path
import sys

SEEDS = (7, 13, 89, 503, 2001, 2004, 2018)
OWNERS = range(526, 532)
CODES = ("000812", "002156", "300260", "600101", "600610")
View = namedtuple(
    "View",
    "n first prev last highs bid ask bq aq px upper lower cap floor vol imbalance strength held free cost locked pending orders",
)
Profile = namedtuple(
    "Profile", "style lookback threshold confirm size cash reserved nops"
)


def check(value, *reason):
    if not value:
        raise ValueError(reason)


def signal(style, v, confirm, threshold=0.03):
    """仅归类到已命中信号，后续包括库存、资金和挂单限制。救援需再看实际买入方向。"""
    check(style in ("Momentum", "Reversal"), style)
    if v.n < 2:
        return "short"
    change = (v.last - v.first) / v.first
    if abs(change) <= threshold:
        return "flat"
    if (style == "Reversal" or change > 0) and v.vol < confirm:
        return "volume"
    if style == "Reversal":
        if change < 0:
            if v.imbalance >= 0.50:
                return "book"
            if (
                not v.bid
                and (v.ask == v.lower or v.px <= v.lower)
                and v.strength >= 0.30
            ):
                return "lower"
            return "dip"
        if not v.ask and (v.bid == v.upper or v.px >= v.upper) and v.strength >= 0.30:
            if not v.cost or v.cost < 0 or (v.px - v.cost) / v.cost < 0.18:
                return "hold"
        return "take"
    strong = abs(change) >= 1.5 * threshold and v.vol >= max(1.5 * confirm, 1.2)
    if change < 0:
        return "dump" if strong and v.imbalance < -0.15 else "sell"
    if v.imbalance <= -0.50:
        return "book"
    if not v.ask and v.bid == v.upper:
        return "queue"
    if not v.ask and v.px >= v.upper - 1:
        return "no_offer"
    limit = min(v.cap, v.px + (v.last - v.first + v.n - 2) // (v.n - 1))
    return "pulse" if strong and v.imbalance > 0.15 and v.ask <= limit else "follow"


def inventory(held, ready, buy, sell):
    check(held >= ready >= sell >= 0 and buy >= 0, held, ready, buy, sell)
    return held + buy - sell, ready - sell


def seals(states):
    now = False
    starts, ends = [], []
    for minute, state in enumerate(states, 16):
        if state != now:
            (starts if state else ends).append(minute)
            now = state
    return starts, ends


def ticket(owner, tick, stock, side, qty, price):
    check(
        qty > 0 and price > 0 and side in ("Buy", "Sell"),
        owner,
        tick,
        stock,
        side,
        qty,
        price,
    )
    return dict(
        owner=owner,
        tick=tick,
        stock=stock,
        side=side,
        qty=qty,
        price=price,
        remaining=qty,
        active=0,
        passive=0,
        auction=0,
        reason="",
        end=0,
    )


def mark(t, tick, active, qty, price):
    check(
        t["tick"] <= tick
        and not t["reason"]
        and 0 < qty <= t["remaining"]
        and active in ("A", "Buy", "Sell"),
        t,
        tick,
        qty,
    )
    check(
        0 < price <= t["price"] if t["side"] == "Buy" else price >= t["price"], t, price
    )
    field = (
        "auction" if active == "A" else "active" if active == t["side"] else "passive"
    )
    if field == "active":
        check(tick == t["tick"], tick, t)
    t[field] += qty
    t["remaining"] -= qty
    if not t["remaining"]:
        t.update(reason="Filled", end=tick)


def parse_view(line):
    _, tick, o, i, *r = line.strip().split(",")
    v = View(
        *map(int, r[:14]),
        *map(float, r[14:17]),
        int(r[17]),
        int(r[18]),
        int(r[19]) if r[19] else None,
        *map(int, r[20:]),
    )
    check(
        v.held == v.free + v.locked + v.pending
        and 0 <= v.strength <= 1
        and -1 <= v.imbalance <= 1
        and 0 <= v.vol < float("inf"),
        line,
    )
    return (int(tick), int(o), int(i)), v


def history(opening, fills):
    held, ready = opening, opening
    cycles = []
    prev = 0
    start = 0
    for tick, buy, sell in fills:
        check(tick > prev and buy + sell > 0, tick, prev)
        if (prev - 1) // 255 != (tick - 1) // 255:
            ready = held
        if not held and buy:
            start = tick
        held, ready = inventory(held, ready, buy, sell)
        if not held:
            cycles.append((start, tick))
        prev = tick
    if held:
        cycles.append((start, 0))
    return held, cycles


def terminate(t, tick, qty, reason):
    check(
        t["remaining"] == qty > 0 and not t["reason"] and tick >= t["tick"] and reason,
        t,
        tick,
        qty,
        reason,
    )
    t.update(reason=reason, end=tick)


def unique(d, k, v):
    check(k not in d, k)
    d[k] = v


def day(tick):
    return (tick - 1) // 255 + 1


def absolute(d, t):
    check(1 <= d <= 25 and 1 <= t <= 255, d, t)
    return (d - 1) * 255 + t


def parse(path):
    profiles, views, orders, prices = {}, {}, {}, {}
    intents = defaultdict(list)
    reviews = {}
    flow = defaultdict(Counter)
    ids = tuple(f'"account":"{o}"' for o in OWNERS)
    with path.open() as f:
        for line in f:
            if line.startswith("H31,"):
                key, v = parse_view(line)
                unique(views, key, v)
            elif line.startswith("HP31,"):
                _, t, o, s, n, threshold, vol, size, cash, reserved, nops = line.split(
                    ","
                )
                unique(
                    profiles,
                    (int(t), int(o)),
                    Profile(
                        s,
                        int(n),
                        float(threshold),
                        float(vol),
                        *map(int, (size, cash, reserved, nops)),
                    ),
                )
            elif line.startswith("HO31,"):
                _, t, o, i, side, p, q = line.split(",")
                intents[int(t), int(o), int(i)].append((side, int(p), int(q)))
            elif line.startswith("HR31,"):
                _, t, o, i, p = line.split(",")
                unique(reviews, (int(t), int(o), int(i)), int(p))
            elif line.startswith("N31,"):
                _, t, k, _, rp, side, q, _, _ = line.split(",")
                if rp.startswith("Fixed("):
                    unique(prices, int(k), (int(t), side, int(q), int(rp[6:-1])))
            elif line.startswith("F31,") and (
                '"Hot":' in line
                or ('"Terminated":' in line and any(code in line for code in ids))
            ):
                _, d, m, raw = line.split(",", 3)
                t = absolute(int(d), int(m))
                ((kind, row),) = json.loads(raw).items()
                o, i, k, q = (
                    int(row["account"]),
                    row["code"],
                    row["order"],
                    int(row["qty"]),
                )
                if kind == "Submitted":
                    stamp, side, qty, price = prices.pop(k)
                    check(
                        o in OWNERS and (stamp, side, qty) == (t, row["side"], q), line
                    )
                    check(profiles[t, o].style == row["motive"]["Hot"]["style"], line)
                    unique(orders, k, ticket(o, t, i, side, q, price))
                else:
                    check(
                        kind == "Terminated"
                        and (o, i) == (orders[k]["owner"], orders[k]["stock"]),
                        row,
                    )
                    terminate(orders[k], t, q, row["reason"])
            elif line.startswith("O,"):
                z = line.split(",")
                if z[4] == "N" or "H" not in z[5:7]:
                    continue
                t = absolute(int(z[1]), int(z[2]))
                i, q, b, s = int(z[3]), int(z[7]), int(z[8]), int(z[9])
                active = {"B": "Buy", "S": "Sell", "A": "A"}[z[4]]
                for side, o, k in (("Buy", b, int(z[13])), ("Sell", s, int(z[14]))):
                    if o not in OWNERS:
                        continue
                    order = orders[k]
                    check(
                        (order["owner"], order["stock"], order["side"]) == (o, i, side),
                        line,
                    )
                    mark(order, t, active, q, int(z[12]))
                    flow[t, o, i][side] += q
                    if b == s:
                        flow[t, o, i]["self_qty"] += q if side == "Buy" else 0
    check(
        len(views) == 5 * len(profiles)
        and profiles
        and not (set(intents) | set(reviews)) - views.keys(),
        path,
    )
    check(all(r["reason"] for r in orders.values()), "有未对账终态", path)
    for (t, o), p in profiles.items():
        check(sum(len(intents.get((t, o, i), ())) for i in range(5)) == p.nops, t, o)
    return profiles, views, intents, reviews, orders, flow


def strict_day(low, high, touched):
    check(high >= low >= 0, high, low)
    if touched:
        return "limit"
    if not high:
        return "empty"
    check(low > 0, low)
    return "quiet" if 100 * high <= 103 * low else "swing"


def motive(style, sig, side, j):
    if side == "Buy" and sig in ("sell", "dump", "lower") and j == 0:
        return "rescue"
    if (
        j == 1
        and style == "Momentum"
        and (sig, side) in (("pulse", "Buy"), ("dump", "Sell"))
    ):
        return "pad" if side == "Buy" else "cap"
    check(
        j == 0
        and (
            (sig in ("dip", "queue", "pulse", "follow") and side == "Buy")
            or (sig in ("sell", "dump", "take") and side == "Sell")
        ),
        style,
        sig,
        side,
        j,
    )
    return sig


def market(stem):
    with stem.with_suffix(".csv").open() as f:
        bars = list(csv.DictReader(f))
    dates = sorted({r["date"] for r in bars})
    check(len(bars) == 125 and len(dates) == 25, stem)
    rows = {}
    for r in bars:
        d, i = dates.index(r["date"]) + 1, CODES.index(r["code"])
        regime = (
            "empty"
            if int(r["qty"]) == 0
            else strict_day(
                int(r["low"]),
                int(r["high"]),
                int(r["upper_qty"]) + int(r["lower_qty"]) > 0,
            )
        )
        unique(
            rows,
            (d, i),
            dict(
                date=r["date"],
                regime=regime,
                upper=int(r["upper"]),
                sealed=int(r["sealed_ticks"]),
                reopened=int(r["reopened"]),
                post_seal=int(r["upper_hot"]),
                qty=int(r["qty"]),
            ),
        )
    flags = defaultdict(list)
    with stem.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            t = int(r["tick"])
            if 16 <= t <= 252:
                k = int(r["day"]), CODES.index(r["code"])
                check(t == len(flags[k]) + 16, stem, r)
                flags[k].append(r["bid"] == str(rows[k]["upper"]) and not r["ask"])
    for key, r in rows.items():
        ticks = flags[key]
        check(len(ticks) == 237 and sum(ticks) == r["sealed"], stem, key)
        starts, breaks = seals(ticks)
        r.update(starts=starts, breaks=breaks)
    return rows


def roster(path):
    positions, cash = {}, {}
    with path.open() as f:
        for line in f:
            if not line.startswith("I,0,") or ",Hot," not in line:
                continue
            _, _, c, i, _, o, _, _, held, amount, *_ = line.split(",")
            o, i = int(o), int(i)
            check(
                o in OWNERS
                and CODES[i] == c
                and cash.setdefault(o, int(amount)) == int(amount),
                line,
            )
            unique(positions, (o, i), int(held))
    check(len(positions) == 30, path)
    return positions, cash


def write(path, rows):
    check(rows, path)
    keys = list(dict.fromkeys(k for r in rows for k in r))
    with path.open("x") as f:
        w = csv.DictWriter(f, fieldnames=keys, lineterminator="\n")
        w.writeheader()
        w.writerows(rows)


def study(job):
    root, out, version, arm, seed = job
    key = Path(f"arm-{arm}/{seed}")
    opening, cash = roster((root / "roster" / key).with_suffix(".log"))
    stem = root / version / key
    market_days = market(stem)
    profiles, views, intents, reviews, orders, flow = parse(stem.with_suffix(".log"))
    ident = dict(arm=arm, seed=seed)
    people = {}
    for (_, o), p in profiles.items():
        check(
            p[:5] == people.setdefault(o, p[:5])
            and p.threshold == 0.03
            and p.lookback == 20,
            o,
            p,
        )
    check(len(people) == 6 and len(profiles) * 5 == len(views), seed)
    stats = defaultdict(Counter)
    ledger = []
    signals = {}
    latest = {}
    for k, v in sorted(views.items()):
        t, o, i = k
        p = profiles[t, o]
        d = day(t)
        sig = signal(p.style, v, p.confirm, p.threshold)
        signals[k] = sig
        n = stats[d, o, i]
        n["seen"] += 1
        n["signal_" + sig] += 1
        n["reviews"] += int(k in reviews)
        n["unconfirmed"] += int(
            v.n >= 2 and abs((v.last - v.first) / v.first) <= p.threshold
        )
        n["peak_pending"] = max(n["peak_pending"], v.orders)
        n["peak_locked"] = max(n["peak_locked"], v.locked)
        n["watches_up"] += int(v.bid == v.upper and not v.ask)
        n["watches_down"] += int(v.ask == v.lower and not v.bid)
        if sig == "queue":
            n["queue_full"] += int(v.strength >= 1)
        for j, (side, px, q) in enumerate(intents.get(k, ())):
            why = motive(p.style, sig, side, j)
            n["proposals"] += 1
            n["plan_" + why] += 1
            if p.style == "Reversal" and why == "dip":
                n["dip_standing"] += int(v.orders > 0)
                n["dip_budget"] += int(q == p.size // 300 * 100)
                n["dip_held"] += int(v.held >= 2 * p.size)
            if j == 0:
                old = latest.get((o, i))
                if old and day(old[0]) == d:
                    n["flip"] += int(old[1] != side)
                    n["rapid_flip"] += int(old[1] != side and t - old[0] <= 2)
                    n["repeat"] += int(old[1:] == (side, px, q) and v.orders > 0)
                latest[o, i] = (t, side, px, q)
        if sig not in ("short", "flat") or k in intents:
            ledger.append(
                dict(
                    tick=t,
                    owner=o,
                    code=CODES[i],
                    style=p.style,
                    cash=p.cash,
                    size=p.size,
                    confirm=p.confirm,
                    signal=sig,
                    **v._asdict(),
                    proposal=str(intents.get(k, ())),
                    review=reviews.get(k, ""),
                )
            )
    lots = defaultdict(list)
    for (tick, o, i), r in sorted(flow.items()):
        lots[o, i].append((tick, r["Buy"], r["Sell"]))
        n = stats[day(tick), o, i]
        n["buy"] += r["Buy"]
        n["sell"] += r["Sell"]
        n["self_qty"] += r["self_qty"]
    episodes = []
    for (o, i), held in opening.items():
        items = lots[o, i]
        final, cycles = history(held, items)
        for start, end in cycles:
            episodes.append(
                dict(
                    **ident,
                    owner=o,
                    code=CODES[i],
                    style=people[o][0],
                    start=start,
                    end=end,
                    held_days=day(end or 6375) - (day(start) if start else 1),
                    initial=int(not start),
                    terminal=int(not end),
                )
            )
            if start:
                stats[day(start), o, i]["entries"] += 1
            if end:
                stats[day(end), o, i]["exits"] += 1
        for d in range(1, 26):
            n = stats[d, o, i]
            n["open"] = held
            held, _ = inventory(held, held, n["buy"], n["sell"])
            n["close"] = held
        check(held == final, o, i)
    # 观察在当拍撮合前。每个可见仓位都与此前真实成交腿相符。
    events = sorted(set(views) | set(flow))
    holdings = opening.copy()
    for k in events:
        t, o, i = k
        if k in views:
            check(holdings[o, i] == views[k].held, k, views[k], holdings[o, i])
        if k in flow:
            holdings[o, i] += flow[k]["Buy"] - flow[k]["Sell"]
    proposals = {k: list(enumerate(v)) for k, v in intents.items()}
    for order, r in orders.items():
        t, o, i = r["tick"], r["owner"], r["stock"]
        d = day(t)
        n = stats[d, o, i]
        k = t, o, i
        side = r["side"]
        j, op = proposals[k].pop(0)
        check(op[0] == side and op[2] == r["qty"], order, r, op)
        why = motive(people[o][0], signals[k], side, j)
        v = views[k]
        n["submitted"] += 1
        n["qty"] += r["qty"]
        n["ordered_" + why] += 1
        n[r["reason"]] += 1
        n["active_" + side] += r["active"]
        n["passive_" + side] += r["passive"]
        n["call_" + side] += r["auction"]
        n["filled_orders"] += int(r["qty"] > r["remaining"])
        n["repriced"] += int(op[1] != r["price"])
        n["filled_" + why] += r["qty"] - r["remaining"]
        n["ahead"] += int(v.orders > 0)
        n["upper_buy"] += int(side == "Buy" and r["price"] == v.upper)
        n["upper_sell"] += int(side == "Sell" and r["price"] == v.upper)
        n["upper_commit"] += int(
            side == "Buy"
            and r["price"] == v.upper
            and r["tick"] % 255 in market_days[d, i]["starts"]
        )
        r.update(
            order=order,
            reason_signal=why,
            code=CODES[i],
            same_book=v.orders,
            bid=v.bid,
            ask=v.ask,
            size=people[o][4],
            held=v.held,
            depth=v.aq if side == "Buy" else v.bq,
        )
    rows = []
    for (d, o, i), n in sorted(stats.items()):
        style, _, _, confirm, size = people[o]
        m = market_days[d, i]
        for side in ("Buy", "Sell"):
            check(
                n[side.lower()]
                == n["active_" + side] + n["passive_" + side] + n["call_" + side],
                d,
                o,
                i,
                n,
            )
        rows.append(
            dict(
                **ident,
                day=d,
                owner=o,
                code=CODES[i],
                style=style,
                size=size,
                confirm=confirm,
                cash=cash[o],
                date=m["date"],
                regime=m["regime"],
                seal=len(m["starts"]),
                unseal=len(m["breaks"]),
                **n,
            )
        )
    folder = out / f"{arm}-{seed}"
    folder.mkdir()
    write(folder / "signals.csv", ledger)
    write(folder / "orders.csv", list(orders.values()))
    write(folder / "positions.csv", episodes)
    write(folder / "days.csv", rows)
    return rows, episodes


def totals(rows, keys):
    groups = defaultdict(Counter)
    fixed = set("arm seed day owner code style size confirm cash date regime".split())
    for r in rows:
        c = groups[tuple(r[k] for k in keys)]
        c["observations_days"] += 1
        c["any"] += int(r.get("submitted", 0) > 0)
        for k, v in r.items():
            if k not in fixed:
                if k.startswith("peak_"):
                    c[k] = max(c[k], v)
                else:
                    c[k] += v
    return [dict(zip(keys, k, strict=True), **v) for k, v in sorted(groups.items())]


def main(root, out, version):
    out.mkdir()
    print("14 路游资逐户观察与实成交叉复核", flush=True)
    with ProcessPoolExecutor(14) as pool:
        results = list(
            pool.map(
                study, [(root, out, version, a, s) for a in (16, 316) for s in SEEDS]
            )
        )
    rows = [r for table, _ in results for r in table]
    episodes = [r for _, table in results for r in table]
    check(len(rows) == 14 * 25 * 6 * 5, len(rows))
    write(out / "all.csv", rows)
    write(out / "by-style.csv", totals(rows, ["arm", "style"]))
    write(out / "by-regime.csv", totals(rows, ["arm", "style", "regime"]))
    write(out / "by-owner.csv", totals(rows, ["arm", "seed", "owner", "style"]))
    write(out / "episodes.csv", episodes)
    print(len(rows), len(episodes), "完成", flush=True)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3])
