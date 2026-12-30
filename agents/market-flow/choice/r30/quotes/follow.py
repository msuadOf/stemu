"""把本人看盘、真实候选、交易部受理、撤单回执和后续同一计划的申报按账户连接。"""

import csv
import json
import sys
from bisect import bisect_right
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path

from books import SEEDS, write
from decisions import check, check_candidate, t_decision, retail, crosses

FIELDS = """t_early t_observed t_neutral t_pending t_adjusted t_narrow t_active t_offered t_buys t_sells
p_quote p_child p_normal_child p_wait p_conflict p_offered p_buys p_sells
r_observed r_desired r_buy_intent r_sell_intent r_taker r_raw_cross r_willing r_offered r_buys r_sells
r_hold r_passive r_guard r_no_counter r_keep r_cancel r_empty r_cross
t_one t_one_flat t_one_pending t_one_active t_one_narrow p_one p_one_child
r_one r_one_desired r_one_taker r_one_guard r_one_willing r_one_keep r_one_cancel
active_orders cross_levels cross_shares self_shares auction_shares
candidate requested child_ids reentry reentry_fill reentry_cross h_offered""".split()


def one_tick(observation):
    return observation["bid"] > 0 and observation["ask"] == observation["bid"] + 1


def same(a, b):
    return all(a[k] == b[k] for k in ("side", "plan", "owner", "px", "qty"))


def next_child(events, t, side, plan):
    return next(
        (o for o in events if o["t"] > t and o["side"] == side and o["plan"] == plan),
        None,
    )


def from_day(day, tick):
    check(1 <= day <= 25 and 1 <= tick <= 255, day, tick)
    return (day - 1) * 255 + tick


def day(t):
    return 1 + (t - 1) // 255


def continuous(t):
    return 16 <= (t - 1) % 255 + 1 <= 252


def put(rows, key, x):
    check(key not in rows, key, x)
    rows[key] = x


def parse(lines):
    table = defaultdict(dict)
    candidates = []
    flags = Counter()
    emitted = Counter()
    first = {}
    for line in lines:
        if not line.startswith(("C30", "CR30,", "P29,", "F30,")):
            continue
        if line.startswith("F30,"):
            _, d, t, event = line.split(",", 3)
            if event.startswith('{"Execution"'):
                e = json.loads(event)["Execution"]
                seen = from_day(int(d), int(t))
                # Execution 的 taker / maker 固定为买单 / 卖单。只有 side 表示主动方。
                side = e["side"]
                check(e["code"] == 3 and side in (None, "Buy", "Sell"), e)
                active = e["taker" if side == "Buy" else "maker"] if side else None
                table["first_aggressor"].setdefault(int(d), active)
                price = int(e["price_cents"])
                if side:
                    table["prices"].setdefault(active, set()).add(price)
                table["trades"].setdefault(int(d), []).append(
                    (e["taker"], e["maker"], active, int(e["qty"]))
                )
                for key in ("taker", "maker"):
                    first.setdefault(e[key], (seen, price))
            continue
        tag, t, *rest = line.strip().split(",")
        t = int(t)
        if tag == "P29" and rest[0] == "3":
            put(table["visits"], (t, int(rest[1])), True)
        if not continuous(t):
            continue
        if tag == "CR30":
            c = check_candidate(rest)
            flags[c["stock"]] += 1
            if c["stock"] == 3:
                candidates.append(dict(t=t, **c))
            continue
        if tag == "P29":
            if rest[0] != "3":
                continue
            _, o, style, score, ready, threshold, held, direction, status, inflight = (
                rest
            )
            put(table[tag], (t, int(o)), (score, direction, status, int(inflight)))
            continue
        owner = int(rest[0])
        k = (t, owner)
        args = rest[1:]
        if tag == "C30T":
            x = t_decision(args)
        elif tag == "C30R":
            x = retail(args)
        elif tag == "C30O":
            source, side, px, qty = args
            emitted[t, owner, source, side, int(qty), int(px)] += 1
            continue
        elif tag == "C30P":
            side, urgency, why, bid, ask, guard, opinion = args
            x = dict(
                side=side,
                urgency=urgency,
                why=why,
                bid=int(bid),
                ask=int(ask),
                guard=int(guard),
                opinion=int(opinion),
            )
        else:
            check(tag in ("C30A", "C30N", "C30E", "C30X"), tag)
            x = args
        put(table[tag], k, x)
    return table, emitted, candidates, flags, first


