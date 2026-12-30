"""将 R35 逐笔下跳与 R31 本人意图、H31 共同快照、W36 撤单记忆和实成订单关联。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r36/wait"))
from gap import budget, check, decision, parse, roll, stamp
from retail import CODES

FIELDS = """down down500 down1000 sweep buy sell_R sell_H sell_T sell_P risk
plain passive extra unknown recall cross projected absent blocked filled active later retry lower lower_fill""".split()


def floor(quote, last, ask, chase):
    check(min(quote, last) > 0 and ask >= 0, quote, last, ask)
    anchor = min(last, ask) if ask else last
    return max(quote, anchor - max(1, anchor // 1000) - budget(anchor, chase))


def attribution(version, seed, r, urge, snap):
    if urge is None:
        return "plain" if r.take else "passive"
    if snap is None:
        return "unknown"
    bid, ask, imb, last, minute = snap
    check((r.bid, r.ask) == (bid, ask), r, snap)
    plain, full, limited = decision(
        roll(seed, r.tick, r.owner),
        urge,
        imb,
        last,
        minute,
        budget(r.anchor, r.chase),
        ask - bid,
    )
    check(
        r.take == (full if version == "wait_adapt" else limited),
        r,
        version,
        seed,
        urge,
        snap,
    )
    if not r.take:
        return "passive"
    return "plain" if plain else "extra"


def summarize(rows):
    n = Counter()
    for x in rows:
        p, q = int(x["prior"]), int(x["price"])
        check(100 * (p - q) >= p > 0, x)
        n["down"] += 1
        n["down500"] += 20 * (p - q) >= p
        n["down1000"] += 10 * (p - q) >= p
        n["sweep"] += x["kind"] == "sweep"
        n["buy" if x["side"] == "B" else "sell_" + x["aggressor"]] += 1
        if x["attribution"] != "other":
            n["risk"] += 1
            n[x["attribution"]] += 1
    return n


def retry(n, history, tick, owner, code, limit, blocked, filled):
    # 只跟到同日同股下一张风险卖单，不把次日再入场算作连续让步。
    key = (tick - 1) // 255, owner, code
    previous = history.pop(key, None)
    if previous is not None:
        check(previous[0] < tick, previous, tick)
        n["retry"] += 1
        if limit < previous[1]:
            n["lower"] += 1
            n["lower_fill"] += filled
    if blocked and not filled:
        history[key] = tick, limit


def read(job):
    root, v, a, seed, rows = job
    applied = v in ("cost_wait", "cost_combo")
    sales, book, recall, sent, fills = {}, {}, {}, {}, defaultdict(list)
    with (root / v / f"arm-{a}" / f"{seed}.log").open() as f:
        for line in f:
            if line.startswith("H31,"):
                x = line.split(",")
                key = int(x[1]), int(x[3])
                snap = int(x[9]), int(x[10]), float(x[19]), int(x[13]), int(x[7])
                check(book.setdefault(key, snap) == snap, x)
            elif line.startswith("W36,") and ",recall," in line:
                x = line.split(",")
                key = tuple(map(int, x[1:4]))
                check(key not in recall, key)
                recall[key] = float(x[9])
            elif line.startswith("R31,"):
                x = line.split(",")
                if (
                    x[11].startswith("-")
                    and x[21] != "0"
                    and 16 <= stamp(int(x[1])) <= 252
                ):
                    r = parse(line)
                    key = r.tick, r.owner, r.code
                    check(r.intents == 1 and key not in sales, r)
                    sales[key] = r
            elif (
                applied
                and line.startswith("F31,")
                and '"reason":"PositionRisk"' in line
                and '"side":"Sell"' in line
            ):
                _, day, tick, body = line.split(",", 3)
                if not 16 <= int(tick) <= 252:
                    continue
                order = json.loads(body)["Submitted"]
                k = (
                    (int(day) - 1) * 255 + int(tick),
                    int(order["account"]),
                    order["code"],
                )
                check(k not in sent, k)
                sent[k] = order["order"]
            elif applied and line.startswith("O,"):
                x = line.split(",")
                if x[4] in ("S", "B") and x[6] == "R":
                    fills[int(x[14])].append(
                        ((int(x[1]) - 1) * 255 + int(x[2]), x[4], int(x[12]))
                    )

    for x in rows:
        x.update(
            reason="",
            style="",
            seen_bid="",
            seen_ask="",
            limit="",
            recall=0,
            attribution="other",
        )
        if x["side"] != "S" or x["aggressor"] != "R":
            continue
        t = (int(x["day"]) - 1) * 255 + int(x["tick"])
        key = t, int(x["owner"]), CODES.index(x["code"])
        r = sales[key]
        check(0 < r.limit <= int(x["price"]), r, x)
        x.update(
            reason=r.reason,
            style=r.style,
            seen_bid=r.bid,
            seen_ask=r.ask,
            limit=r.limit,
            recall=int(key in recall),
        )
        if r.reason == "PositionRisk":
            x["attribution"] = attribution(
                v, seed, r, recall.get(key), book.get((t, r.code))
            )
    n = summarize(rows)
    n["recall"] = sum(x["recall"] for x in rows if x["attribution"] != "other")
    history = {}
    for key, r in sales.items():
        if r.reason != "PositionRisk":
            continue
        if applied:
            trades = fills[sent[key]]
            check(all(t >= r.tick and p >= r.limit for t, _, p in trades), r, trades)
            retry(
                n,
                history,
                r.tick,
                r.owner,
                r.code,
                r.limit,
                0 < r.quote <= r.bid < r.limit,
                bool(trades),
            )
        if not 0 < r.quote <= r.bid:
            continue
        n["cross"] += 1
        snap = book.get((r.tick, r.code))
        if snap is None:
            n["absent"] += 1
        else:
            check((r.bid, r.ask) == snap[:2], r, snap)
            expected = floor(r.quote, snap[3], r.ask, r.chase)
            n["projected"] += expected > r.bid
            check(r.limit == (expected if applied else r.quote), r, snap, expected)
        if r.limit > r.bid:
            check(applied and r.take, r)
            n["blocked"] += 1
            n["filled"] += bool(trades)
            n["active"] += any(side == "S" for _, side, _ in trades)
            n["later"] += bool(trades and trades[0][0] > r.tick)
    return dict(version=v, arm=a, seed=seed, **{k: n[k] for k in FIELDS}), rows


def write(path, data):
    with path.open("x") as f:
        w = csv.DictWriter(f, fieldnames=data[0], lineterminator="\n")
        w.writeheader()
        w.writerows(data)


def main(root, jumps, out, versions):
    out.mkdir()
    seeds = list(map(int, (root / "log/seeds").read_text().split()))
    check(
        len(set(seeds)) == len(seeds) == 7 and len(set(versions)) == len(versions) > 0,
        seeds,
        versions,
    )
    falls = defaultdict(list)
    with jumps.open() as f:
        for x in csv.DictReader(f):
            if x["version"] in versions and int(x["price"]) < int(x["prior"]):
                falls[x["version"], int(x["arm"]), int(x["seed"])].append(x)
    jobs = [
        (root, v, a, s, falls[v, a, s])
        for v in versions
        for a in (16, 316)
        for s in seeds
    ]
    check(len(falls) == len(jobs), "下跳档案包含计划外样本")
    print(len(jobs), "局，14 路复核风险卖出及保护限价", flush=True)
    grouped = defaultdict(Counter)
    examples = []
    per_seed = []
    with ProcessPoolExecutor(14) as pool:
        for row, events in pool.map(read, jobs):
            grouped[row["version"], row["arm"]].update({k: row[k] for k in FIELDS})
            per_seed.append(row)
            examples.extend(events)
    write(
        out / "market.csv",
        [dict(version=v, arm=a, **n) for (v, a), n in grouped.items()],
    )
    write(out / "seeds.csv", per_seed)
    write(out / "down.csv", examples)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]), sys.argv[4:])
