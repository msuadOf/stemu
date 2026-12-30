"""R28 两组低吸预算对照与高价组种子 2001 五股逐日复盘。"""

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
from r27.charts import gallery as old  # noqa: E402

LABELS = {
    "current": "R26 · 当前持仓",
    "opening": "R27 · 开局持仓",
    "a": "A · 持仓取小",
    "b": "B · 做 T 风险预算",
}
PAIRS = {"history": ("current", "opening"), "a": ("opening", "a"), "b": ("a", "b")}
FIELDS = ("missing_bid", "touch", "no_trade", "two")


def rename(text, key):
    # 仅替换中文锚点，避免损坏逐日 Base64。
    left, right = PAIRS[key]
    return (
        text.replace("R25 · ", "R28 · ")
        .replace("← R25 总览", "← R28 总览")
        .replace("R22 统一", LABELS[left])
        .replace(old.portal.NAMES["both"], LABELS[right])
    )


def build(root, key):
    target = root / "gallery" / key
    if target.exists():
        raise FileExistsError(target)
    target.parent.mkdir(exist_ok=True)
    with TemporaryDirectory(dir=root) as temporary:
        stage = Path(temporary)
        (stage / "both").symlink_to((root / key).resolve(strict=True))
        old.portal.build(stage, "both")
        page = stage / "gallery/both"
        for f in (page / "index.html", page / "samples.csv"):
            f.write_text(rename(f.read_text(), key))
        shutil.move(page, target)


def window(books):
    stocks, total = {}, Counter()
    for code in old.tail.CODES:
        days = []
        for d in range(1, 26):
            if (code, d) not in books:
                raise ValueError(f"缺少股票日 {code} {d}")
            r = {k: books[code, d][k] for k in FIELDS}
            if not 0 <= r["missing_bid"] <= 237:
                raise ValueError(f"缺买一超出连续竞价分钟 {code} {d}")
            total.update(r)
            days.append(r)
        stocks[code] = days
    return dict(stocks=stocks, total=dict(total))


def check_seed(sample, seed):
    if int(seed["days"]) != 125 or any(
        int(seed[k]) != sample["total"][k] for k in FIELDS
    ):
        raise ValueError(f"种子 2001 五股逐日合计与矩阵不符 {seed}")


def merge(a, b):
    if len(a) != 4 or len(b) != 4 or a[1::2] != b[::2]:
        raise ValueError("两组的候选 A 原价或高价汇总不一致")
    return a + b


def history(job):
    root, name = job
    stem = root / "long" / name / "2001"
    groups, closes, dates, books = old.tail.run_long(stem)
    ticks = defaultdict(list)
    with stem.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            if r["code"] == "000812":
                ticks[int(r["day"])].append(r)
    with stem.with_suffix(".log").open() as f:
        fills = old.details(f)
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
                end_pnl=old.tail.follow.value(lot, closes[-1])["end_pnl"],
                **old.intraday(
                    ticks[day], fills[day], market["qty"], market["missing_bid"]
                ),
            )
        )
    return dict(label=LABELS[name], rows=rows, agg=old.summarize(rows), **window(books))


def inventory(row):
    bought, sold = int(row["eligible"]), int(row["next_sold"])
    if not 0 <= sold <= bought or (sold == bought) != (row["open_bp"] == ""):
        raise ValueError(f"未售部分股数与收益率不符 {row}")
    return dict(
        unsold=bought - sold, open_bp=float(row["open_bp"]) if sold < bought else None
    )


