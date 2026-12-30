"""R22 只读风险核对。用实际成交价复核尾部与同向追价，按受理单核对重复段。"""

import argparse
import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from dataclasses import dataclass, field
from itertools import groupby
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r20.charts import gallery as g  # noqa: E402
from r20.metrics.metrics import ARMS, comparison, cv, quantile, ratio, write  # noqa: E402
from r20.probe.plans import Snapshot  # noqa: E402

SIDES = {"B": "buy", "S": "sell"}
FIELDS = (
    "trend ticks qty sync follow chase chase_qty chase_sync renew renew_chase".split()
)


@dataclass(slots=True)
class Order:
    day: int
    tick: int
    stock: int
    owner: int
    side: str
    qty: int
    plan: int | None = None
    active: list = field(default_factory=list)
    filled: int = 0
    serial: int | None = None


def tails(returns):
    traded = [r for r in returns if r is not None]
    return dict(
        days=len(returns),
        no_trade=len(returns) - len(traded),
        abs_p95_bp=quantile([abs(r) for r in traded], 95),
        p05_bp=quantile(traded, 5),
        p95_bp=quantile(traded, 95),
        abs_p95_all_bp=quantile([0 if r is None else abs(r) for r in returns], 95),
    )


def verify_day(chart, bar, fills):
    """核对包含集合竞价的全部逐笔价格和数量。无成交股票日不伪造收盘成交。"""
    prices = []
    at_limits = Counter()
    if not fills.keys() <= {p[0] for p in chart["pts"]}:
        raise ValueError("成交出现在无效交易时段")
    for t, last, _, qty, _, _, buy, sell in chart["pts"]:
        volume = Counter()
        for price, q, role in fills.get(t, ()):
            if not bar["lower"] <= price <= bar["upper"] or (role == "A") != (
                t in (10, 255)
            ):
                raise ValueError(f"成交价或集合阶段不符 {t}")
            volume[role] += q
            at_limits[price] += q
            prices.append(price)
        if (sum(volume.values()), volume["B"], volume["S"]) != (qty, buy, sell) or (
            qty and prices[-1] != last
        ):
            raise ValueError(f"逐笔与分时成交量、主动方向或末价不符 {t}")
    for bound in ("upper", "lower"):
        if at_limits[bar[bound]] != bar[bound + "_qty"]:
            raise ValueError(f"触板成交量不符 {bound}")
    if sum(at_limits.values()) != chart["qty"]:
        raise ValueError("全天成交量不符")
    if not prices:
        return None
    if (min(prices), max(prices), prices[-1]) != (
        bar["low"],
        bar["high"],
        chart["close"],
    ):
        raise ValueError("日内高低价或末笔成交价不符")
    return 10000 * (prices[-1] - chart["prev"]) / chart["prev"]


def identify_sales(rows, accepted):
    """卖方无 J 行，须由同一户股同拍唯一的计划成交增量确认。"""
    last = {}
    at = {}
    for day, tick, stock, owner, _, plan, _, side, _, filled, *_ in rows:
        key = (owner, plan)
        now = int(day), int(tick)
        if key in at and now <= at[key]:
            raise ValueError(f"同计划记录重复或倒序 {key}")
        at[key] = now
        if side == "Buy":
            last.pop(key, None)
            continue
        if side != "Sell":
            raise ValueError(f"计划方向不符 {side}")
        delta = int(filled) - last.get(key, 0)
        last[key] = int(filled)
        order = accepted.get((int(day), int(tick), int(stock), int(owner), "S"))
        if order and order.active and delta:
            if order.plan is not None or delta < sum(q for _, q in order.active):
                raise ValueError(f"无法唯一确认卖出计划 {order}")
            order.plan = int(plan)