def load_tape(path):
    rows = {}
    plans = defaultdict(list)
    with path.open() as f:
        for r in csv.DictReader(f):
            t = from_day(int(r["day"]), int(r["tick"]))
            owner = int(r["account"])
            event = dict(
                t=t,
                owner=owner,
                source=r["source"],
                side=r["side"],
                px=int(r["price"]) if r["price"] else 0,
                qty=int(r["qty"]),
                plan=int(r["plan"]) if r["plan"] else None,
                order=int(r["order"]),
                closed=from_day(int(r["day"]), int(r["closed_at"])),
                reason=r["reason"],
                remaining=int(r["remaining"]),
                aggressive=int(r["aggressive"]),
                passive=int(r["passive"]),
                auction=int(r["auction"]),
            )
            put(rows, event["order"], event)
            if r["source"] == "P":
                plans[owner].append(event)
    for group in plans.values():
        group.sort(key=lambda r: r["t"])
    return rows, plans


def sweeps(tables, rows):
    by_day = defaultdict(Counter)
    volumes = Counter()
    for d, trades in tables["trades"].items():
        c = by_day[d]
        for buyer, seller, active, qty in trades:
            check(qty > 0 and buyer != seller, d, buyer, seller, qty)
            if rows[buyer]["owner"] == rows[seller]["owner"]:
                c["self_shares"] += qty
            if active is None:
                c["auction_shares"] += qty
            else:
                c["cross_shares"] += qty
                volumes[active] += qty
    for order, row in rows.items():
        check(row["aggressive"] == volumes[order], order, row)
    for order, prices in tables["prices"].items():
        c = by_day[day(rows[order]["t"])]
        c["active_orders"] += 1
        c["cross_levels"] += int(len(prices) > 1)
        c["widest"] = max(c["widest"], max(prices) - min(prices))
    return by_day


