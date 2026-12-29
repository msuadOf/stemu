"""从逐拍成交、真实盘口及申报记录生成离线图廊和配对指标。"""

import argparse
import csv
import json
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from statistics import median_low
from shape import aggregate, measure, pct, quantile, write

SEEDS = (7, 13, 42, 89, 503, 607, 709, *range(2001, 2006))
CODES = ("000812", "600610", "600101", "002156", "300260")
MODES = ("real", "simple")
COMMON = "day,date,code,tick"
MINUTE = (COMMON + ",prev,last,qty,amount,bid,ask,own,buy,sell").split(",")
FLOW = (COMMON + ",accepted,cancelled").split(",")
DEPTH = (
    (COMMON + ",prev").split(",")
    + [
        field + str(i)
        for px, qty in (("bid", "bq"), ("ask", "aq"))
        for i in range(1, 6)
        for field in (px, qty)
    ]
    + ["last_price", "bid_inner", "ask_inner"]
)


def levels(fields, sign, lower, upper):
    result = []
    for i in range(0, len(fields), 2):
        p, q = fields[i : i + 2]
        if p == q == "":
            continue
        if (
            not p
            or not q
            or len(result) != i // 2
            or int(q) <= 0
            or not lower <= int(p) <= upper
            or (result and (int(p) - result[-1][0]) * sign <= 0)
        ):
            raise ValueError(f"五档顺序、数量、涨跌停范围或空档错误 {fields}")
        result.append((int(p), int(q)))
    return result


def frame(book, price, lower, upper, actual=None):
    if not lower <= price <= upper:
        raise ValueError("最新价越界")
    bids, asks = book
    if bids and asks and bids[0][0] >= asks[0][0]:
        raise ValueError("连续竞价拍末买卖一交叉")
    full = len(bids) == len(asks) == 5
    targets = (min(5, price - lower), min(5, upper - price))
    visible = (
        sum(0 < price - p <= 5 for p, _ in bids),
        sum(0 < p - price <= 5 for p, _ in asks),
    )
    if actual is not None:
        for v, n, t, side in zip(visible, actual, targets, book, strict=True):
            if not v <= n <= t or (len(side) < 5 and v != n):
                raise ValueError(f"盘口内圈计数异常 {actual} {book}")
    return dict(
        full5=int(full),
        ladder5=int(full and bids[0][0] - bids[-1][0] == asks[-1][0] - asks[0][0] == 4),
        inner_visible=sum(visible),
        inner_possible=sum(targets),
        bid_shares=sum(q for p, q in bids),
        ask_shares=sum(q for p, q in asks),
    )


def window(before, after):
    # 可见价位进入、离开前五档可能仅由排名变化造成，不计作实际撤单。
    if before is None:
        return 0, 0

    def keys(book):
        return {(i, p) for i, side in enumerate(book) for p, _ in side}

    a, b = keys(before), keys(after)
    return len(b - a), len(a - b)


def card(rows, books):
    price = None
    amount = total = 0
    result = []
    for (t, last, q, value, _, _, own, _, _), book in zip(rows, books, strict=True):
        if not (16 <= t <= 252 or t in (10, 255)):
            continue
        amount += value
        total += q
        if last is not None:
            price = last
        result.append(
            dict(
                tick=t,
                last=last,
                price=price,
                qty=q,
                own=own,
                vwap=amount / total if total else None,
                book=book,
            )
        )
    return result