def orders(lines, plans):
    accepted = {}
    links = {}
    checks = Counter()
    trades = defaultdict(lambda: defaultdict(list))
    for line in lines:
        if line.startswith(("J,", "K,")):
            kind, at, *rest = line.strip().split(",")
            day, tick = divmod(int(at) - 1, 255)
            day += 1
            tick += 1
            if kind == "K":
                stock, serial, q, role, price, same = rest
                checks[day, tick, stock, serial, q, role, price, same] += 1
            elif 16 <= tick <= 252:
                owner, stock, plan, serial, q = map(int, rest)
                key = day, tick, stock, owner, "B"
                if key in links:
                    raise ValueError(f"重复 J 记录 {key}")
                links[key] = plan, serial, q
            continue
        if not line.startswith("O,"):
            continue
        _, d, t, i, role, b, s, size, *rest = line.strip().split(",")
        day, tick, stock, q = map(int, (d, t, i, size))
        if not (day > 0 and 1 <= tick <= 255 and 0 <= stock < len(g.CODES) and q > 0):
            raise ValueError(f"无效受理或成交 {line}")
        if role == "N":
            if b == "P" and 16 <= tick <= 252:
                key = day, tick, stock, int(rest[0]), s
                if key in accepted or s not in SIDES:
                    raise ValueError(f"重复或无效计划委托 {key}")
                accepted[key] = Order(*key, q)
            continue
        buyer, seller, bt, st, p, bo, so = rest
        same = buyer == seller
        if role not in ("B", "S", "A"):
            raise ValueError(f"未知成交方向 {role}")
        trades[day, stock][tick].append(
            (int(p), q, "own" if same and role != "A" else role)
        )
        if b == "P":
            checks[day, tick, i, bo, size, role, p, str(int(same))] -= 1
        for motive, owner, submitted, serial, side in (
            (b, buyer, bt, bo, "B"),
            (s, seller, st, so, "S"),
        ):
            if motive != "P" or not 16 <= int(submitted) <= 252:
                continue
            key = day, int(submitted), stock, int(owner), side
            order = accepted.get(key)
            if (
                not order
                or order.serial not in (None, int(serial))
                or tick < order.tick
                or (role == side and tick != order.tick)
                or order.filled + q > order.qty
            ):
                raise ValueError(f"成交与原计划委托不符 {line}")
            order.serial = int(serial)
            order.filled += q
            if not same and role == side:
                order.active.append((int(p), q))
    if any(checks.values()):
        raise ValueError("O、K 成交记录不平")
    identify_sales(csv.reader(plans), accepted)
    for key, o in accepted.items():
        if o.side == "B":
            if key not in links:
                raise ValueError(f"受理的计划买单缺 J 记录 {key}")
            o.plan, serial, qty = links.pop(key)
            if o.serial not in (None, serial) or qty != o.qty:
                raise ValueError(f"O、J 委托不符 {key}")
        elif o.active and o.plan is None:
            raise ValueError(f"主动卖出未识别计划 {key}")
    if links:
        raise ValueError("存在没有对应受理的 J 行")
    return list(accepted.values()), trades


def repeated(items):
    bins = defaultdict(list)
    for o in items:
        if o.active and o.qty >= 100:
            bins[o.day, o.stock, o.owner, o.plan, o.side, o.tick >= 136, o.qty].append(
                o.tick
            )
    one = multi = 0
    for key, ticks in bins.items():
        for _, seq in groupby(enumerate(sorted(ticks)), lambda pair: pair[1] - pair[0]):
            if len(list(seq)) >= 4:
                if key[-1] == 100:
                    one += 1
                else:
                    multi += 1
    return one, multi


def direction(pts, t):
    """用受理之前的五分钟。端点有成交，中间无成交沿用上一成交价。"""
    if (
        t < (22 if t <= 135 else 142)
        or t > 252
        or not pts[t - 6][3]
        or not pts[t - 1][3]
    ):
        return None
    prices = [pts[i][1] for i in range(t - 6, t)]
    if prices[-1] == prices[0]:
        return None
    if all(a <= b for a, b in zip(prices, prices[1:])):
        return "B"
    if all(a >= b for a, b in zip(prices, prices[1:])):
        return "S"
    return None


def observe(points, items):
    pts = {p[0]: p for p in points if 16 <= p[0] <= 252}
    stats = Counter()
    events = []
    prev = {}
    active = defaultdict(list)
    for order in sorted(items, key=lambda order: order.tick):
        key = order.owner, order.side, order.tick >= 136
        previous = prev.get(key)
        prev[key] = order
        if order.active:
            renewed = bool(previous and previous.filled < previous.qty)
            active[order.tick, order.side].append((order, renewed))
    trends = {t: direction(pts, t) for t in pts}
    for side, name in SIDES.items():
        stats[name + "_trend"] = sum(s == side for s in trends.values())
    for (tick, side), group in active.items():
        name = SIDES[side] + "_"
        trend = trends[tick] == side
        overall = chase_qty = 0
        chasing_ids = []
        for order, renewed in group:
            overall += sum(q for _, q in order.active)
            adverse = 0
            if trend:
                reference = pts[tick - 1][1]
                adverse = sum(
                    q
                    for price, q in order.active
                    if (price > reference if side == "B" else price < reference)
                )
            if adverse:
                chasing_ids.append(order.owner)
            chase_qty += adverse
            stats[name + "renew"] += renewed
            stats[name + "renew_chase"] += renewed and adverse > 0
        chasing = len(chasing_ids)
        stats[name + "ticks"] += 1
        stats[name + "qty"] += overall
        stats[name + "sync"] += len(group) >= 2
        stats[name + "follow"] += trend
        stats[name + "chase"] += chasing > 0
        stats[name + "chase_qty"] += chase_qty
        stats[name + "chase_sync"] += chasing >= 2
        if chasing or len(group) >= 2:
            events.append(
                dict(
                    tick=tick,
                    side=side,
                    owners=len(group),
                    trend=int(trend),
                    chasing=chasing,
                    chasing_ids="/".join(map(str, sorted(chasing_ids))),
                    active_qty=overall,
                    chase_qty=chase_qty,
                )
            )
    stats["one"], stats["multi"] = repeated(items)
    return stats, events