def tally(tables, emitted, rows):
    counts = sweeps(tables, rows)
    check(
        tables["C30T"].keys() | tables["C30E"].keys() == tables["P29"].keys(),
        "机构观察链未对齐",
    )
    check(not (tables["C30T"].keys() & tables["C30E"].keys()), "重复做 T")
    for k, x in tables["C30T"].items():
        c = counts[day(k[0])]
        c["t_observed"] += 1
        c["t_neutral"] += int(abs(x["dev"]) < 40 and abs(x["vel"]) < 35)
        c["t_pending"] += x["pending"]
        c["t_adjusted"] += int(x["ref"] != x["obs"])
        if one_tick(x):
            c["t_one"] += 1
            c["t_one_flat"] += int(x["branch"] == "flat")
            c["t_one_pending"] += x["pending"]
            c["t_one_narrow"] += int(k in tables["C30N"])
            c["t_one_active"] += int(
                k in tables["C30A"] and tables["C30A"][k][1] == "1"
            )
    for k in tables["C30E"]:
        counts[day(k[0])]["t_early"] += 1
    for k in tables["C30N"]:
        check(tables["C30T"][k]["branch"] == "flat", k)
        counts[day(k[0])]["t_narrow"] += 1
    for k, (side, wants, _) in tables["C30A"].items():
        check(tables["C30T"][k]["branch"] == side.lower(), k)
        counts[day(k[0])]["t_active"] += int(wants)
    for k, x in tables["C30P"].items():
        check(k in tables["P29"], k)
        c = counts[day(k[0])]
        if one_tick(x):
            c["p_one"] += 1
            c["p_one_child"] += int(x["why"] == "child")
        if x["why"] == "child":
            c["p_child"] += 1
            c["p_normal_child"] += int(x["urgency"] == "Normal")
        elif x["why"] in (
            "OppositeQuoteProbe",
            "SameSidePatience",
            "UrgentProtectedLimit",
        ):
            c["p_quote"] += 1
        else:
            c["p_wait"] += 1
        c["p_conflict"] += int(k in tables["C30X"])
    for k, x in tables["C30R"].items():
        c = counts[day(k[0])]
        c["r_observed"] += 1
        c["r_desired"] += int(x["desired"] != 0)
        c["r_buy_intent"] += int(x["desired"] > 0)
        c["r_sell_intent"] += int(x["desired"] < 0)
        c["r_taker"] += x["wants"]
        c["r_raw_cross"] += x["raw_cross"]
        c["r_willing"] += x["willing"]
        c["r_" + x["result"]] += 1
        if one_tick(x):
            c["r_one"] += 1
            c["r_one_desired"] += int(x["desired"] != 0)
            c["r_one_taker"] += x["wants"]
            c["r_one_willing"] += x["willing"]
            for reason in ("guard", "keep", "cancel"):
                c["r_one_" + reason] += int(x["result"] == reason)
    for o in rows.values():
        if not continuous(o["t"]):
            continue
        t, owner, source, side, qty, px = (
            o[k] for k in ("t", "owner", "source", "side", "qty", "px")
        )
        c = counts[day(t)]
        c[source.lower() + "_offered"] += 1
        if source == "H":
            continue
        c[source.lower() + ("_buys" if side == "Buy" else "_sells")] += 1
        key = (t, owner, source, side, qty, px)
        check(emitted[key] > 0, "申报缺决策", key)
        emitted[key] -= 1
        k = (t, owner)
        if source == "T":
            x = tables["C30T"][k]
            active = crosses(side, px, x["bid"], x["ask"])
            check((k in tables["C30N"]) != (k in tables["C30A"]), k)
            check(
                active == (k in tables["C30A"] and tables["C30A"][k][1] == "1"),
                k,
                x,
                px,
            )
        if source == "P":
            p = tables["C30P"][k]
            check(
                p["side"] == side
                and p["guard"] > 0
                and (px <= p["guard"] if side == "Buy" else px >= p["guard"]),
                k,
                p,
                px,
            )
        if source == "R":
            r = tables["C30R"][k]
            check(r["count"] > 0 and r["side"] == side, k, r)
    for (t, owner, source, side, qty, px), n in emitted.items():
        if n:
            counts[day(t)][source.lower() + "_unrouted"] += n
    return counts