def read(job):
    folder, mode, seed, days = job
    path = folder / mode / str(seed)
    bars = {}
    with path.with_suffix(".csv").open() as file:
        for r in csv.DictReader(file):
            key = (r["date"], r["code"])
            if int(r["seed"]) != seed or key in bars:
                raise ValueError(f"日线种子错误或键重复 {path} {key}")
            bars[key] = r
    dates = sorted({k[0] for k in bars})
    if len(dates) != days or set(bars) != {(d, c) for d in dates for c in CODES}:
        raise ValueError(f"日线不足 {path}")
    entries = defaultdict(list)
    with (
        path.with_suffix(".minute").open() as m,
        path.with_suffix(".depth").open() as b,
        path.with_suffix(".flow").open() as f,
    ):
        readers = [csv.reader(x) for x in [m, b, f]]
        for src, header in zip(readers, [MINUTE, DEPTH, FLOW], strict=True):
            h = next(src)
            if h != header:
                raise ValueError(f"探针列名不符 {path} {h}")
        for row, depth, flow in zip(*readers, strict=True):
            day, date, code, t, prev, last, q, value, bid, ask, own, buy, sell = row
            bar = bars[date, code]
            if not (
                row[:5] == depth[:5]
                and row[:4] == flow[:4]
                and len(depth) == len(DEPTH)
                and len(flow) == len(FLOW)
                and prev == bar["prev"]
                and 1 <= int(day) <= days
                and dates[int(day) - 1] == date
            ):
                raise ValueError(f"分时或盘口键不符 {path} {row}")
            tick = int(t)
            line = (
                tick,
                int(last) if last else None,
                int(q),
                int(value),
                int(bid) if bid else None,
                int(ask) if ask else None,
                int(own),
                int(buy),
                int(sell),
            )
            entries[date, code].append((line, depth[5:], tuple(map(int, flow[4:]))))
    result = []
    for day, date in enumerate(dates, 1):
        for code in CODES:
            bar = bars[date, code]
            try:
                data = inspect(bar, entries[date, code])
            except ValueError as exc:
                raise ValueError(f"{path} 第 {day} 日 {code} {exc}") from exc
            result.append(
                dict(mode=mode, seed=seed, day=day, date=date, code=code, **data)
            )
    return result


def inspect(bar, entries):
    prev, upper, lower, high, low, close, qty = map(
        int, (bar[k] for k in ("prev", "upper", "lower", "high", "low", "close", "qty"))
    )
    rows = [x[0] for x in entries]
    stats = measure(rows)
    if (
        stats["qty"] != qty
        or (stats["close"] if qty else prev) != close
        or not lower <= low <= close <= high <= upper
    ):
        raise ValueError("分时与日 K 量价不一致")
    counts = Counter()
    books = []
    price = prev
    before = None
    for row, levels_raw, (accepted, cancelled) in entries:
        t, last, q, _, bid, ask, *_ = row
        if min(accepted, cancelled) < 0:
            raise ValueError("委托张数为负")
        if last is not None:
            if not low <= last <= high:
                raise ValueError("成交价越界")
            price = last
        if not 16 <= t <= 252:
            if any(levels_raw):
                raise ValueError("非连续竞价存在五档")
            books.append(([], []))
            continue
        book = (
            levels(levels_raw[:10], -1, lower, upper),
            levels(levels_raw[10:20], 1, lower, upper),
        )
        if (bid, ask) != tuple(
            side[0][0] if side else None for side in book
        ) or price != int(levels_raw[20]):
            raise ValueError(f"第 {t} 拍买卖一或最新价不一致")
        actual = tuple(map(int, levels_raw[21:]))
        d = frame(book, price, lower, upper, actual)
        if t == 136:
            before = None
        entered, left = window(before, book)
        before = book
        books.append(book)
        counts.update(d)
        counts.update(
            inner=sum(actual),
            inner_full=int(sum(actual) == d["inner_possible"]),
            entered=entered,
            left=left,
            accepted=accepted,
            cancelled=cancelled,
            quiet_full=int(not q and d["full5"]),
            quiet_one=int(not q and bid is not None and ask == bid + 1),
        )
    points = card(rows, books)
    for point in points:
        _, fields, flow = entries[point["tick"] - 1]
        point["inner"] = (
            list(map(int, fields[21:])) if 16 <= point["tick"] <= 252 else None
        )
        point["flow"] = flow
    return dict(
        lower=lower,
        upper=upper,
        prev=prev,
        high=high,
        low=low,
        amplitude_bp=10000 * (high - low) / prev,
        **stats,
        **counts,
        points=points,
    )


def summary(group):
    n = len(group) * 237

    def total(k):
        return sum(r[k] for r in group)

    result = aggregate(group)
    for k in ("full5", "ladder5", "inner_full"):
        result[k + "_pct"] = pct(total(k), n)
    for k in ("bid_shares", "ask_shares", "entered", "left", "accepted", "cancelled"):
        result[k + "_mean"] = total(k) / n
    result.update(
        inner_coverage_pct=pct(total("inner"), total("inner_possible")),
        quiet_full_pct=pct(total("quiet_full"), total("zero")),
        quiet_one_pct=pct(total("quiet_one"), total("zero")),
        amplitude_p50_bp=quantile([r["amplitude_bp"] for r in group], 50),
        own=total("own"),
    )
    return result