def read(job):
    root, arm, seed, days = job
    stem = root / f"arm-{arm}" / str(seed)
    _, charts = g.read(job)
    with stem.with_suffix(".csv").open() as f:
        bars = {
            (r["date"], r["code"]): {
                k: int(r[k])
                for k in ("upper", "lower", "upper_qty", "lower_qty", "high", "low")
            }
            for r in csv.DictReader(f)
        }
    with (
        stem.with_suffix(".log").open() as logs,
        stem.with_suffix(".plans").open() as plans,
    ):
        if next(plans).strip() != ",".join(Snapshot._fields):
            raise ValueError(f"计划快照列名不符 {stem}")
        items, trades = orders(logs, plans)
    by_day = defaultdict(list)
    for o in items:
        by_day[o.day, o.stock].append(o)
    days_out = []
    events = []
    for (_, day, code), chart in charts.items():
        bar = bars[chart["date"], code]
        key = day, g.CODES.index(code)
        ret = verify_day(chart, bar, trades.pop(key, {}))
        stats, details = observe(chart["pts"], by_day.pop(key, []))
        common = dict(arm=arm, seed=seed, code=code, date=chart["date"], day=day)
        days_out.append(
            dict(
                **common,
                ret=ret,
                two=chart["two"],
                upper=int(bar["upper_qty"] > 0),
                lower=int(bar["lower_qty"] > 0),
                prev=chart["prev"],
                close=chart["close"],
                stats=stats,
            )
        )
        events.extend(dict(**common, **e) for e in details)
    if by_day or trades:
        raise ValueError(f"日志出现额外日或股票 {stem}")
    return days_out, events


def summary(rows):
    by_stock = Counter()
    total = Counter()
    for row in rows:
        by_stock[row["code"]] += row["two"]
        total.update(row["stats"])
    out = dict(
        **tails([r["ret"] for r in rows]),
        two=sum(by_stock.values()),
        cv=cv(list(by_stock.values())),
        upper=sum(r["upper"] for r in rows),
        lower=sum(r["lower"] for r in rows),
        one=total["one"],
        multi=total["multi"],
    )
    for side in SIDES.values():
        prefix = side + "_"
        for k in FIELDS:
            out[prefix + k] = total[prefix + k]
        for k in ("chase", "chase_sync"):
            out[prefix + k + "_pct"] = ratio(
                100 * total[prefix + k], total[prefix + "trend"]
            )
    return out


def run(root, out, seeds, days):
    if not seeds or len(set(seeds)) != len(seeds) or days <= 0:
        raise ValueError("种子不能为空或重复，交易日数必须为正")
    jobs = [(root, arm, seed, days) for arm in ARMS for seed in seeds]
    n = min(24, len(jobs))
    print(f"逐笔风险核对 {len(jobs)} 局，{n} 路，每局 {days} 日", flush=True)
    all_rows = defaultdict(list)
    by_seed = []
    clocks = {}
    events = []
    codes = ("all", *g.CODES)
    with ProcessPoolExecutor(n) as pool:
        for (_, arm, seed, _), (rows, extra) in zip(
            jobs, pool.map(read, jobs), strict=True
        ):
            clock = [
                (r["day"], r["date"], r["code"], r["prev"] if r["day"] == 1 else None)
                for r in rows
            ]
            if clocks.setdefault((seed, arm // 100), clock) != clock:
                raise ValueError(f"日期或初价未配对 {arm} {seed}")
            events.extend(extra)
            for code in codes:
                sample = [r for r in rows if code == "all" or r["code"] == code]
                by_seed.append(dict(arm=arm, seed=seed, code=code, **summary(sample)))
                all_rows[arm, code].extend(sample)
    result = [dict(arm=a, code=c, **summary(rows)) for (a, c), rows in all_rows.items()]
    fields = list(result[0])[2:]
    pairs = [
        comparison(by_seed, left, right, c, fields)
        for left, right in ((16, 17), (316, 317))
        for c in codes
    ]
    out.mkdir(parents=True, exist_ok=True)
    write(out / "summary.csv", result)
    write(out / "seeds.csv", by_seed)
    write(out / "pairs.csv", pairs)
    names = "arm seed code date day tick side owners trend chasing chasing_ids active_qty chase_qty".split()
    with (out / "events.csv").open("w") as f:
        w = csv.DictWriter(f, fieldnames=names, lineterminator="\n")
        w.writeheader()
        w.writerows(events)
    for row in result:
        if row["code"] == "all":
            print(
                " ".join(
                    f"{k}={row[k]}"
                    for k in "arm no_trade two cv upper lower abs_p95_bp p05_bp p95_bp one multi buy_chase buy_chase_sync sell_chase sell_chase_sync".split()
                )
            )


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("root", type=Path)
    p.add_argument("--out", type=Path)
    p.add_argument("--seeds", type=int, nargs="+", default=g.SEEDS)
    p.add_argument("--days", type=int, default=25)
    args = p.parse_args()
    run(args.root, args.out or args.root / "risk-results", args.seeds, args.days)
