"""按账户和受理拍核实双边报价权衡及实际成交，再与同拍追价户做交集。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r23.compare import CODES, SEEDS, write  # noqa: E402


def classify(keys, flags):
    willing_to_post = sum(flags.get(k, False) for k in keys)
    return (
        int(all(k in flags for k in keys)),
        int(willing_to_post > 0),
        int(willing_to_post == len(keys)),
    )


def inspect(lines, enabled, events):
    flags, accepted, qty, crossed = {}, {}, {}, {}
    trades = Counter()
    r = Counter(
        eligible=0,
        would_post=0,
        posted=0,
        later=0,
        partial_speed=0,
        above_depth=0,
        spread_only=0,
        impact_decisive=0,
        speed_limited=0,
        shares=0,
        active=0,
        passive=0,
        auction=0,
        post_shares=0,
        post_filled=0,
        sync=len(events),
        all_assessed=0,
        any_defer=0,
        all_defer=0,
    )
    for line in lines:
        if line.startswith("Z,S,"):
            (
                t,
                i,
                owner,
                _,
                filled,
                remaining,
                clip,
                minutes,
                speed,
                bid,
                ask,
                depth,
                gap,
                q,
                price,
                _,
                confidence,
                review,
                willing,
            ) = map(int, line.strip().split(",")[2:])
            k = t, i, owner
            capacity = clip * minutes
            if k in flags or not (
                0 < bid < ask and min(depth, gap, capacity, q) > 0 and q <= remaining
            ):
                raise ValueError(f"非法评估或重复 {line}")
            expected = min(10000, (remaining * 10000 + capacity - 1) // capacity)
            cost = depth * (ask - bid) + gap * min(remaining - q, clip)
            # 实验五股最小报价单位都是一分。
            budget = 1 + bid * confidence * review * expected // 10**12
            if speed != expected or willing != int(cost <= budget * depth):
                raise ValueError(f"冲击判断不符 {line}")
            if price != (ask if enabled and not willing else bid):
                raise ValueError(f"最终价格不符 {line}")
            flags[k] = not willing
            crossed[k] = price == bid
            qty[k] = q
            r.update(
                eligible=1,
                would_post=int(not willing),
                posted=int(price == ask),
                later=int(filled > 0),
                partial_speed=int(speed < 10000),
                above_depth=int(depth < q),
                spread_only=int(ask - bid > budget),
                impact_decisive=int(not willing and ask - bid <= budget),
                speed_limited=int(
                    not willing
                    and cost <= (1 + bid * confidence * review // 10**8) * depth
                ),
                shares=q,
                post_shares=q if price == ask else 0,
            )
        elif line.startswith("O,"):
            _, day, tick, stock, role, buy, sell, size, *data = line.strip().split(",")
            start = (int(day) - 1) * 255
            if role == "N" and buy == "P" and sell == "S":
                key = start + int(tick), int(stock), int(data[0])
                if key in accepted:
                    raise ValueError(f"同拍重复卖出 {key}")
                accepted[key] = int(size)
            elif role != "N" and sell == "P":
                buyer, seller, _, at, *_ = data
                if buyer != seller:
                    key = start + int(at), int(stock), int(seller)
                    trades[key, role] += int(size)
    for k, q in qty.items():
        if accepted.get(k) != q:
            raise ValueError(f"受理量不符 {k}")
        a, p, b = (trades[k, role] for role in "SBA")
        if a + p + b > q:
            raise ValueError(f"实成量超出委托 {k}")
        r.update(
            active=a, passive=p, auction=b, post_filled=0 if crossed[k] else a + p + b
        )
    for keys in events:
        all_seen, one, all_post = classify(keys, flags)
        r.update(all_assessed=all_seen, any_defer=one, all_defer=all_post)
    return r


def run(job):
    path, mode, arm, seed, events = job
    with (path / f"arm-{arm}/{seed}.log").open() as f:
        return mode, arm, seed, inspect(f, mode in ("sell", "impact"), events)


def main(root, old, modes):
    jobs = []
    for mode in modes:
        path = root / mode
        grouped = defaultdict(list)
        with (
            (old if mode == "uniform" else path) / "risk-results/events.csv"
        ).open() as f:
            for r in csv.DictReader(f):
                arm, seed = int(r["arm"]), int(r["seed"])
                if arm not in (17, 317) or r["side"] != "S" or int(r["chasing"]) < 2:
                    continue
                t = (int(r["day"]) - 1) * 255 + int(r["tick"])
                keys = [
                    (t, CODES.index(r["code"]), int(i))
                    for i in r["chasing_ids"].split("/")
                ]
                if len(keys) != len(set(keys)) or len(keys) != int(r["chasing"]):
                    raise ValueError(f"追价户不完整 {r}")
                grouped[arm, seed].append(keys)
        jobs.extend((path, mode, a, s, grouped[a, s]) for a in (17, 317) for s in SEEDS)
    total = defaultdict(Counter)
    samples = []
    with ProcessPoolExecutor(24) as pool:
        for mode, arm, seed, r in pool.map(run, jobs):
            total[mode, arm].update(r)
            samples.append(dict(mode=mode, arm=arm, seed=seed, **r))
    out = root / ("sales-" + "-".join(modes))
    out.mkdir()
    write(out / "sales_seeds.csv", samples)
    write(out / "sales.csv", [dict(mode=m, arm=a, **r) for (m, a), r in total.items()])


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