def compare(root, key, arms):
    with (
        (root / key / "tail/groups.csv").open() as groups,
        (root / key / "metrics-results/metrics.csv").open() as metrics,
    ):
        entries = [
            r for r in csv.DictReader(groups) if r["code"] == r["scope"] == "all"
        ]
        matrix = old.paired(entries, csv.DictReader(metrics))
    # paired 已核对四档映射和分母，按原价、高价各自的基线、候选补上 T+1 未售部分。
    by_version = {(r["price"], r["version"]): r for r in entries}
    for i, row in enumerate(matrix):
        row.update(
            inventory(by_version[("original", "200")[i // 2], ("both", "learn")[i % 2]])
        )
    with (root / key / "tail/seeds.csv").open() as seeds:
        sample = [
            r
            for r in csv.DictReader(seeds)
            if r["price"] == "200" and r["code"] == "all" and r["seed"] == "2001"
        ]
    if len(sample) != 2 or {r["version"] for r in sample} != {"both", "learn"}:
        raise ValueError(f"{key} 缺少种子 2001 高价组")
    focus = json.loads((root / "gallery" / key / "focus.json").read_text())
    for side, name in enumerate(PAIRS[key]):
        seed = next(r for r in sample if r["version"] == ("both", "learn")[side])
        check_seed(arms[name], seed)
        old.check_pair(arms[name]["rows"], [r[side] for r in focus])
        short = root / key / f"arm-{316 + side}" / "2001"
        stem = root / "long" / name / "2001"
        for suffix in (".csv", ".minute"):
            previous = short.with_suffix(suffix).read_bytes()
            if not previous or not stem.with_suffix(suffix).read_bytes().startswith(
                previous
            ):
                raise ValueError(f"40 日与 25 日不一致 {key} {name} {suffix}")
    return matrix


def render(arms, matrix):
    # 沿用 R27 的同步分时、长局库存和交易日滑块。只复用经逐一核验的模板区段。
    template = (old.HERE / "index.html").read_text()
    html = (HERE / "index.html").read_text()
    patch = old.portal.gallery.patch
    for marker, start, end in [
        ("<!--STYLE-->", "<style>", "</style>"),
        ("<!--MATRIX_TABLE-->", "<details>", "</details>"),
        ("<!--CHARTS-->", '<div class="scroller"><table id="overview">', "</section>"),
        ("<!--SCRIPT-->", "const line=", "choose(group);"),
    ]:
        if template.count(start) != 1 or template.count(end) != 1:
            raise ValueError(f"R27 模板区段不唯一 {marker}")
        html = patch(
            html,
            marker,
            template[template.index(start) : template.index(end) + len(end)],
        )
    html = patch(
        html,
        "<th>总收益 / bp</th>",
        "<th>次日未售 / 股</th><th>未售收益 / bp</th><th>总收益 / bp</th>",
    )
    html = patch(html, "● 加入开局股数预算", "● 对照")
    html = patch(html, '!["base","learn"].includes(group)', 'group==="history"')
    html = patch(html, "group=key;", "group=key; drawStocks();")
    for marker, value in [("ARMS", arms), ("PAIRS", PAIRS), ("MATRIX", matrix)]:
        payload = json.dumps(
            value, ensure_ascii=False, separators=(",", ":"), allow_nan=False
        )
        html = patch(html, f"<!--{marker}-->", payload.replace("<", "\\u003c"))
    return html


def publish(root):
    target = root / "gallery/index.html"
    if target.exists():
        raise FileExistsError(target)
    print("并行 4 路复核长局分时、交割、持仓和五股盘口", flush=True)
    with ProcessPoolExecutor(4) as pool:
        arms = dict(
            zip(LABELS, pool.map(history, [(root, n) for n in LABELS]), strict=True)
        )
    if len({tuple(r["date"] for r in arm["rows"]) for arm in arms.values()}) != 1:
        raise ValueError("四版交易日历不同")
    matrix = merge(compare(root, "a", arms), compare(root, "b", arms))
    html = render(arms, matrix)
    with target.open("x") as f:
        f.write(html)


if __name__ == "__main__":
    root, key = sys.argv[1:]
    if key in ("a", "b"):
        build(Path(root), key)
    elif key == "index":
        publish(Path(root))
    else:
        raise ValueError(f"未知页面 {key}")
