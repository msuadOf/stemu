"""R24 追价卖单的计划沿革。只读 R20 逐笔、计划投影和 R22 同步追价表。"""

import argparse
import csv
import sys
from bisect import bisect_right
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from dataclasses import dataclass, field
from pathlib import Path
from statistics import median

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r20.metrics.metrics import CODES, SEEDS, HEADER, write  # noqa: E402
from r20.probe.plans import read, TERMINAL  # noqa: E402


@dataclass
class Sale:
    day: int
    tick: int
    stock: int
    owner: int
    qty: int
    retry: str = ""
    plan: int | None = None
    style: str = ""
    serial: int | None = None
    filled: int = 0
    immediate: int = 0
    active: list = field(default_factory=list)
    n_day: int = 0
    n_plan: int = 0
    active_day: int = 0
    active_plan: int = 0
    previous: int | None = None
    prev_full: bool = False
    prior_active_full: bool = False
    starting_tick: int = 0
    target_equals_inventory: bool = False
    previous_filled: int = 0


@dataclass(frozen=True)
class Quote:
    plan: int
    speed: int
    bid: int
    ask: int
    depth: int
    qty: int
    price: int


def read_log(lines, quotes=None):
    orders, attempts, intents = {}, {}, {}
    for line in lines:
        if quotes is not None and line.startswith("Z,S,"):
            (
                t,
                i,
                owner,
                p,
                _,
                _,
                _,
                _,
                speed,
                bid,
                ask,
                depth,
                _,
                qty,
                price,
                _,
                _,
                _,
                _,
            ) = map(int, line.strip().split(",")[2:])
            day, tick = divmod(t - 1, 255)
            key = day + 1, tick + 1, i, owner
            if (
                key in quotes
                or price not in (bid, ask)
                or not 0 < bid < ask
                or depth <= 0
            ):
                raise ValueError(f"同拍同户重复或盘口异常 {line}")
            quotes[key] = Quote(p, speed, bid, ask, depth, qty, price)
            continue
        if line.startswith(("X,A,", "X,W,", "Y,S,")):
            fields = line.strip().split(",")
            day, tick = divmod(int(fields[2]) - 1, 255)
            key = day + 1, tick + 1, int(fields[3]), int(fields[4])
            if fields[0] == "Y":
                if fields[5] == "0":
                    if key in intents:
                        raise ValueError(f"同拍重复卖出意向 {key}")
                    intents[key] = fields[6]
            elif fields[6] == "0":
                if key in attempts:
                    raise ValueError(f"同拍重复卖出重报 {key}")
                attempts[key] = fields[1], int(fields[5]), int(fields[8])
            continue
        if not line.startswith("O,"):
            continue
        _, d, t, i, action, buy, sell, q, *tail = line.strip().split(",")
        day, tick, stock, qty = map(int, (d, t, i, q))
        if action == "N":
            if (buy, sell) == ("P", "S"):
                key = day, tick, stock, int(tail[0])
                if qty <= 0 or key in orders:
                    raise ValueError(f"重复或无效卖出受理 {key}")
                orders[key] = Sale(*key, qty)
        elif sell == "P":
            buyer, seller, _, start, price, _, serial = map(int, tail)
            key = day, start, stock, seller
            o = orders.get(key)
            if (
                not o
                or o.serial not in (None, serial)
                or qty <= 0
                or tick < start
                or o.filled + qty > o.qty
                or action not in ("A", "B", "S")
                or (action == "S" and start != tick)
            ):
                raise ValueError(f"卖腿与受理、主动顺序不符 {line}")
            o.serial = serial
            o.filled += qty
            if tick == start:
                o.immediate += qty
            if action == "S" and seller != buyer:
                o.active.append((price, qty))
    for key, o in orders.items():
        if key in attempts:
            o.retry, o.plan, q = attempts.pop(key)
            if q != o.qty:
                raise ValueError(f"重报数量不符 {key}")
        if intents and 16 <= o.tick <= 252:
            if key not in intents:
                raise ValueError(f"受理无对应意向 {key}")
            o.style = intents[key]
    if attempts or intents.keys() - orders.keys():
        raise ValueError("未匹配的重报或卖出意向")
    return orders