def follow(table, rows, plans, candidates, first, counts):
    times = defaultdict(list)
    for t, owner in table["visits"]:
        times[owner].append(t)
    for ticks in times.values():
        ticks.sort()
    per_day = defaultdict(set)
    results = []
    for x in sorted(candidates, key=lambda q: (q["t"], q["owner"])):
        t, owner = x["t"], x["owner"]
        old = rows[x["order"]]
        check(same(old, x) and old["t"] < t <= old["closed"], x, old)
        seen = first.get(old["order"])
        check(not seen or seen[0] >= t, seen, old)
        obs = table["P29"][t, owner]
        p = table["C30P"][t, owner]
        check(
            p["why"] == "child"
            and p["urgency"] == "Normal"
            and obs == (str(x["score"]), x["side"], "active", 1),
            x,
            obs,
            p,
        )
        check(
            p["bid"] == min(x["px"], x["target"])
            and p["ask"] == max(x["px"], x["target"]),
            x,
            p,
        )
        c = counts[day(t)]
        c["candidate"] += 1
        c["requested"] += x["action"]
        per_day[day(t)].add(x["order"])
        ticks = times[owner]
        idx = bisect_right(ticks, t)
        nxt = ticks[idx] if idx < len(ticks) else None
        new = next_child(plans[owner], t, x["side"], x["plan"]) if x["action"] else None
        if x["action"]:
            check(old["closed"] == t, x, old)
        first_t, first_px = "", ""
        if new:
            check(
                nxt is not None and new["t"] >= nxt and new["order"] != old["order"],
                x,
                new,
            )
            c["reentry"] += 1
            c["reentry_fill"] += int(new["remaining"] < new["qty"])
            c["reentry_cross"] += int(new["aggressive"] > 0)
            if new["qty"] > new["remaining"]:
                first_t, first_px = first[new["order"]]
        prices = table["prices"].get(new["order"], set()) if new else set()
        if new:
            check(bool(prices) == (new["aggressive"] > 0), x, new, prices)
        opens = (
            bool(prices) and table["first_aggressor"][day(t)] == new["order"]
            if new and day(new["t"]) == day(t)
            else False
        )
        results.append(
            dict(
                **x,
                opens=int(opens),
                levels=len(prices),
                walk=max(prices) - min(prices) if prices else 0,
                opened=old["t"],
                closed=old["closed"],
                reason=old["reason"],
                unfilled=old["remaining"],
                next_observation=nxt or "",
                requoted=new["t"] if new else "",
                new_order=new["order"] if new else "",
                new_limit=new["px"] if new else "",
                new_qty=new["qty"] if new else "",
                aggressive=new["aggressive"] if new else "",
                passive=new["passive"] if new else "",
                auction=new["auction"] if new else "",
                first_fill=first_t,
                fill_price=first_px,
            )
        )
    for d, orders in per_day.items():
        counts[d]["child_ids"] = len(orders)
    return results


def run(job):
    raw, tape, name, arm, seed = job
    key = Path(name) / f"arm-{arm}" / str(seed)
    with (raw / key).with_suffix(".log").open() as f:
        table, emitted, candidates, flags, first = parse(f)
    rows, plans = load_tape((tape / key).with_suffix(".csv"))
    counts = tally(table, emitted, rows)
    trace = follow(table, rows, plans, candidates, first, counts)
    context = dict(version=name, arm=arm, seed=seed)
    with (tape / key).with_suffix(".daily").open() as f:
        daily = list(csv.DictReader(f))
    check(len(daily) == 25 and counts.keys() == set(range(1, 26)), key)
    report = []
    for bar in daily:
        d = int(bar["day"])
        c = counts[d]
        check(
            sum(c[src + "_offered"] for src in "tprh") == int(bar["continuous"]),
            key,
            d,
            c,
        )
        check(
            c["cross_shares"] == int(bar["active_qty"])
            and c["auction_shares"] == int(bar["auction_qty"]),
            key,
            d,
            c,
        )
        report.append(
            dict(
                **context,
                widest=c["widest"],
                day=d,
                date=bar["date"],
                qty=int(bar["volume"]),
                **{
                    k: c[k] for k in FIELDS + ["t_unrouted", "p_unrouted", "r_unrouted"]
                },
            )
        )
    all_stocks = [dict(**context, stock=i, opportunities=flags[i]) for i in range(5)]
    return report, [dict(**context, **v) for v in trace], all_stocks


def main(raw, tape, out, names, small):
    out.mkdir(exist_ok=False)
    seeds = (503, 2001) if small else SEEDS
    jobs = list(product((raw,), (tape,), names, (16, 316), seeds))
    with ProcessPoolExecutor(min(len(jobs), 12)) as pool:
        runs = list(pool.map(run, jobs))
    for idx, filename in enumerate(("decisions", "follow", "eligible")):
        records = [r for job in runs for r in job[idx]]
        if records:
            write(out / (filename + ".csv"), records)
            print(filename, len(records), flush=True)


if __name__ == "__main__":
    check(sys.argv[4] in ("sample", "all"), sys.argv)
    main(*map(Path, sys.argv[1:4]), sys.argv[5:], sys.argv[4] == "sample")
