"""逐局对账 R36 退出信号和卖腿实成，另按实撤数量核对同价撤空、补位与周期互认。"""

import csv
import json
import sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r36/hot"))
from review import CODES, check, prefix, stamp, study, unique, write  # noqa: E402

PAIRS = [("base", "hot_base"), ("wait_budget", "hot_wait"), ("combo", "hot_combo")]


def mark_recurrence(events):
    """同日、同股、同一组人，连续三次互认之间间隔相同才标记为周期重复。"""
    latest = {}
    for event in events:
        event.update(gap=0, periodic=0)
        if not event["mutual"]:
            continue
        key = event["day"], event["code"], event["owners"]
        if key in latest:
            tick, gap = latest[key]
            delta = event["tick"] - tick
            check(delta > 0, event)
            event.update(gap=delta, periodic=int(gap == delta))
        latest[key] = event["tick"], event["gap"]


def groups(rows, after):
    batches = defaultdict(list)
    for r in rows:
        batches[r["time"], r["code"], r["price"]].append(r)
    events = []
    for (t, code, price), batch in sorted(batches.items()):
        if len({r["owner"] for r in batch}) < 2:
            continue
        batch.sort(key=lambda r: r["owner"])
        check(len(batch) == len({r["owner"] for r in batch}), batch)
        bid, depth = batch[0]["bid"], batch[0]["depth"]
        check(all((r["bid"], r["depth"]) == (bid, depth) for r in batch), batch)
        qty = sum(r["qty"] for r in batch)
        check(bid > price or (bid == price and depth >= qty), batch)
        for item in batch:
            review = item["review"]
            if review is not None:
                check(0 <= review["executed"] <= review["offered"], review)
        whole = bid == price and depth == qty
        end = after[t, code]

        def sequence(field):
            return "|".join(
                str(r["review"][field]) if r["review"] else "-" for r in batch
            )

        events.append(
            dict(
                code=code,
                day=(t - 1) // 255 + 1,
                tick=(t - 1) % 255 + 1,
                owners="|".join(str(r["owner"]) for r in batch),
                price=price,
                bid=bid,
                depth=depth,
                cancel=qty,
                after=end,
                reasons="|".join(r["reason"] for r in batch),
                support=sequence("support"),
                required=sequence("required"),
                offered=sum(r["review"]["offered"] for r in batch if r["review"]),
                executed=sum(r["review"]["executed"] for r in batch if r["review"]),
                whole=int(whole),
                blank=int(whole and not end),
                mutual=int(
                    whole
                    and all(
                        r["reason"] == "stay" and r["review"] and r["review"]["ready"]
                        for r in batch
                    )
                ),
            )
        )
    mark_recurrence(events)
    return events


def audit(path, facts, details):
    # 收盘自动撤单不计入。用 Y33 确认自救单身份，H31 读取撤单决策前的公开买一。
    canceled = {}
    for line in facts:
        if '"reason":"Voluntary"' not in line:
            continue
        item = json.loads(line.split(",", 3)[3])["Terminated"]
        unique(
            canceled,
            (stamp(line), item["order"]),
            (int(item["account"]), item["code"], int(item["qty"])),
        )
    reviews = {(r["tick"], r["order"]): r for r in details}
    rows = []
    books = {}
    with path.open() as file:
        for line in file:
            if line.startswith("Y33,"):
                _, t, o, i, k, _, p, q, _, why, _ = line.split(",")
                t, o, i, k, p, q = map(int, (t, o, i, k, p, q))
                if (t, k) not in canceled:
                    continue
                check(canceled.pop((t, k)) == (o, i, q), line)
                r = reviews.get((t, k))
                rows.append(
                    dict(
                        time=t,
                        owner=o,
                        code=CODES[i],
                        price=p,
                        qty=q,
                        reason=why,
                        review=r,
                    )
                )
            elif line.startswith("H31,"):
                x = line.split(",", 12)
                unique(
                    books,
                    (int(x[1]), int(x[2]), CODES[int(x[3])]),
                    (int(x[9]), int(x[11])),
                )
    for r in rows:
        r["bid"], r["depth"] = books[r["time"], r["owner"], r["code"]]
    after = {}
    with path.with_suffix(".minute").open() as file:
        for r in csv.DictReader(file):
            unique(
                after,
                ((int(r["day"]) - 1) * 255 + int(r["tick"]), r["code"]),
                int(r["bid"]) if r["bid"] else 0,
            )
    check(len(after) == 25 * 255 * 5, path)
    return groups(rows, after)


def run(job):
    root, arm, seed, variants = job
    totals, events, reviews = [], [], []
    for parent, candidate in variants:
        for name in (parent, candidate):
            path = root / name / f"arm-{arm}" / f"{seed}.log"
            stats, rows, _, facts, delayed = study(
                path, name, arm, seed, name == candidate
            )
            check(stamp(facts[-1]) == 25 * 255, path)
            if name == parent:
                base = facts
            same, split = prefix(base, facts, delayed)
            sync = audit(path, facts, rows) if stats["multi"] else []
            check(
                len(sync) == stats["multi"]
                and sum(e["mutual"] and e["owners"].count("|") == 1 for e in sync)
                == stats["mutual"],
                stats,
                sync,
            )
            stats.update(
                same=same,
                split=split,
                whole=sum(e["whole"] for e in sync),
                blank=sum(e["blank"] for e in sync),
                group_mutual=sum(e["mutual"] for e in sync),
                repeat=sum(e["gap"] > 0 for e in sync),
                periodic=sum(e["periodic"] for e in sync),
            )
            totals.append(stats)
            reviews.extend(rows)
            events.extend(dict(version=name, arm=arm, seed=seed, **e) for e in sync)
    return totals, events, reviews


def main(root, out):
    seeds = list(map(int, (root / "log/seeds").read_text().split()))
    check(len(seeds) == len(set(seeds)) == 7, seeds)
    print("14 路复核三组游资退出开关，共 84 局", flush=True)
    with ProcessPoolExecutor(14) as pool:
        results = list(
            pool.map(run, [(root, a, s, PAIRS) for a in (16, 316) for s in seeds])
        )
    totals = [r for rows, _, _ in results for r in rows]
    events = [r for _, sync, _ in results for r in sync]
    reviews = [r for _, _, rows in results for r in rows]
    check(len(totals) == 84, len(totals))
    out.mkdir()
    write(out / "seeds.csv", totals)
    if reviews:
        write(out / "reviews.csv", reviews)
    if events:
        write(out / "sync.csv", events)
    print("同撤", len(events), "互认", sum(r["mutual"] for r in events), flush=True)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
