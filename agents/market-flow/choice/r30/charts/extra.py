"""补充分时按实际路径去重。分别核对每个实验的原价与高价对照。"""

import csv
import filecmp
import json
import shutil
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

from compare import ARMS, HERE, CODES, encode, old, portal
from r20.charts import gallery as line  # noqa: E402

GROUPS = (
    "matched-edge",
    "edge",
    "matched-trend",
    "matched-permute",
    "matched-cross",
    "ask",
)
PRICES = ("original", "200")
NAMES = dict(
    main="主线（main）",
    value="估值同尺度",
    edge="基本面区间端点",
    trend="独立趋势偏好",
    permute="固定人数重排",
    cross="方向子单复核",
    ask="R29 折价卖一",
)
FIELDS = "days qty zero two lower no_trade bid60 frozen60 missing_bid both_missing both one active_buy active_sell".split()
TICKS = [10, *range(16, 253), 255]


def routes(group, price):
    if group not in GROUPS or price not in PRICES:
        raise ValueError(f"未知分组或价档 {group} {price}")
    if price == "original":
        return "main", group.removeprefix("matched-")
    return ("value" if group.startswith("matched-") else "main"), group


def inject(home):
    anchor = '<div class="status">'
    link = '<a class="primary" href="extra/index.html">补充分时　·　估值端点、同尺度对照与 R29　↗</a>'
    if 'href="extra/index.html"' in home or home.count(anchor) != 1:
        raise ValueError("主图廊入口缺少唯一锚点或已挂接补充页")
    return home.replace(anchor, link + "\n" + anchor)


def stats(chart, lower):
    pts = chart["pts"]
    if [t for t, *_ in pts] != TICKS or not 0 <= lower <= chart["qty"]:
        raise ValueError("补充分时的时钟或触跌量不符")
    book = old.tail.book(
        [(t, bid, ask, q, b, s) for t, _, _, q, bid, ask, b, s in pts[1:-1]]
    )
    facts = {
        k: book[k]
        for k in (
            "days",
            "zero",
            "two",
            "bid60",
            "frozen60",
            "missing_bid",
            "both_missing",
        )
    }
    spreads = [
        a - b for _, _, _, _, b, a, _, _ in pts[1:-1] if b is not None and a is not None
    ]
    facts.update(
        qty=sum(r[3] for r in pts),
        lower=int(bool(lower)),
        no_trade=int(not chart["qty"]),
        both=len(spreads),
        one=spreads.count(1),
        active_buy=sum(r[6] for r in pts),
        active_sell=sum(r[7] for r in pts),
    )
    if any(facts[k] != chart[k] for k in ("qty", "two", "zero")) or (
        facts["active_buy"],
        facts["active_sell"],
    ) != (chart["buy"], chart["sell"]):
        raise ValueError(f"分时和日线成交不符 {facts}")
    return facts


def check_row(ref, actual):
    for field in FIELDS:
        if int(ref[field]) != actual[field]:
            raise ValueError(f"独立统计与分时不一致 {field} {ref} {actual}")


def source(root, group):
    if group == "ask":
        return root.parent / "astra-r29/trial", root / "stats-tmp/ask"
    return root / group, root / group / "verified"


def jobs(root, folder):
    files = defaultdict(list)
    for group in GROUPS:
        src, _ = source(root, group)
        for arm, (p, side) in ARMS.items():
            key = p, routes(group, p)[side]
            files[key].append((src, arm))
    if len(files) != 14:
        raise ValueError("同一档位的重复路径未正确去重")
    return [
        (root, folder, p, v, sources, seed)
        for (p, v), sources in files.items()
        for seed in line.SEEDS
    ]


def pack(job):
    root, folder, price, version, sources, seed = job
    src, arm = sources[0]
    stem = src / f"arm-{arm}/{seed}"
    # 原价各组复用 main 和对应候选，高价 matched 系列复用 value。核对原始内容。
    refs = [s / f"arm-{a}/{seed}" for s, a in sources[1:]]
    if version == "main":
        refs.append(root / f"base/arm-{arm}/{seed}")
    elif version == "value":
        refs.append(root / f"value/arm-317/{seed}")
    elif price == "original" and version in ("trend", "cross", "permute", "edge"):
        refs.append(root / version / f"arm-17/{seed}")
    for other in refs:
        for ext in (".csv", ".minute"):
            if not filecmp.cmp(
                stem.with_suffix(ext), other.with_suffix(ext), shallow=False
            ):
                raise ValueError(f"重复路径的原始分时或日线不同 {stem} {other}")
    _, charts = line.read((src, arm, seed, 25))
    with stem.with_suffix(".csv").open() as f:
        bars = old.read_keyed(csv.DictReader(f), ("date", "code"))
    facts, raw = {}, {}
    dates = sorted({d for d, _ in bars})
    for (s, d, c), chart in charts.items():
        if s != seed or chart["date"] != dates[d - 1]:
            raise ValueError(f"日期或种子不一致 {stem}")
        daily = stats(chart, int(bars[chart["date"], c]["lower_qty"]))
        key = f"{c}/{d}"
        facts[key] = daily
        raw[key] = [
            dict(**daily, prev=chart["prev"], close=chart["close"]),
            encode(chart["pts"]),
        ]
    slot = f"{price}-{version}-{seed}"
    with (folder / (slot + ".js")).open("x") as f:
        f.write(
            f"window.readSeed({json.dumps(slot)},{json.dumps(raw, separators=(',', ':'), allow_nan=False)});"
        )
    return price, version, seed, dates, facts


