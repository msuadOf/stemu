"""R35 逐笔核验、五组同日联动对照。"""

import csv
import json
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r31.lab import cards  # noqa: E402

VERSIONS = ("base", "bp_offset", "retail_2x", "combo", "wide10")
TICKS = [10, *range(16, 253), 255]


def nearest(values):
    """有成交分钟的第九十分位数，取最近秩。"""
    return sorted(values)[(9 * len(values) - 1) // 10] if values else None


def spread(prices, prev):
    return (max(prices) - min(prices)) * 10000 / prev if prices else None


def frame(chart, lines, day, stock):
    pts = chart["pts"]
    if [p[0] for p in pts] != TICKS or chart["prev"] <= 0:
        raise ValueError("日内时钟或昨收无效")
    # 复用逐拍主买、主卖和集合总量对账。集合逐笔仅展示买卖双方，不标主动。
    rows = [
        r
        for r in lines
        if r.startswith(f"O,{day},") and int(r.split(",", 4)[3]) == stock
    ]
    cards.trace(rows, day, stock, pts)
    legs = {t: [] for t in TICKS}
    for line in rows:
        r = line.split(",")
        if r[4] == "N":
            continue
        t = int(r[2])
        if (
            (r[4] == "A") != (t in (10, 255))
            or int(r[12]) <= 0
            or r[5] not in ("P", "T", "R", "H")
            or r[6] not in ("P", "T", "R", "H")
        ):
            raise ValueError(f"逐笔身份、时段或价格异常 {line}")
        legs[t].append([r[4], int(r[8]), r[5], int(r[9]), r[6], int(r[7]), int(r[12])])
    all_px = []
    spans = []
    for t, last, _, qty, *_ in pts:
        prices = [leg[-1] for leg in legs[t]]
        if prices:
            if last != prices[-1]:
                raise ValueError(f"第 {t} 拍末价不符")
            all_px.extend(prices)
            if t not in (10, 255):
                spans.append(spread(prices, chart["prev"]))
        elif qty:
            raise ValueError(f"第 {t} 拍缺成交")
    if (
        chart["zero"] + len(spans) != 237
        or sum(p[3] for p in pts) != chart["qty"]
        or sum(bool(p[6] and p[7]) for p in pts) != chart["two"]
        or (all_px[-1] if all_px else chart["prev"]) != chart["close"]
    ):
        raise ValueError("逐笔与全日或连续竞价汇总不符")
    return dict(
        date=chart["date"],
        prev=chart["prev"],
        close=chart["close"],
        qty=chart["qty"],
        two=chart["two"],
        pts=[
            [t, last, qty, bid, ask, buy, sell]
            for t, last, _, qty, bid, ask, buy, sell in pts
        ],
        legs=list(legs.values()),
        daily=spread(all_px, chart["prev"]),
        active=len(spans),
        p90=nearest(spans),
    )


def join(group, day, expected=4):
    if (
        len(group) != expected
        or len({r["date"] for r in group}) != 1
        or (day == 1 and len({r["prev"] for r in group}) != 1)
    ):
        raise ValueError("缺少版本、日期或初价不符")
    return group


def load(job):
    root, v, a, s, d, c = job
    _, charts = cards.read((root / v, a, s, 25))
    chart = charts[s, d, c]
    with (root / v / f"arm-{a}" / f"{s}.log").open() as f:
        return frame(chart, f, d, cards.CODES.index(c))


def html(data):
    values = json.dumps(
        data, ensure_ascii=False, separators=(",", ":"), allow_nan=False
    ).replace("<", "\\u003c")
    page = Path(__file__).with_name("gallery.html").read_text()
    if page.count("__DATA__") != 1:
        raise ValueError("图廊模板缺少唯一数据入口")
    result = page.replace("__DATA__", values)
    if len(result.encode()) >= 1000000:
        raise ValueError(f"图廊过大 {len(result.encode())}")
    return result


def reconcile(r, daily):
    expected = dict(
        prev=r["prev"],
        minutes=237,
        zero=237 - r["active"],
        minute_n=r["active"],
        two=r["two"],
    )
    if any(int(daily[k]) != v for k, v in expected.items()):
        raise ValueError(f"覆盖或成交与独立复算不一致 {daily}")
    for field, key in [("day_p50", "daily"), ("minute_p90", "p90")]:
        value = None if daily[field] == "" else float(daily[field])
        if (None if r[key] is None else round(r[key], 5)) != value:
            raise ValueError(f"{field} 与独立复算不一致 {daily}")


def references(root):
    samples = {}
    with (root / "final/daily.csv").open() as f:
        for r in csv.DictReader(f):
            key = r["version"], int(r["arm"]), int(r["seed"]), int(r["day"]), r["code"]
            if key in samples:
                raise ValueError(f"重复股票日 {key}")
            samples[key] = r
    market = {}
    with (root / "final/market.csv").open() as f:
        for r in csv.DictReader(f):
            key = int(r["arm"]), r["version"]
            if r["version"] not in VERSIONS:
                continue
            if key in market or int(r["days"]) != 875 or int(r["minutes"]) != 237 * 875:
                raise ValueError(f"重复版本或缺股票日 {key}")
            market[key] = [
                float(r[k])
                for k in (
                    "zero_pct",
                    "minute_p90",
                    "day_all_p50",
                    "spread_p50",
                    "jump100",
                )
            ]
    return samples, [
        [arm, i, *market[arm, v]] for arm in (16, 316) for i, v in enumerate(VERSIONS)
    ]


def export(root, out, cases):
    versions = VERSIONS
    stats, summary = references(root)
    jobs = [(root, v, a, s, d, c) for a, s, d, c, *_ in cases for v in versions]
    print(f"{len(jobs)} 个股票日，至多 16 路逐笔核对", flush=True)
    with ProcessPoolExecutor(min(16, len(jobs))) as p:
        records = list(p.map(load, jobs))
    payload = []
    for i, case in enumerate(cases):
        n = len(versions)
        group = join(records[n * i : n * (i + 1)], case[2], n)
        for v, r in zip(versions, group, strict=True):
            reconcile(r, stats[v, *case[:4]])
            # 时钟与分方向成交量可从拍序和逐笔还原，避免重复占用离线文件。
            r["pts"] = [[p[1], p[3], p[4]] for p in r["pts"]]
        payload.append([case, group])
        print(case, [(r["active"], r["daily"], r["p90"]) for r in group], flush=True)
    text = html([payload, summary])
    out.mkdir()
    (out / "index.html").write_text(text)
    print(f"共 {len(text.encode())} 字节")


if __name__ == "__main__":
    root, out = map(Path, sys.argv[1:])
    cases = json.loads(Path(__file__).with_name("cases.json").read_text())
    export(root, out, cases)
