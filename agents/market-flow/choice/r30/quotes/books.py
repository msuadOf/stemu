"""复算 R29 五股夹具下 600101 零量日。拍末盘口供下一次观察使用。"""

import csv
import sys
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path

SEEDS = (7, 13, 42, 89, 503, 607, 709, *range(2001, 2021))
ARMS = (16, 17, 316, 317)
CODE = "600101"


def opportunity(last, anchor, bid, ask, pending):
    if not pending and 0 < bid < ask:
        nearest = max(bid, min(ask, last))
        if nearest == max(bid, min(ask, anchor)) and abs(last - nearest) > ask - bid:
            return nearest
    return last


def classify(anchor, opportunity, velocity):
    if min(anchor, opportunity) <= 0:
        raise ValueError("参考价必须为正")
    dev = abs(opportunity - anchor) * 10000 // anchor
    if opportunity < anchor:
        dev = -dev
    if dev >= 40 or velocity >= 35:
        return dev, "sell"
    if dev <= -40 or velocity <= -35:
        return dev, "buy"
    return dev, "flat"


def paired(bid, ask):
    if min(bid, ask) < 0 or bid and ask and bid >= ask:
        raise ValueError(f"盘口不合法 {bid}/{ask}")
    return ask - bid if bid and ask else 0


def streak(days):
    if sorted(set(days)) != days:
        raise ValueError("零量日重复或未排序")
    last = longest = prev = 0
    for day in days:
        last = last + 1 if day == prev + 1 else 1
        longest = max(last, longest)
        prev = day
    return longest


def write(path, rows):
    with path.open("x", newline="") as f:
        out = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        out.writeheader()
        out.writerows(rows)


def scan(args):
    root, arm, seed = args
    stem = root / f"arm-{arm}" / str(seed)
    with stem.with_suffix(".csv").open() as f:
        days = [r for r in csv.DictReader(f) if r["code"] == CODE]
    if len({d["date"] for d in days}) != 25 or len(days) != 25:
        raise ValueError(stem)
    groups = {i: [] for i in range(1, 26)}
    with stem.with_suffix(".minute").open() as f:
        for line in csv.DictReader(f):
            if line["code"] == CODE:
                groups[int(line["day"])].append(line)
    summary = []
    for day, ticks in groups.items():
        daily = days[day - 1]
        if (
            [int(i["tick"]) for i in ticks] != list(range(1, 256))
            or {i["date"] for i in ticks} != {daily["date"]}
            or sum(int(i["qty"]) for i in ticks) != int(daily["qty"])
        ):
            raise ValueError((stem, day))
        if int(daily["qty"]):
            continue
        both = one = in_band = pair_mid = effect = 0
        max_dev = peak = run = 0
        lo, hi = [], []
        prev = int(daily["prev"])
        for i in ticks[15:252]:
            bid, ask = int(i["bid"] or 0), int(i["ask"] or 0)
            spread = paired(bid, ask)
            both += int(spread > 0)
            one += int(spread == 1)
            run = run + 1 if spread == 1 and int(i["tick"]) != 136 else int(spread == 1)
            peak = max(run, peak)
            if spread:
                lo.append(bid)
                hi.append(ask)
            # 前 20 个连续竞价拍都没有成交后，20 拍均价与四拍前价格一定等于昨收。
            # 只使用第 36 至 251 拍的拍末快照，为第 37 至 252 拍提供输入。
            if 36 <= int(i["tick"]) <= 251 and spread:
                pair_mid += 1
                price = opportunity(prev, prev, bid, ask, False)
                dev, signal = classify(prev, price, 0)
                in_band += int(signal == "flat")
                effect += int(price != prev)
                max_dev = max(max_dev, abs(dev))
        summary.append(
            dict(
                arm=arm,
                seed=seed,
                day=day,
                date=daily["date"],
                prev=prev,
                minutes=237,
                both=both,
                one=one,
                one_streak=peak,
                bid_min=min(lo) if lo else "",
                ask_max=max(hi) if hi else "",
                prior_pair=pair_mid,
                adjusted=effect,
                flat=in_band,
                max_abs_dev=max_dev,
            )
        )
    return (arm, seed, summary)


def aggregate(results):
    rows = []
    for arm in ARMS:
        selected = [x for a, s, x in results if a == arm]
        if len(selected) != len(SEEDS):
            raise ValueError("缺少种子")
        samples = [r for portion in selected for r in portion]
        rows.append(
            dict(
                arm=arm,
                days=len(samples),
                seeds=sum(bool(p) for p in selected),
                max_days=max(streak([r["day"] for r in x]) for x in selected),
                one_full=sum(r["one"] == 237 for r in samples),
                one60=sum(r["one_streak"] >= 60 for r in samples),
                **{
                    k: sum(r[k] for r in samples)
                    for k in (
                        "minutes",
                        "both",
                        "one",
                        "prior_pair",
                        "adjusted",
                        "flat",
                    )
                },
            )
        )
    return rows


def main(root, out):
    out.mkdir(exist_ok=False)
    with ProcessPoolExecutor(16) as pool:
        results = list(pool.map(scan, product((root,), ARMS, SEEDS)))
    rows = [r for _, _, x in results for r in x]
    with (
        Path(__file__).resolve().parents[2] / "r29/metrics/results/idle.csv"
    ).open() as f:
        reference = {
            (
                (316 if r["price"] == "200" else 16) + int(r["version"] == "ask"),
                int(r["seed"]),
                r["date"],
            ): (int(r["both"]), int(r["one"]))
            for r in csv.DictReader(f)
            if r["code"] == CODE
        }
    if reference != {
        (r["arm"], r["seed"], r["date"]): (r["both"], r["one"]) for r in rows
    }:
        raise ValueError("与 R29 逐分钟证据不一致")
    write(out / "books.csv", rows)
    write(out / "groups.csv", aggregate(results))


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
