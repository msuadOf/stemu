"""R22 机构计划委托与成交对照，按股票日独立压缩，浏览时离线解包。"""

import argparse
import base64
import csv
import gzip
import json
import sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from statistics import median_low

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from r20.charts import gallery as g  # noqa: E402


def parse(lines, days):
    """只追踪连续期受理的方向计划。O 受理没有委托编号，多解时显式报错。"""
    by_day = defaultdict(lambda: dict(orders=[], market={}))
    accepted = {}
    serials = {}
    remaining = {}
    for line in lines:
        if not line.startswith("O,"):
            continue
        _, day, tick, stock, role, b, s, size, *rest = line.strip().split(",")
        d, t, i, qty = map(int, (day, tick, stock, size))
        if not (1 <= d <= days and 1 <= t <= 255 and 0 <= i < len(g.CODES) and qty > 0):
            raise ValueError(f"委托或成交时钟、股数或股票错误 {line}")
        if not 16 <= t <= 252:
            continue
        detail = by_day[d, g.CODES[i]]
        if role == "N":
            if b == "P":
                (owner,) = rest
                key = d, t, i, int(owner), s
                if s not in ("B", "S") or key in accepted:
                    raise ValueError(f"计划受理方向错误或无法唯一识别 {line}")
                ticket = [t, int(owner), s, qty, []]
                accepted[key] = ticket
                remaining[key] = qty
                detail["orders"].append(ticket)
            continue
        buyer, seller, bt, st, price, bo, so = map(int, rest)
        if role not in ("B", "S") or price <= 0 or not (1 <= bt <= t and 1 <= st <= t):
            raise ValueError(f"连续期成交方向、价格或受理时间错误 {line}")
        if buyer != seller:
            detail["market"].setdefault(str(t), [0, 0])[int(role == "S")] += qty
        for side, owner, motive, start, serial in (
            ("B", buyer, b, bt, bo),
            ("S", seller, s, st, so),
        ):
            if motive != "P" or start < 16:
                continue
            key = d, start, i, owner, side
            if key not in accepted or (role == side and start != t):
                raise ValueError(f"无对应受理或跨拍主动成交 {line}")
            remaining[key] -= qty
            if remaining[key] < 0 or serials.setdefault(key, serial) != serial:
                raise ValueError(f"原单余量或委托编号不符 {line}")
            if buyer != seller:
                accepted[key][4].append([t, qty, price, "A" if role == side else "P"])
    return dict(by_day)


def enrich(chart, detail):
    """按股数计主动、被动、跨拍成交，独立复核全天连续撮合异户成交方向与总量。"""
    chart.update(detail, accepted=0, active=0, passive=0, delayed=0, max_delay=0)
    market = {
        str(t): [buy, sell]
        for t, _, _, _, _, _, buy, sell in chart["pts"]
        if buy or sell
    }
    if detail["market"] != market:
        raise ValueError("连续期 O 异户主动买卖与分钟数据不符")
    for start, _, _, qty, fills in chart["orders"]:
        chart["accepted"] += qty
        for t, size, _, direction in fills:
            chart["active" if direction == "A" else "passive"] += size
            if t > start:
                chart["delayed"] += size
                chart["max_delay"] = max(chart["max_delay"], t - start)


def encode(data):
    packed = json.dumps(data, allow_nan=False, separators=(",", ":")).encode()
    return base64.b64encode(gzip.compress(packed, compresslevel=3, mtime=0)).decode(
        "ascii"
    )


def load(job):
    root, base, seed, days = job
    groups = []
    for arm in (base, base + 1):
        _, charts = g.read((root, arm, seed, days))
        with (root / f"arm-{arm}" / f"{seed}.log").open() as log:
            records = parse(log, days)
        for (_, day, code), chart in charts.items():
            chart.pop("review", None)
            enrich(chart, records.pop((day, code), dict(orders=[], market={})))
            del chart["market"]
        if records:
            raise ValueError(f"有逐笔记录缺少当日分时 {arm} {seed}")
        groups.append(charts)
    result = {}
    for key, pair in g.compare(*groups).items():
        blob = encode(pair)
        stats = tuple(
            {
                k: r[k]
                for k in "date zero two prev close active passive accepted delayed max_delay".split()
            }
            for r in pair
        )
        result[key] = stats, blob
    return result


