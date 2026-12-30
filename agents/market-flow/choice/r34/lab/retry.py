"""核对高价 2018 两种底稿下的全部重估，并复盘每笔真实余量。"""

import json
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from demand import parse, day, stamp, check, verify_price, write


def passive(candidate, ask, offset, floor):
    check(
        candidate >= ask > 0 and offset >= 0 and floor > 0,
        candidate,
        ask,
        offset,
        floor,
    )
    px = ask - 1 - offset
    return px if px >= floor else 0


def close(ordered, filled, expired):
    check(
        ordered == filled + expired and min(filled, expired) >= 0,
        ordered,
        filled,
        expired,
    )


def read(job):
    root, v, parent = job

    def path(tag):
        return root / tag / "arm-316/2018.log"

    candidates = {}
    selected = {}
    accepted = {}
    receipts = {}
    prefix = 0
    split = 0
    first = 0
    with path(parent).open() as old, path(v).open() as log:
        baseline = (s for s in old if s.startswith("F31,"))
        for line in log:
            if line.startswith("G34,"):
                _, t, o, _, _, _, a, n, cap, px, lo, last, _, _ = line.split(",")
                if int(a):
                    candidates[int(t), int(o)] = tuple(
                        map(int, (a, n, cap, px, lo, last))
                    )
            elif line.startswith("R31,"):
                _, t, o, _ = line.split(",", 3)
                k = int(t), int(o)
                if k not in candidates:
                    continue
                r = parse(line)
                a, n, cap, px, lo, last = candidates.pop(k)
                if r.bid or not r.ask or px < r.ask:
                    continue
                check(
                    r.want > 0
                    and not r.take
                    and last == a
                    and verify_price(a, n, cap, px, lo, r.ask) == "cross",
                    r,
                )
                new = passive(px, r.ask, n, lo)
                check(new == r.quote and 0 <= r.limit <= new and r.intents <= 1, r)
                check(k not in selected, k)
                selected[k] = dict(
                    version=v,
                    day=day(r.tick),
                    tick=stamp(r.tick),
                    code=r.code,
                    owner=r.owner,
                    last=last,
                    offset=n,
                    raw=px,
                    ask=r.ask,
                    lower=lo,
                    quote=new,
                    limit=r.limit,
                    pending=r.pending,
                    cancel=r.cancel,
                    sent=r.intents,
                    order=0,
                    qty=0,
                    bid_arrival=0,
                    ask_arrival=0,
                    first_fill=0,
                    filled=0,
                    ended=0,
                    unfilled=0,
                    reason="",
                )
                if r.intents and not first:
                    first = r.tick
            elif line.startswith("N31,"):
                _, t, order, phase, px, side, qty, bid, ask = line.split(",")
                if side == "Buy" and phase == "Continuous":
                    receipts[int(order)] = (int(t), px, int(qty), int(bid), int(ask))
            elif line.startswith("F31,"):
                _, d, p, j = line.split(",", 3)
                t = (int(d) - 1) * 255 + int(p)
                if not split:
                    if line == next(baseline, None):
                        prefix += 1
                    else:
                        split = t
                if not first:
                    continue
                ((kind, x),) = json.loads(j).items()
                if kind == "Submitted":
                    k = t, int(x["account"])
                    if k not in selected:
                        continue
                    row = selected[k]
                    order = x["order"]
                    check(
                        row["sent"]
                        and not row["order"]
                        and x["side"] == "Buy"
                        and row["code"] == x["code"],
                        row,
                        x,
                    )
                    row.update(order=order, qty=int(x["qty"]))
                    accepted[order] = row
                elif kind == "Execution":
                    # F31 的 taker 存买腿，主动方向由 side 表示。
                    if x["taker"] not in accepted:
                        continue
                    row = accepted[x["taker"]]
                    check(
                        int(x["price_cents"]) <= row["limit"] and not row["ended"],
                        row,
                        x,
                    )
                    if not row["first_fill"]:
                        row["first_fill"] = t
                    row["filled"] += int(x["qty"])
                elif kind == "Terminated" and x["order"] in accepted:
                    row = accepted[x["order"]]
                    why = x["reason"]
                    check(
                        not row["ended"] and row["owner"] == int(x["account"]), row, x
                    )
                    row.update(
                        ended=t,
                        unfilled=int(x["qty"]),
                        reason=why if isinstance(why, str) else next(iter(why)),
                    )
    check(first and split == first and not candidates, split, first, len(candidates))
    for (t, _), row in selected.items():
        check(bool(row["order"]) == bool(row["sent"]), row)
        if not row["sent"]:
            continue
        ts, price, qty, bid, ask = receipts[row["order"]]
        check((ts, price, qty) == (t, f"Fixed({row['limit']})", row["qty"]), row)
        row.update(bid_arrival=bid, ask_arrival=ask)
        close(qty, row["filled"], row["unfilled"])
    print(
        v,
        prefix,
        day(first),
        stamp(first),
        len(selected),
        len(accepted),
        sum(r["filled"] > 0 for r in accepted.values()),
        flush=True,
    )
    return [selected[k] for k in sorted(selected)]


if __name__ == "__main__":
    root, out = map(Path, sys.argv[1:])
    with ProcessPoolExecutor(2) as pool:
        rows = pool.map(read, [(root, "retry", "combo"), (root, "plain_retry", "base")])
        write(out, "repriced.csv", [r for group in rows for r in group])