def audit(job):
    root, group, dates, units = job
    _, folder = source(root, group)
    with (folder / "daily.csv").open() as f:
        daily = old.read_keyed(
            csv.DictReader(f), ("price", "version", "seed", "code", "date")
        )
    with (folder / "market.csv").open() as f:
        market = old.read_keyed(csv.DictReader(f), ("price", "version", "seed", "code"))
    for p in PRICES:
        for label, v in zip(("main", group), routes(group, p), strict=True):
            totals = defaultdict(Counter)
            for seed in line.SEEDS:
                for c in CODES:
                    for d, date in enumerate(dates, 1):
                        identity = p, label, str(seed), c, date
                        day = units[p, v, seed][f"{c}/{d}"]
                        check_row(daily.pop(identity), day)
                        totals["all", c].update(day)
                        totals["all", "all"].update(day)
                        totals[str(seed), "all"].update(day)
                        if c == "600101":
                            totals[str(seed), c].update(day)
            for (s, c), r in totals.items():
                check_row(market.pop((p, label, s, c)), r)
    if market or daily:
        raise ValueError(f"补充分时统计行有遗漏 {group} {len(market)} {len(daily)}")
    return group


def build(root):
    tmp = root / "gallery-tmp"
    out = tmp / "extra"
    if out.exists() or (root / "gallery/extra").exists():
        raise FileExistsError("补充分时已存在")
    with TemporaryDirectory(dir=tmp) as t:
        folder = Path(t)
        (folder / "packs").mkdir()
        tasks = jobs(root, folder / "packs")
        print(f"分时按路径去重后共 {len(tasks)} 局，24 路打包，6 路复核", flush=True)
        dates = None
        units = {}
        with ProcessPoolExecutor(24) as pool:
            for p, v, seed, days, records in pool.map(pack, tasks):
                if dates is None:
                    dates = days
                if dates != days or (p, v, seed) in units:
                    raise ValueError("日历不同或重复打包")
                units[p, v, seed] = records
            checks = [
                (
                    root,
                    g,
                    dates,
                    {k: r for k, r in units.items() if k[1] in routes(g, k[0])},
                )
                for g in GROUPS
            ]
            for g in pool.map(audit, checks):
                print(g, "两档日线及逐股、逐种子、全体汇总通过", flush=True)
        index = dict(
            names=NAMES,
            dates=dates,
            seeds=line.SEEDS,
            codes=CODES,
            groups={g: {p: routes(g, p) for p in PRICES} for g in GROUPS},
            totals={},
        )
        for p, v in dict.fromkeys((p, v) for p, v, _ in units):
            overall = Counter()
            stock = Counter()
            for seed in line.SEEDS:
                for k, r in units[p, v, seed].items():
                    overall.update(r)
                    if k.startswith("600101/"):
                        stock.update(r)
            index["totals"][p + "-" + v] = dict(**overall, zero101=stock["no_trade"])
        (folder / "index.json").write_text(
            json.dumps(
                index, separators=(",", ":"), ensure_ascii=False, allow_nan=False
            )
        )
        shutil.move(folder, out)


def page(folder):
    html = (HERE / "extra.html").read_text()
    for tag, name in (("/*公共样式*/", "style.css"), ("/*补充分时*/", "extra.js")):
        html = portal.gallery.patch(html, tag, (HERE / name).read_text())
    return portal.gallery.patch(
        html,
        "<!--补充数据-->",
        (folder / "index.json").read_text().replace("<", r"\u003c"),
    )


def publish(root):
    tmp = root / "gallery-tmp"
    home = root / "gallery/index.html"
    before = home.read_text()
    after = inject(before)
    dst = root / "gallery/extra"
    if dst.exists():
        raise FileExistsError(dst)
    with (tmp / "before-extra.html").open("x") as f:
        f.write(before)
    with (tmp / "with-extra.html").open("x") as f:
        f.write(after)
    folder = tmp / "extra"
    (folder / "index.html").write_text(page(folder))
    shutil.move(folder, dst)
    if home.read_text() != before:
        raise ValueError("主图廊已变化，保留原入口")
    (tmp / "with-extra.html").replace(home)


if __name__ == "__main__":
    task, folder = sys.argv[1:]
    {"build": build, "publish": publish}[task](Path(folder))