def choose(groups):
    """保留五股典型日，另选差值极端与记忆组跨拍成交样本。"""
    out = defaultdict(list)
    if g.FIXED in groups:
        out[g.FIXED].append("固定复核")
    keys = sorted(groups)
    for code in g.CODES:
        subset = [k for k in keys if k[2] == code]
        med = median_low(groups[k][0]["zero"] for k in subset)
        out[next(k for k in subset if groups[k][0]["zero"] == med)].append(
            "基线零量分钟中位"
        )
    for name, field in (
        ("双向分钟", "two"),
        ("计划主动股数", "active"),
        ("跨拍成交股数", "delayed"),
    ):
        for sign, word in ((1, "增幅"), (-1, "减幅")):

            def diff(key):
                a, b = groups[key]
                return sign * (b[field] - a[field])

            key = max(keys, key=diff)
            if diff(key) > 0:
                out[key].append(name + word + "最大")
    for idx, label in enumerate(("基线", "记忆")):
        for field, name in (
            ("max_delay", "成交等待最久"),
            ("active", "计划主动量最大"),
        ):
            key = max(keys, key=lambda k: groups[k][idx][field])
            if groups[key][idx][field]:
                out[key].append(label + name)

        def movement(k):
            bar = groups[k][idx]
            return abs(bar["close"] / bar["prev"] - 1)

        out[max(keys, key=movement)].append(label + "收盘绝对涨跌幅最大")
    return out


def main(root, seeds=g.SEEDS, days=25):
    if not seeds or len(set(seeds)) != len(seeds) or days < 1:
        raise ValueError("需要不重复的种子和正交易日数")
    workers = min(24, len(seeds) * 2)
    print(f"R22 图廊逐笔与分时核对，{workers} 路", flush=True)
    data = {}
    samples = []
    rows = []
    jobs = [(root, base, seed, days) for base in (16, 316) for seed in seeds]
    with ProcessPoolExecutor(workers) as pool:
        pending = {job[1:3]: pool.submit(load, job) for job in jobs}
        for price, base in (("original", 16), ("200", 316)):
            groups = {}
            blocks = {}
            for seed in seeds:
                for key, (stats, blob) in pending.pop((base, seed)).result().items():
                    groups[key] = stats
                    blocks["/".join(map(str, key))] = blob
                    for version, fields in zip(("base", "memory"), stats, strict=True):
                        rows.append(
                            dict(
                                price=price,
                                seed=seed,
                                day=key[1],
                                code=key[2],
                                version=version,
                                **fields,
                            )
                        )
            highlights = []
            for num, ((seed, day, code), labels) in enumerate(
                choose(groups).items(), 1
            ):
                row = dict(
                    price=price,
                    id=num,
                    seed=seed,
                    day=day,
                    code=code,
                    labels="、".join(labels),
                )
                samples.append(row)
                highlights.append(row)
            data[price] = dict(samples=highlights, blocks=blocks)
            print(
                f"{price} 核对 {len(groups)} 组，其中精选 {len(highlights)} 组",
                flush=True,
            )
    out = root / "charts"
    out.mkdir(exist_ok=True)
    template = (HERE / "index.html").read_text()
    if template.count("<!--DATA-->") != 1:
        raise ValueError("图廊缺少唯一数据入口")
    text = json.dumps(
        dict(days=days, seeds=seeds, codes=g.CODES, data=data),
        ensure_ascii=False,
        separators=(",", ":"),
        allow_nan=False,
    )
    for name, series in (("samples", samples), ("daily", rows)):
        with (out / f"{name}.csv").open("w") as f:
            writer = csv.DictWriter(f, fieldnames=series[0], lineterminator="\n")
            writer.writeheader()
            writer.writerows(series)
    (out / "index.html").write_text(
        template.replace("<!--DATA-->", text.replace("<", r"\u003c"))
    )


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("root", type=Path)
    cli.add_argument("--seeds", type=int, nargs="+", default=g.SEEDS)
    cli.add_argument("--days", type=int, default=25)
    main(**vars(cli.parse_args()))