def classify(rows, orders):
    # 同户同股仅一条有效计划。按拍末变化记录定位，不能跨过终态、
    # 反向或新计划。每个主动卖出再以该计划本拍成交增量核实。
    slots = defaultdict(list)
    changes = {}
    last_plan = {}
    initial = {}
    for row in rows:
        slot = row.stock, row.owner
        at = row.day, row.tick
        if slots[slot] and at <= slots[slot][-1]:
            raise ValueError(f"同户同股计划快照时间倒退或同拍归属不唯一 {row}")
        slots[slot].append(at)
        prior = last_plan.get((row.owner, row.plan))
        if prior and (
            prior.stock != row.stock
            or prior.style != row.style
            or prior.status in TERMINAL
            or prior.version > row.version
        ):
            raise ValueError(f"计划身份或生命周期不连续 {prior} {row}")
        before = prior.filled if prior and prior.side == row.side else 0
        if row.filled < before:
            raise ValueError(f"计划同向累计成交量减少 {row}")
        last_plan[row.owner, row.plan] = row
        if not prior or prior.side != row.side:
            initial[row.owner, row.plan] = row
        changes[slot, at] = row, before, initial[row.owner, row.plan]
    counts, active, last = Counter(), Counter(), {}
    result = []
    for (day, tick, stock, owner), o in sorted(orders.items()):
        slot = stock, owner
        at = day, tick
        pos = bisect_right(slots[slot], at) - 1
        if pos < 0:
            raise ValueError(f"卖单无先行计划 {o}")
        point = slots[slot][pos]
        r, before, start = changes[slot, point]
        if (
            r.side != "Sell"
            or o.plan not in (None, r.plan)
            or (o.style and o.style != r.style)
            or (point != at and r.status in TERMINAL)
            or (o.active and (point != at or r.filled - before != o.immediate))
        ):
            raise ValueError(f"卖单与拍末计划不符 {o} {r} {before}")
        o.style, o.plan = r.style, r.plan
        o.previous_filled = before if point == at else r.filled
        o.starting_tick = start.tick
        o.target_equals_inventory = start.target == start.held + start.filled
        daily = day, stock, owner
        plan = owner, r.plan
        for key in (daily, plan):
            counts[key] += 1
            active[key] += int(bool(o.active))
        o.n_day, o.n_plan = counts[daily], counts[plan]
        o.active_day, o.active_plan = active[daily], active[plan]
        prev = last.get(plan)
        if prev is not None and prev.day == day:
            o.previous = prev.tick
            o.prev_full = prev.filled == prev.qty
            o.prior_active_full = sum(q for _, q in prev.active) == prev.qty
        last[plan] = o
        result.append(o)
    return result


def describe(group, reference, bid, expected):
    prices = [(p, q) for o in group for p, q in o.active if p < reference]
    if sum(q for p, q in prices) != expected or any(
        not any(p < reference for p, _ in o.active) for o in group
    ):
        raise ValueError(f"追价成交不符 {group}")
    return dict(
        count=len(group),
        pure=int(all(o.style == "ActiveTrader" for o in group)),
        retry=sum(bool(o.retry) for o in group),
        first_plan=sum(o.n_plan == 1 for o in group),
        first_day=sum(o.n_day == 1 for o in group),
        first_active_plan=sum(o.active_plan == 1 for o in group),
        first_active_day=sum(o.active_day == 1 for o in group),
        filled_before=sum(o.previous_filled > 0 for o in group),
        prev_full=sum(o.prev_full for o in group),
        prior_active_full=sum(o.prior_active_full for o in group),
        consecutive=sum(o.previous == o.tick - 1 and o.tick != 136 for o in group),
        at_bid=sum(all(p == bid for p, _ in o.active) for o in group),
        equal_qty=int(len({o.qty for o in group}) == 1),
        all_stock=sum(o.target_equals_inventory for o in group),
        early=sum(o.starting_tick <= 20 for o in group),
        full_now=sum(sum(q for p, q in o.active) == o.qty for o in group),
        one_cent_bid=int(bid == reference - 1),
        one_cent_active=int(
            all(p == reference - 1 for o in group for p, _ in o.active)
        ),
        chase_qty=expected,
    )


def actors(r):
    ids = [int(s) for s in r["chasing_ids"].split("/")]
    if len(ids) != int(r["chasing"]) or len(set(ids)) != len(ids):
        raise ValueError(f"重复或遗漏追价户 {r}")
    return ids


