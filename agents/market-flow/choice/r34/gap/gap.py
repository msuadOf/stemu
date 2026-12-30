"""按户复算方向、游资判断，核对做 T 的观察、实际委托与送达盘口。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

P = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(P / "r31/inst"), str(P / "r31/hot")]
from inspect_inst import blend, check, unique, write  # noqa: E402
from life import parse_view, absolute  # noqa: E402

SPANS = {
    "A": [
        (11, 17, 84),
        (13, 16, 135),
        (16, 16, 106),
        (20, 16, 130),
        (20, 136, 252),
        (21, 16, 106),
    ],
    "B": [(d, 16, 252) for d in (11, 12, 13, 14, 17, 19, 20)],
}


def periods(kind):
    return {
        absolute(d, t): (d, a, b) for d, a, b in SPANS[kind] for t in range(a, b + 1)
    }


def distance(side, p, bid, ask):
    check(side in ("Buy", "Sell") and p > 0, side, p)
    if side == "Buy":
        return ask - p if ask else None
    return p - bid if bid else None


def lane(dev, vel, sellable, cash):
    if sellable >= 100 and (dev >= 40 or vel >= 35):
        return "rise"
    if cash > 0 and (dev <= -40 or vel <= -35):
        return "dip"
    return "quiet"


def hot_gate(v, profile, c):
    style = profile[3]
    check(style in ("Momentum", "Reversal"), style)
    c["h_seen"] += 1
    if v.n < 2:
        c["h_short"] += 1
        return
    change = (v.last - v.first) / v.first
    bar = float(profile[5])
    c["h_flat"] += int(abs(change) <= bar)
    c["h_var"] += int(abs(change) > bar)
    if style == "Reversal" and v.vol < float(profile[6]):
        c["reversal_low_vol"] += 1
        return
    if abs(change) <= bar:
        c["h_flat_gate"] += 1
        return
    check(style == "Momentum" and change < -bar and not v.bid, v)
    check(v.held < max(int(profile[7]) * 2, 500), v, profile)
    c["no_heavy_position"] += 1


def parse(path, i, ticks):
    (
        scores,
        inputs,
        plans,
        profile,
        hot,
        entry,
        details,
        skip,
        quote,
        sub,
        at,
        prices,
        ended,
    ) = {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}
    waiting = set()
    public = Counter()
    with path.with_suffix(".log").open() as f:
        for line in f:
            k = line.split(",", 1)[0]
            if k in ("K31", "J31"):
                r = line.rstrip().split(",")
                oid = int(r[1])
                if oid >> 32 == i and k == "K31":
                    unique(prices, oid, int(r[2]))
                continue
            if k == "F31":
                if f'"code":{i},' not in line:
                    continue
                _, d, t, s = line.split(",", 3)
                ((what, x),) = json.loads(s).items()
                if what == "Execution":
                    check(absolute(int(d), int(t)) not in ticks, d, t, x)
                    continue
                check(what in ("Submitted", "Terminated"), what)
                oid = int(x["order"])
                t = absolute(int(d), int(t))
                if what == "Submitted":
                    unique(sub, oid, (t, x))
                if what == "Terminated":
                    unique(ended, oid, (t, x))
                continue
            if k == "O":
                r = line.rstrip().split(",")
                if int(r[3]) != i:
                    continue
                t = absolute(int(r[1]), int(r[2]))
                if t in ticks:
                    check(r[4] == "N", r)
                    public[t, int(r[8]), r[5], r[6], int(r[7])] += 1
                continue
            if k not in (
                "P29",
                "D29",
                "G29",
                "H31",
                "HP31",
                "HO31",
                "N31",
                "T34",
                "TD34",
                "TS34",
                "TW34",
                "TO34",
            ):
                continue
            r = line.rstrip().split(",")
            t = int(r[1])
            if t not in ticks:
                continue
            if k == "HP31":
                unique(profile, (t, int(r[2])), r)
            elif k in ("H31", "HO31"):
                if int(r[3]) != i:
                    continue
                check(k == "H31", line)
                (_, o, _), v = parse_view(line)
                unique(hot, (t, o), v)
            elif k == "N31":
                if int(r[2]) >> 32 != i:
                    continue
                check(r[3] == "Continuous" and r[4].startswith("Fixed("), line)
                unique(
                    at,
                    int(r[2]),
                    (t, r[5], int(r[6]), int(r[4][6:-1]), int(r[7]), int(r[8])),
                )
            elif int(r[2]) == i:
                key = t, int(r[3])
                if k == "P29":
                    unique(plans, key, r)
                elif k == "D29":
                    unique(
                        scores,
                        key,
                        (
                            [int(x) if x else None for x in r[4:9]],
                            list(map(int, r[9:14])),
                        ),
                    )
                elif k == "G29":
                    unique(inputs, key, (float(r[6]), float(r[7])))
                elif k == "T34":
                    unique(entry, key, tuple(map(int, r[4:])))
                elif k == "TD34":
                    unique(details, key, tuple(map(int, r[4:])))
                elif k == "TS34":
                    unique(skip, key, r[4])
                elif k == "TW34":
                    waiting.add(key)
                elif k == "TO34":
                    side = "Buy" if r[4] in ("dip", "bid") else "Sell"
                    unique(quote, (t, key[1], side), (r[4], *map(int, r[5:])))
    check(
        scores.keys() == plans.keys() == inputs.keys() == entry.keys(),
        i,
        len(plans),
        len(entry),
    )
    check(profile.keys() == hot.keys() and profile, i)
    check(
        details.keys() <= entry.keys()
        and skip.keys() <= entry.keys()
        and waiting <= details.keys(),
        i,
    )
    return (
        scores,
        inputs,
        plans,
        profile,
        hot,
        entry,
        details,
        skip,
        waiting,
        quote,
        sub,
        at,
        prices,
        ended,
        public,
    )


def audit(job):
    root, kind = job
    version, i, code = (
        ("combo", 2, "300260") if kind == "A" else ("exit_fixed", 3, "600101")
    )
    path = root / version / "arm-316/2018"
    ticks = periods(kind)
    windows = defaultdict(Counter)
    by = defaultdict(Counter)
    styles = {}

    def add(t, o, c):
        windows[ticks[t]].update(c)
        by[o].update(c)

    with path.with_suffix(".minute").open() as f:
        for row in csv.DictReader(f):
            t = absolute(int(row["day"]), int(row["tick"]))
            if row["code"] != code or t not in ticks:
                continue
            check(int(row["qty"]) == 0 and (kind == "B" or not row["bid"]), row)
            c = windows[ticks[t]]
            c["minutes"] += 1
            if row["bid"] and row["ask"]:
                c["both"] += 1
                c["penny"] += int(int(row["ask"]) - int(row["bid"]) == 1)
    check(all(windows[w]["minutes"] == w[2] - w[1] + 1 for w in SPANS[kind]), kind)
    (
        scores,
        inputs,
        plans,
        profile,
        hot,
        entry,
        details,
        skip,
        waiting,
        quote,
        sub,
        at,
        prices,
        ended,
        public,
    ) = parse(path, i, ticks)
    for (t, o), v in hot.items():
        c = Counter()
        styles[o] = profile[t, o][3]
        hot_gate(v, profile[t, o], c)
        add(t, o, c)
    cancels = Counter()
    desk = Counter()
    for oid, (t, r) in sub.items():
        if (
            oid in ended
            and ended[oid][0] in ticks
            and r["side"] == "Sell"
            and r["plan"] is not None
            and ended[oid][1]["reason"] == "Voluntary"
        ):
            cancels[ended[oid][0], int(r["account"])] += 1
        if t not in ticks:
            continue
        owner = int(r["account"])
        side = r["side"]
        role = "R" if owner <= 500 else "P" if r["plan"] is not None else "T"
        check(owner <= 525 and (role != "T" or r["motive"] == "InstitutionIntraday"), r)
        tick, arrived_side, q, limit, bid, ask = at[oid]
        check(
            (t, side, int(r["qty"]), prices[oid]) == (tick, arrived_side, q, limit),
            r,
            at[oid],
        )
        desk[t, owner, role, side[0], q] += 1
        gap = distance(side, limit, bid, ask)
        check(gap is None or gap > 0, oid, limit, bid, ask)
        tag = role + side[0]
        c = Counter(
            {
                tag: 1,
                tag
                + ("_no_other" if gap is None else "_one" if gap == 1 else "_far"): 1,
            }
        )
        if role == "T":
            why, p, n, take = quote[t, owner, side]
            check((p, n, take) == (limit, q, 0), t, owner, p, n, take)
            c["order_" + why] += 1
        if role == "R":
            windows[ticks[t]].update(c)
        else:
            add(t, owner, c)
    check(desk == public, desk - public, public - desk)
    check(len(at) == sum(desk.values()), len(at), sum(desk.values()))
    check(len(quote) == sum(q for k, q in desk.items() if k[2] == "T"), len(quote))
    for (t, o, side), (why, p, q, take) in quote.items():
        c = Counter()
        _, _, _, bid, ask, _ = entry[t, o]
        gap = distance(side, p, bid, ask)
        check(take == int(gap is not None and gap <= 0), t, o, side, p, bid, ask)
        c["intent_" + why] += 1
        c["intent_at_penny"] += int(bid > 0 and ask == bid + 1)
        c["intent_take"] += take
        add(t, o, c)
    for key, r in plans.items():
        t, o = key
        c = Counter(p_seen=1)
        styles[o] = r[4]
        score = int(r[5])
        threshold = int(r[7])
        parts, weights = scores[key]
        check(blend(parts, weights) == score and sum(weights) == 10000, key, r)
        c["p_sell_signal"] += int(score <= -threshold)
        c["p_positive"] += int(score > 0)
        c["p_negative"] += int(score < 0)
        c["p_sell_plan"] += int(r[9] == "Sell")
        c["p_buy_plan"] += int(r[9] == "Buy")
        c["p_missing"] += int(r[6] == "missing")
        c["p_volume_zero"] += int(inputs[key][0] == 0)
        c["p_book_sell"] += int(inputs[key][1] < 0)
        c["p_positive_trend"] += int(parts[1] is not None and parts[1] > 0)
        c["p_positive_tech"] += int(parts[3] is not None and parts[3] > 0)
        c["p_positive_experience"] += int(parts[4] is not None and parts[4] > 0)
        c["p_pv_negative"] += int(parts[2] < 0)
        c["p_without_pv_buy"] += int(
            blend([*parts[:2], None, *parts[3:]], weights) >= threshold
        )
        if score >= threshold:
            check(r[9] == "Buy", r)
            c["p_buy_signal"] += 1
            c["p_" + r[10]] += 1
            if r[10] == "active":
                check(r[11] == "1" and cancels[key] == 1, r)
        held, px, cash, bid, ask, pending = entry[key]
        if key in skip:
            c["skip_" + skip[key]] += 1
        if key in details:
            (
                dev,
                vel,
                anchor,
                op,
                sellable,
                paused,
                plan,
                urgent,
                risk,
                adverse,
                up,
                down,
            ) = details[key]
            check(
                paused == int(any([plan, urgent, risk, adverse]))
                and abs(op - anchor) * 10000 // anchor == abs(dev),
                key,
            )
            state = lane(dev, vel, sellable, cash)
            c["t_" + state] += 1
            c["t_move"] += int(op != px)
            c["t_nonzero_vel"] += int(vel != 0)
            c["t_nonzero_dev"] += int(dev != 0)
            c["t_one"] += int(bid > 0 and ask == bid + 1)
            c["t_no_bid"] += int(not bid)
            c["t_no_cash"] += int(cash <= 0)
            c["t_pause"] += paused
            c["t_paused_plan"] += plan
            c["t_urgent_sell"] += urgent
            c["t_risk_alone"] += int(risk and not (plan or urgent or adverse))
            c["t_adverse_alone"] += int(adverse and not (plan or urgent or risk))
            c["t_risk"] += risk
            c["t_adverse"] += adverse
            c["t_sealed"] += int(up or down)
            if key in waiting:
                check(state == "quiet", key)
                c["t_draw"] += 1
                c["t_draw_paused"] += paused
            if (t, o, "Buy") in quote:
                check(not paused, key)
        else:
            check(skip[key] in ("child", "holding", "closed"), key)
            if skip[key] == "holding":
                check(held < 100 and px > 0, key, held, px)
        add(t, o, c)
    owners = []
    for owner in range(501, 532):
        c = by[owner]
        values = [int(row[5]) for (_, o), row in plans.items() if o == owner]
        owners.append(
            dict(
                kind=kind,
                code=code,
                owner=owner,
                style=styles.get(owner, "未观察"),
                min_score=min(values, default=None),
                max_score=max(values, default=None),
                **c,
            )
        )
    total = Counter()
    for w in windows.values():
        total.update(w)
    check(total["PB"] == total["RB"] == 0, kind)
    check(
        (total["TB"], total["TS"], total["PS"], total["RS"])
        == ((0, 406, 2, 191) if kind == "A" else (1613, 2000, 60, 79)),
        kind,
        total,
    )
    print(kind, total)
    return owners, [
        dict(kind=kind, code=code, day=d, start=a, end=b, **windows[d, a, b])
        for d, a, b in SPANS[kind]
    ] + [dict(kind=kind, code=code, day="all", start=0, end=0, **total)]


def main(root, out):
    with ProcessPoolExecutor(2) as p:
        result = list(p.map(audit, [(root, "A"), (root, "B")]))
    out.mkdir()
    for i, name in enumerate(("owners", "windows")):
        rows = [r for task in result for r in task[i]]
        fields = list(dict.fromkeys(k for row in rows for k in row))
        write(out / (name + ".csv"), [{k: r.get(k, 0) for k in fields} for r in rows])


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