def sample(rows):
    groups = defaultdict(dict)
    for r in rows:
        key = (r["seed"], r["day"], r["code"])
        if r["mode"] in groups[key]:
            raise ValueError(f"重复样本 {key}")
        groups[key][r["mode"]] = r
    chosen = {}
    for key, pair in groups.items():
        if (
            set(pair) != set(MODES)
            or pair["real"]["date"] != pair["simple"]["date"]
            or (key[1] == 1 and pair["real"]["prev"] != pair["simple"]["prev"])
        ):
            raise ValueError(f"未对齐同种子同日同股 {key}")

    def add(key, label):
        chosen.setdefault(key, []).append(label)

    seed = min(k[0] for k in groups)
    add((seed, 1, "600610"), "固定首日")
    for c in CODES:
        keys = [k for k in sorted(groups) if k[2] == c]
        mid = median_low(groups[k]["real"]["active"] for k in keys)
        add(
            next(k for k in keys if groups[k]["real"]["active"] == mid), "Real 中位活跃"
        )
    for mode in MODES:
        for metric, label in (
            ("silent", "最长静默"),
            ("flat", "最长平价"),
            ("amplitude_bp", "振幅最大"),
            ("liquid_zig", "一分反转最多"),
        ):
            add(
                max(sorted(groups), key=lambda k: groups[k][mode][metric]),
                f"{mode} {label}",
            )
    for op, label in ((max, "五档改善最多"), (min, "五档改善最少")):
        add(
            op(
                sorted(groups),
                key=lambda k: groups[k]["simple"]["full5"] - groups[k]["real"]["full5"],
            ),
            label,
        )
    return [
        dict(label="、".join(labels), seed=k[0], day=k[1], code=k[2], pair=groups[k])
        for k, labels in chosen.items()
    ]


def main(root, seeds, days):
    jobs = [(root, mode, s, days) for mode in MODES for s in seeds]
    workers = min(24, len(jobs))
    print(f"分时和盘口核对 {workers} 路，共 {len(jobs)} 局", flush=True)
    with ProcessPoolExecutor(workers) as pool:
        rows = [r for batch in pool.map(read, jobs) for r in batch]
    selection = sample(rows)
    out = root / "charts"
    out.mkdir(exist_ok=True)
    write(
        out / "daily.csv",
        [{k: v for k, v in r.items() if k not in ("points", "gaps")} for r in rows],
    )
    write(
        out / "samples.csv",
        [{k: v for k, v in s.items() if k != "pair"} for s in selection],
    )
    table = []
    seeded = []
    for mode in MODES:
        m = [r for r in rows if r["mode"] == mode]
        for code in ("all", *CODES):
            group = m if code == "all" else [r for r in m if r["code"] == code]
            record = dict(mode=mode, code=code, **summary(group))
            table.append(record)
            for s in seeds:
                seeded.append(
                    dict(
                        mode=mode,
                        code=code,
                        seed=s,
                        **summary([r for r in group if r["seed"] == s]),
                    )
                )
            if code == "all":
                print(
                    mode,
                    {
                        k: record[k]
                        for k in (
                            "days",
                            "full5_pct",
                            "ladder5_pct",
                            "inner_coverage_pct",
                            "zero_pct",
                            "own",
                        )
                    },
                )
    write(out / "summary.csv", table)
    write(out / "seeds.csv", seeded)
    for s in selection:
        for r in s["pair"].values():
            del r["gaps"]
    data = json.dumps(
        selection, ensure_ascii=False, allow_nan=False, separators=(",", ":")
    ).replace("<", r"\u003c")
    source = Path(__file__).with_name("gallery.html").read_text()
    if source.count("<!--SAMPLES-->") != 1:
        raise ValueError("模板缺少唯一入口")
    (out / "index.html").write_text(source.replace("<!--SAMPLES-->", data))
    print(len(selection), "组配对样本", out / "index.html")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("root", type=Path)
    p.add_argument(
        "--seeds", type=lambda s: tuple(map(int, s.split(","))), default=SEEDS
    )
    p.add_argument("--days", type=int, default=5)
    args = p.parse_args()
    if len(set(args.seeds)) != len(args.seeds) or args.days < 1:
        p.error("种子重复或日数无效")
    main(args.root, args.seeds, args.days)