def crowd(items, quotes, sync):
    """每一份拍前深度只计一次。分开统计原拟卖量、实际按买一申报和主动成交。"""
    groups = defaultdict(list)
    matched = 0
    for o in items:
        key = o.day, o.tick, o.stock, o.owner
        if key not in quotes:
            continue
        quote = quotes[key]
        if (
            o.retry
            or o.style != "ActiveTrader"
            or (quote.plan, quote.qty) != (o.plan, o.qty)
        ):
            raise ValueError(f"同拍观察与受理计划不符 {quote} {o}")
        groups[key[:-1]].append((o, quote))
        matched += 1
    if matched != len(quotes):
        raise ValueError("观察未由受理核实")
    chasing = {(d, t, i): ids for d, t, i, ids in sync}
    totals = Counter(
        assessed=len(quotes),
        multiple=0,
        split=0,
        none_cross=0,
        depth=0,
        proposed_qty=0,
        raw_over=0,
        raw_excess=0,
        cross_excess=0,
        active_at_bid=0,
        cross_qty=0,
        active_qty=0,
        cross_over=0,
        groups=0,
        same_qty=0,
        different_speed=0,
        diverse_same_qty=0,
        over_depth=0,
        partial_group=0,
        group_first=0,
        all_repeat=0,
        sync=0,
        over_sync=0,
    )
    for key, group in groups.items():
        if len(group) < 2:
            continue
        books = {(q.bid, q.ask, q.depth) for _, q in group}
        if len(books) != 1:
            raise ValueError(f"同拍可见盘口不一致 {key} {books}")
        bid, _, depth = books.pop()
        take = [(o, q) for o, q in group if q.price == bid]
        proposed = sum(o.qty for o, _ in group)
        routed = sum(o.qty for o, _ in take)
        active = sum(qty for o, _ in take for _, qty in o.active)
        totals.update(
            multiple=1,
            split=int(0 < len(take) < len(group)),
            none_cross=int(not take),
            depth=depth,
            proposed_qty=proposed,
            raw_over=int(proposed > depth),
            cross_qty=routed,
            active_qty=active,
            cross_over=int(routed > depth),
            raw_excess=max(0, proposed - depth),
            cross_excess=max(0, routed - depth),
            active_at_bid=sum(
                qty for o, _ in take for price, qty in o.active if price == bid
            ),
        )
        if len(take) < 2:
            continue
        same = len({o.qty for o, _ in take}) == 1
        diverse = len({q.speed for _, q in take}) > 1
        first = sum(o.n_plan == 1 for o, _ in take)
        ids = {o.owner for o, _ in take}
        paired = len(ids & chasing.get(key, set())) >= 2
        totals.update(
            groups=1,
            same_qty=int(same),
            different_speed=int(diverse),
            diverse_same_qty=int(same and diverse),
            over_depth=int(routed > depth),
            partial_group=int(0 < active < routed),
            group_first=int(first >= 2),
            all_repeat=int(first == 0),
            sync=int(paired),
            over_sync=int(paired and routed > depth),
        )
    return totals


def scan(job):
    root, arm, seed, events = job
    stem = root / f"arm-{arm}/{seed}"
    with (
        stem.with_suffix(".plans").open() as plans,
        stem.with_suffix(".log").open() as logs,
    ):
        quotes = {}
        items = classify(read(plans), read_log(logs, quotes))
    orders = {(o.day, o.tick, o.stock, o.owner): o for o in items}
    wanted = {(int(r["day"]), r["code"], int(r["tick"]) - 1) for r in events}
    before = {}
    with stem.with_suffix(".minute").open() as f:
        reader = csv.reader(f)
        if next(reader) != HEADER:
            raise ValueError(f"分时表头不符 {stem}")
        for d, date, code, t, _, price, qty, _, bid, *_ in reader:
            key = int(d), code, int(t)
            if key in wanted:
                if key in before or not int(qty):
                    raise ValueError(f"参考价无实成或重复 {key}")
                before[key] = date, int(price), int(bid) if bid else None
    result = []
    for r in events:
        d, t, i = int(r["day"]), int(r["tick"]), CODES.index(r["code"])
        date, ref, bid = before[d, r["code"], t - 1]
        if date != r["date"]:
            raise ValueError(f"交易日不一致 {r}")
        group = [orders[d, t, i, owner] for owner in actors(r)]

        def values(attr):
            return "/".join(str(getattr(o, attr)) for o in group)

        result.append(
            dict(
                arm=arm,
                seed=seed,
                code=r["code"],
                day=d,
                tick=t,
                ids=r["chasing_ids"],
                plans=values("plan"),
                qty=values("qty"),
                ordinal=values("n_plan"),
                filled=values("previous_filled"),
                prior=values("previous"),
                last=ref,
                bid=bid,
                **describe(group, ref, bid, int(r["chase_qty"])),
            )
        )
    sync = [
        (int(r["day"]), int(r["tick"]), CODES.index(r["code"]), set(actors(r)))
        for r in events
    ]
    return result, crowd(items, quotes, sync) if quotes else None


