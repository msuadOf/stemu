"""R27 两条预算实验的分时对照和 000812 八版 40 日复盘。"""

import csv
import json
import shutil
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from r25.charts import portal  # noqa: E402
from r26.tail import tail  # noqa: E402

LABELS = {
    "base": ("R25 组合", "R25 组合 + 开局股数预算"),
    "learn": ("R26 学习", "R26 学习 + 开局股数预算"),
    "main": ("main", "main + 开局股数预算"),
    "visible": ("可见价风控", "可见价风控 + 开局股数预算"),
}
PAIRS = {
    "base": ("both", "baseNew"),
    "learn": ("learn", "learnNew"),
    "main": ("main", "mainNew"),
    "visible": ("visible", "visibleNew"),
}
GRIDS = ("base", "learn")


def rename(text, name):
    # 限定中文和标点锚点，避免改动内嵌的 Base64 分时数据。
    baseline, budget = LABELS[name]
    return (
        text.replace("R25 · ", "R27 · ")
        .replace("← R25 总览", "← R27 总览")
        .replace("R22 统一", baseline)
        .replace(portal.NAMES["both"], budget)
    )


def build(root, name):
    target = root / "gallery" / name
    if target.exists():
        raise FileExistsError(target)
    target.parent.mkdir(exist_ok=True)
    # 复用 R25 的矩阵、逐笔和同步事件核验，仅在新的临时目录内借用其版式名称。
    with TemporaryDirectory(dir=root) as temporary:
        stage = Path(temporary)
        (stage / "both").symlink_to((root / name).resolve(strict=True))
        portal.build(stage, "both")
        page = stage / "gallery/both"
        for f in (page / "index.html", page / "samples.csv"):
            f.write_text(rename(f.read_text(), name))
        shutil.move(page, target)


def details(lines):
    by_day = defaultdict(Counter)
    for line in lines:
        if not line.startswith("O,"):
            continue
        v = line.split(",")
        if v[4] == "N" or v[3] != "0" or v[5] != "T" or v[8] != "512":
            continue
        if v[9] == v[8] or v[4] not in ("B", "S", "A"):
            raise ValueError(f"买入成交对手或方向异常 {line}")
        d, tick, q = int(v[1]), int(v[2]), int(v[7])
        if not 1 <= d <= 40 or q <= 0:
            raise ValueError(f"日期或股数错误 {line}")
        by_day[d][tick] += q
    return by_day


def intraday(rows, buys, qty, missing):
    if len(rows) != 255:
        raise ValueError("需要完整 255 拍")
    prev = int(rows[0]["prev"])
    points = []
    used = dict(buys)
    for t, r in enumerate(rows, 1):
        q = int(r["qty"])
        p, bid, ask = (int(r[k]) if r[k] else None for k in ("last", "bid", "ask"))
        if (
            int(r["tick"]) != t
            or int(r["prev"]) != prev
            or prev <= 0
            or q < 0
            or bool(q) != (p is not None)
            or any(x is not None and x <= 0 for x in (p, bid, ask))
        ):
            raise ValueError(f"分时数据异常 {r}")
        if not (16 <= t <= 252 or t in (10, 255)):
            if q:
                raise ValueError(f"非成交拍出现成交 {t}")
            continue
        hit = used.pop(t, 0)
        if not 0 <= hit <= q:
            raise ValueError(f"512 户买入超过当拍成交 {t}")
        points.append([t, p, q, bid, ask, hit])
    if (
        used
        or sum(r[2] for r in points) != qty
        or sum(r[3] is None for r in points[1:-1]) != missing
    ):
        raise ValueError("做 T 成交时点、成交量或缺买一统计不符")
    return dict(points=points, prev=prev)


def summarize(rows):
    if len(rows) != 40:
        raise ValueError("缺少完整 40 日")
    return dict(
        **{
            k: sum(r[k] for r in rows[25:39])
            for k in ("bought", "bought_all", "next_sold", "end_pnl")
        },
        **{k: sum(r[k] for r in rows) for k in ("missing", "touch")},
        zero=sum(not r["qty"] for r in rows),
        held=rows[-1]["held"],
        close=rows[-1]["close"],
    )


def check_pair(rows, points):
    for r, (_, t, q, touch, close) in zip(rows[20:25], points, strict=True):
        if (r["qty"], r["bought_T"], r["touch"], r["close"]) != (
            q,
            t,
            int(touch > 0),
            close,
        ):
            raise ValueError("第 21–25 日做 T、成交或收盘与 25 日矩阵不符")


