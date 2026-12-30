"""逐笔对齐 F31 和 O，核对跳价源于换单还是同一主动单扫档。"""

import csv
import json
import sys
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor
from collections import Counter, defaultdict
from measure import m, require, CODES, spread, decode


def shock(before, now):
    a, i, p = before
    b, j, q = now
    require(16 <= a <= b <= 252 and (i != j or a == b) and min(p, q) > 0, before, now)
    if a < 136 <= b or 100 * abs(p - q) < p:
        return None
    return "sweep" if i == j else "same_tick" if a == b else "later"


def verify_quote(why, side, price, bid, ask):
    # F31.before 属于主动单送达时刻。首笔吃一档，后续扫档复用送达前同一份盘口。
    best = ask if side == "B" else bid
    require(
        best is not None
        and (
            price == best
            or (why == "sweep" and (price > best if side == "B" else price < best))
        ),
        why,
        side,
        price,
        bid,
        ask,
    )


def analyze(job):
    root, v, a, s = job
    matches = {}
    steps = []
    last = {}
    with (root / v / f"arm-{a}" / f"{s}.log").open() as f:
        for line in f:
            if line.startswith("F31,") and '{"Execution":' in line:
                _, d, t, x = line.split(",", 3)
                r = json.loads(x)["Execution"]
                if r["side"] is None:
                    continue
                k = (int(d), int(t), r["code"], r["taker"], r["maker"])
                require(k not in matches, k)
                matches[k] = r
            elif line.startswith("O,") and line.split(",", 5)[4] in ("B", "S"):
                d, i, p = decode(line)
                t, side, br, sr, q, buyer, seller, bt, st, price, bo, so = p
                key = d, i
                current = t, bo if side == "B" else so, price
                if key in last:
                    why = shock(last[key], current)
                    if why:
                        t0, serial, old = last[key]
                        steps.append((why, old, t0, d, i, p))
                last[key] = current
    rows = []
    for why, old, t0, d, i, p in steps:
        t, side, br, sr, q, buyer, seller, bt, st, price, bo, so = p
        x = matches[d, t, i, bo, so]
        require(
            x["side"][0] == side
            and price == int(x["price_cents"])
            and q == int(x["qty"]),
            x,
            p,
        )
        b = x["before"]
        bid, ask = [
            int(b[k]) if b[k] is not None else None for k in ("bid_cents", "ask_cents")
        ]
        verify_quote(why, side, price, bid, ask)
        diff = spread(bid, ask)
        rows.append(
            dict(
                version=v,
                arm=a,
                seed=s,
                code=CODES[i],
                day=d,
                tick=t,
                prior_tick=t0,
                kind=why,
                side=side,
                aggressor=br if side == "B" else sr,
                owner=buyer if side == "B" else seller,
                resting=seller if side == "B" else buyer,
                prior=old,
                price=price,
                qty=q,
                move=round(10000 * (price - old) / old, 4),
                bid=bid,
                ask=ask,
                book_bp=None if diff is None else round(diff, 4),
            )
        )
    return (v, a, s), rows


def main(root, stats, out):
    with (stats / "seeds.csv").open() as f:
        want = {
            (r["version"], int(r["arm"]), int(r["seed"])): int(r["jump100"])
            for r in csv.DictReader(f)
        }
    jobs = [(root, *key) for key in want]
    print(len(jobs), "局，14 路复查逐笔跳价", flush=True)
    summary = defaultdict(Counter)
    examples = []
    with ProcessPoolExecutor(14) as pool:
        for key, rows in pool.map(analyze, jobs):
            require(len(rows) == want[key], key, len(rows), want[key])
            n = summary[key[:2]]
            for r in rows:
                n["jumps"] += 1
                n[r["kind"]] += 1
                n[r["aggressor"]] += 1
                n["wide"] += int(r["book_bp"] is not None and r["book_bp"] >= 100)
                n["one_side"] += int(r["book_bp"] is None)
                n["quiet5"] += int(r["tick"] - r["prior_tick"] >= 6)
                n["over500"] += int(abs(r["move"]) >= 500)
                n["penny"] += int(abs(r["price"] - r["prior"]) == 1)
            examples.extend(
                sorted(rows, key=lambda r: abs(r["move"]), reverse=True)[:1]
            )
    m.write(
        out / "shocks.csv",
        [
            dict(
                version=v,
                arm=a,
                **{
                    k: n[k]
                    for k in "jumps sweep same_tick later wide one_side quiet5 over500 penny R T H P".split()
                },
            )
            for (v, a), n in summary.items()
        ],
    )
    m.write(out / "peaks.csv", examples)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