def summarize(events):
    out = Counter(events=0, actors=0, shares=0)
    for row in events:
        n = row["count"]
        out.update(
            events=1,
            actors=n,
            shares=row["chase_qty"],
            pure=row["pure"],
            regular=int(row["retry"] == 0),
            equal_qty=row["equal_qty"],
            one_cent_bid=row["one_cent_bid"],
            one_cent_active=row["one_cent_active"],
            day1=int(row["day"] == 1),
            day123=int(row["day"] <= 3),
        )
        for k in (
            "first_plan",
            "first_day",
            "first_active_plan",
            "first_active_day",
            "filled_before",
            "prev_full",
            "prior_active_full",
            "consecutive",
            "at_bid",
            "all_stock",
            "early",
            "full_now",
        ):
            out["all_" + k] += int(row[k] == n)
            out["two_" + k] += int(row[k] >= 2)
            out["any_" + k] += int(row[k] > 0)
            out["actors_" + k] += row[k]
    ordinals = [int(value) for r in events for value in r["ordinal"].split("/")]
    if len(ordinals) != out["actors"]:
        raise ValueError("受理序号数量不符")
    out["median_ordinal"] = median(ordinals) if ordinals else None
    return out


def run(root, dest):
    by_seed = defaultdict(list)
    seen = set()
    with (root / "risk-results/events.csv").open() as f:
        for r in csv.DictReader(f):
            arm, seed = int(r["arm"]), int(r["seed"])
            if r["side"] == "S" and int(r["chasing"]) >= 2:
                k = arm, seed, r["code"], r["day"], r["tick"]
                if (
                    k in seen
                    or r["trend"] != "1"
                    or arm not in (16, 17, 316, 317)
                    or seed not in SEEDS
                ):
                    raise ValueError(f"同步事件不唯一或越界 {r}")
                seen.add(k)
                by_seed[arm, seed].append(r)
    with (root / "risk-results/seeds.csv").open() as f:
        expected = {
            (int(r["arm"]), int(r["seed"])): int(r["sell_chase_sync"])
            for r in csv.DictReader(f)
            if r["code"] == "all"
        }
    jobs = [(root, a, s, by_seed[a, s]) for a in (16, 17, 316, 317) for s in SEEDS]
    if {(a, s): len(events) for _, a, s, events in jobs} != expected:
        raise ValueError("种子或同步事件数与独立风险表不符")
    print("24 进程核对 108 局", flush=True)
    with ProcessPoolExecutor(24) as pool:
        by_arm = defaultdict(list)
        capacity = defaultdict(list)
        for (_, arm, seed, _), (rows, pressure) in zip(
            jobs, pool.map(scan, jobs), strict=True
        ):
            by_arm[arm].extend(rows)
            if pressure is not None:
                capacity[arm].append((seed, pressure))
    rows = []
    for arm, events in by_arm.items():
        selections = {
            "all": events,
            "regular_active": [r for r in events if r["pure"] and not r["retry"]],
            "active": [r for r in events if r["pure"]],
            **{c: [r for r in events if r["code"] == c] for c in CODES},
        }
        for label, sample in selections.items():
            rows.append(dict(arm=arm, group=label, **summarize(sample)))
    # 空切片保留零计数，避免将没有事件误读为漏了一组。
    schema = max(rows, key=len)
    rows = [{k: row.get(k, 0) for k in schema} for row in rows]
    book = []
    for arm, samples in capacity.items():
        if [s for s, _ in samples] != list(SEEDS):
            raise ValueError(f"同组 Z 观测不齐 {arm}")
        total = Counter()
        for _, pressure in samples:
            total.update(pressure)
        book.append(dict(arm=arm, seed="all", **total))
        book.extend(dict(arm=arm, seed=s, **v) for s, v in samples)
    dest.mkdir()
    if book:
        write(dest / "crowd.csv", book)
    write(dest / "summary.csv", rows)
    write(dest / "events.csv", [r for group in by_arm.values() for r in group])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("dest", type=Path)
    args = parser.parse_args()
    run(args.root, args.dest)