def history(job):
    root, name, side = job
    stem = root / "long" / PAIRS[name][side] / "2001"
    groups, closes, dates, books = tail.run_long(stem)
    ticks = defaultdict(list)
    with stem.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            if r["code"] == "000812":
                ticks[int(r["day"])].append(r)
    with stem.with_suffix(".log").open() as f:
        fills = details(f)
    rows = []
    for day, lot in enumerate(groups[512], 1):
        market = books["000812", day]
        bought = lot["sold_final"] + lot["end_qty"]
        bought_all = sum(
            records[day - 1]["sold_final"] + records[day - 1]["end_qty"]
            for records in groups.values()
        )
        my_t = sum(fills[day].values())
        if (
            day < 40 and my_t != lot["T"]
        ) or not 0 <= my_t <= bought <= bought_all <= market["qty"]:
            raise ValueError(f"机构买入与交割不符 {stem} 第 {day} 日")
        rows.append(
            dict(
                date=dates[day - 1],
                close=closes[day - 1],
                qty=market["qty"],
                missing=market["missing_bid"],
                touch=market["touch"],
                two=market["two"],
                held=lot["holding"],
                sold=lot["day_sell"],
                bought=bought,
                bought_all=bought_all,
                bought_T=market["T_all"],
                my_t=my_t,
                next_sold=lot["next_sold"] if day < 40 else None,
                end_pnl=tail.follow.value(lot, closes[-1])["end_pnl"],
                **intraday(
                    ticks[day], fills[day], market["qty"], market["missing_bid"]
                ),
            )
        )
    if name in GRIDS:
        short = root / name / f"arm-{316 + side}" / "2001"
        for suffix in (".csv", ".minute"):
            previous = short.with_suffix(suffix).read_bytes()
            if not previous or not stem.with_suffix(suffix).read_bytes().startswith(
                previous
            ):
                raise ValueError(f"40 日与 25 日不一致 {name} {side} {suffix}")
        facts = json.loads((root / "gallery" / name / "focus.json").read_text())
        check_pair(rows, [r[side] for r in facts])
    return dict(label=LABELS[name][side], rows=rows, agg=summarize(rows))


def paired(groups, metrics):
    # R26 盘口工具统一用 both 与 learn 指代每组的左右两版。按映射严格查回各自的 arm。
    labels = {
        ("original", "both"): 16,
        ("original", "learn"): 17,
        ("200", "both"): 316,
        ("200", "learn"): 317,
    }
    market = [r for r in metrics if r["code"] == "all"]
    reference = {int(r["arm"]): r for r in market}
    entries = [r for r in groups if r["scope"] == r["code"] == "all"]
    if (
        len(market) != 4
        or len(entries) != 4
        or reference.keys() != set(labels.values())
    ):
        raise ValueError("需要两版双价格矩阵")
    result = {}
    for r in entries:
        arm = labels[r["price"], r["version"]]
        ref = reference[arm]
        if arm in result or int(r["days"]) != 3375 or int(r["events"]) != 3240:
            raise ValueError(f"重复版本或股票日数不符 {arm}")
        if int(r["touch"]) != int(ref["lower"]) or any(
            int(r[k]) != int(ref[k])
            for k in ("days", "two", "no_trade", "eligible", "next_sold")
        ):
            raise ValueError(f"分时与退出表不一致 {arm}")
        bought, sold = int(r["eligible"]), int(r["next_sold"])
        if (
            not 0 <= sold <= bought
            or not bought
            or abs(100 * sold / bought - float(r["sold_pct"])) > 1e-6
        ):
            raise ValueError(f"次日退出比例异常 {arm}")
        result[arm] = dict(
            **{
                k: int(r[k])
                for k in (
                    "two",
                    "missing_bid",
                    "bid60",
                    "frozen60",
                    "touch",
                    "no_trade",
                    "next_sold",
                )
            },
            sold_pct=float(r["sold_pct"]),
            total_bp=float(r["total_bp"]),
        )
    return [result[a] for a in labels.values()]


def overview(root):
    rows = []
    for name in GRIDS:
        with (
            (root / name / "tail/groups.csv").open() as groups,
            (root / name / "metrics-results/metrics.csv").open() as metrics,
        ):
            rows.extend(paired(csv.DictReader(groups), csv.DictReader(metrics)))
    return rows


def publish(root):
    target = root / "gallery/index.html"
    if target.exists():
        raise FileExistsError(target)
    jobs = [(root, k, i) for k in LABELS for i in (0, 1)]
    print("并行 8 路逐批核验 40 日、盘口、交割与 512 户库存", flush=True)
    data = {k: [] for k in LABELS}
    with ProcessPoolExecutor(8) as pool:
        for (_, k, _), result in zip(jobs, pool.map(history, jobs), strict=True):
            data[k].append(result)
    dates = {
        tuple(r["date"] for r in arm["rows"]) for pair in data.values() for arm in pair
    }
    if len(dates) != 1:
        raise ValueError("八版交易日历不同")
    html = (HERE / "index.html").read_text()
    body = json.dumps(data, ensure_ascii=False, separators=(",", ":"))
    html = portal.gallery.patch(html, "<!--DATA-->", body)
    html = portal.gallery.patch(
        html, "<!--MATRIX-->", json.dumps(overview(root), allow_nan=False)
    )
    with target.open("x") as f:
        f.write(html)


if __name__ == "__main__":
    root, name = sys.argv[1:]
    if name in GRIDS:
        build(Path(root), name)
    elif name == "index":
        publish(Path(root))
    else:
        raise ValueError(f"未知版本 {name}")
