"""离线浏览 R29 主线与单变量实验，按证券和分钟核对两档 27 种子。"""

import csv
import json
import re
import shutil
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from r25.charts import portal  # noqa: E402
from r26.tail import tail  # noqa: E402

FIELDS = "two missing_bid both_missing bid60 frozen60 touch no_trade".split()


def relabel(text, label):
    # 只替换带中文或非 ASCII 符号的锚点，压缩数据是 Base64。
    return (
        text.replace("R25 · ", "R29 · ")
        .replace("← R25 总览", "← R29 总览")
        .replace("R22 统一", "main")
        .replace(portal.NAMES["both"], label)
        .replace("做 T 买入 · 受理 / 异户实成", "做 T 买入 · 申报 / 异户实成")
    )


def build(root, label):
    target = root / "gallery/trial"
    if target.exists():
        raise FileExistsError(target)
    target.parent.mkdir(exist_ok=True)
    with TemporaryDirectory(dir=root / "view-tmp") as temp:
        stage = Path(temp)
        (stage / "both").symlink_to((root / "trial").resolve(strict=True))
        portal.build(stage, "both")
        page = stage / "gallery/both"
        for file in (page / "index.html", page / "samples.csv"):
            file.write_text(relabel(file.read_text(), label))
        (page / "label.txt").write_text(label)
        shutil.move(page, target)


def minute(row):
    _, bid, ask, qty, buy, sell = row
    if bid is None:
        if qty:
            return "B" if buy and sell else "G"
        return "E" if ask is None else "Q"
    return "T" if buy and sell else "."


def summarize(stocks):
    if stocks.keys() != set(tail.CODES):
        raise ValueError("五股不齐")
    totals = {
        field: sum(d[field] for days in stocks.values() for d in days)
        for field in FIELDS
    }
    totals["cv"] = portal.metrics.cv(
        [sum(d["two"] for d in days) for days in stocks.values()]
    )
    return totals


def check(actual, ref):
    for field, v in actual.items():
        if field == "cv":
            good = (
                ref[field] == ""
                if v is None
                else abs(float(ref[field]) - v) <= 0.00000051
            )
        else:
            good = int(ref[field]) == v
        if not good:
            raise ValueError(f"分时与汇总不同 {field} {v} {ref[field]}")


def read_keyed(lines, keys):
    out = {}
    for row in lines:
        key = tuple(row[k] for k in keys)
        if key in out:
            raise ValueError(f"重复数据 {key}")
        out[key] = row
    return out


def scan(job):
    path, arm, seed = job
    stem = path / f"arm-{arm}" / str(seed)
    with stem.with_suffix(".csv").open() as f:
        bars = read_keyed(csv.DictReader(f), ("date", "code"))
    dates = sorted({date for date, _ in bars})
    if len(dates) != 25 or len(bars) != 125:
        raise ValueError(f"缺失股票日 {stem}")
    ticks = {(c, d): [] for c in tail.CODES for d in range(1, 26)}
    with stem.with_suffix(".minute").open() as f:
        reader = csv.reader(f)
        if next(reader) != tail.HEADER:
            raise ValueError("分时表头不同")
        for day, date, c, t, _, _, q, _, bid, ask, _, buy, sell in reader:
            d, t = int(day), int(t)
            if not 1 <= d <= 25 or dates[d - 1] != date or not 1 <= t <= 255:
                raise ValueError(f"日历错位 {stem} {day} {date} {t}")
            if 16 <= t <= 252:
                ticks[c, d].append(
                    (
                        t,
                        int(bid) if bid else None,
                        int(ask) if ask else None,
                        int(q),
                        int(buy),
                        int(sell),
                    )
                )
    stocks = {c: [] for c in tail.CODES}
    for (c, d), series in ticks.items():
        bar = bars[dates[d - 1], c]
        if int(bar["seed"]) != seed or not 0 <= int(bar["lower_qty"]) <= int(
            bar["qty"]
        ):
            raise ValueError(f"种子或成交量不符 {stem} {c} {d}")
        r = tail.book(series)
        r.update(
            no_trade=int(int(bar["qty"]) == 0), touch=int(int(bar["lower_qty"]) > 0)
        )
        stocks[c].append(
            dict(
                {field: r[field] for field in FIELDS},
                timeline="".join(map(minute, series)),
            )
        )
    return dates, stocks


def data(path):
    def rows(file):
        with (path / file).open() as f:
            return [
                x
                for x in csv.DictReader(f)
                if x["code"] == "all" and x.get("scope", "all") == "all"
            ]

    seeds = read_keyed(rows("tail/seeds.csv"), ("price", "version", "seed"))
    totals = read_keyed(rows("tail/groups.csv"), ("price", "version"))
    metrics = read_keyed(rows("metrics-results/metrics.csv"), ("arm",))
    raw = read_keyed(rows("metrics-results/metrics_seeds.csv"), ("arm", "seed"))
    out = {"200": [None, None], "original": [None, None]}
    arms = portal.gallery.ARMS
    jobs = [(path, arm, seed) for arm in arms for seed in tail.SEEDS]
    print(f"逐拍重建 {len(jobs)} 局，24 路，核对跨股 CV 及盘口指标", flush=True)
    with ProcessPoolExecutor(24) as pool:
        all_rows = list(pool.map(scan, jobs))
    dates = all_rows[0][0]
    for arm, (price, side) in arms.items():
        version = tail.VERSIONS[side]
        combined = {c: [] for c in tail.CODES}
        sample = {}
        for (_, a, s), (calendar, stocks) in zip(jobs, all_rows, strict=True):
            if calendar != dates:
                raise ValueError("交易日历不同")
            if a != arm:
                continue
            summary = summarize(stocks)
            ref = seeds.pop((price, version, str(s)))
            check(summary, {**ref, "cv": raw.pop((str(arm), str(s)))["cv"]})
            sample[s] = dict(summary=summary, stocks=stocks)
            for c in stocks:
                combined[c].extend(stocks[c])
        summary = summarize(combined)
        ref = totals.pop((price, version))
        check(summary, {**ref, "cv": metrics.pop((str(arm),))["cv"]})
        out[price][side] = dict(summary=summary, sample=sample)
    if seeds or totals or metrics or raw:
        raise ValueError("存在未核对分组")
    return dict(dates=dates, prices=out, codes=tail.CODES, seeds=tail.SEEDS)


REASONS = {
    "not_due": "尚未到观察时点",
    "skip": "到点未观察",
    "attention": "到点者均未观察",
    "mixed": "观察户有多种原因",
    "shares": "在手不足一手",
    "invalid": "观察价或前收无效",
    "closed": "证券未开放",
    "plan_op": "本拍计划发单或撤单",
    "pending_plan": "计划委托待确认",
    "sell_branch": "进入卖出分支",
    "plan_pause": "计划暂停",
    "urgent_sell": "紧急卖出",
    "risk": "风险压力暂停",
    "adverse": "逆向波动暂停",
    "seal_risk": "回避封单风险",
    "buy_range": "主动买价越界",
    "decline_cross": "未选择主动跨价",
    "cross_threshold": "未过主动成交阈值",
    "dip_price": "未形成低吸被动价",
    "dip_self": "低吸与本人委托冲突",
    "narrow_price": "未形成窄幅被动价",
    "own_ask": "触及本人同拍卖价",
    "narrow_self": "窄幅单与本人委托冲突",
    "dip_budget": "低吸预算不足一手",
    "narrow_budget": "窄幅预算不足一手",
    "cash": "无可用资金",
    "small": "窄幅量不足一手",
    "floor_signal": "封跌时未触发低吸且无窄幅报价",
    "ceiling": "封涨时未进入买入",
    "narrow_wait": "窄幅未抽到报价",
}


def pressure_row(row):
    tick, i, observed, edge = (
        int(row[k]) for k in ("tick", "stock", "observed", "clear_edge")
    )
    cat = row["category"]
    counts = json.loads(row["details"])
    active = set(counts) - {"not_due", "skip"}
    if not active:
        expected = "attention" if "skip" in counts else "not_due"
    else:
        expected = "mixed" if len(active) > 1 else next(iter(active))
    if (
        not 1 <= tick <= 25 * 255
        or not 16 <= tick % 255 <= 252
        or not 0 <= i < 5
        or not set(counts) <= REASONS.keys() - {"attention", "mixed"}
        or cat != expected
        or any(type(v) is not int or v <= 0 for v in counts.values())
        or sum(counts.values()) != 25
        or not 0 <= edge <= observed
        or observed != sum(counts[k] for k in active)
    ):
        raise ValueError(f"上游归因或观察户数异常 {row}")
    return [tick, i, cat, observed, edge, counts]


def pressure(path):
    with (path / "causes.csv").open() as f:
        records = [pressure_row(row) for row in csv.DictReader(f)]
    keys = {(t, i) for t, i, *_ in records}
    with (path / "windows.csv").open() as f:
        windows = read_keyed(csv.DictReader(f), ("tick", "stock"))
    if (
        len(keys) != len(records)
        or len(records) != 5914
        or len(windows) != 6332
        or keys
        != {
            (int(t), int(i))
            for (t, i), r in windows.items()
            if r["window"] == "upstream"
        }
        or sum(r["window"] == "learn" for r in windows.values()) != 133
        or sum(r["window"] == "budget" for r in windows.values()) != 285
    ):
        raise ValueError("高价种子 2001 的 R28 B 压力样本总数或拆分不符")
    summary = json.loads((path / "summary.json").read_text())
    if (
        summary["version"] != "stress"
        or summary["gaps"] != 6483
        or Counter(r[2] for r in records) != summary["minutes"]
        or sum(r[4] > 0 for r in records) != summary["clear_minutes"]
    ):
        raise ValueError("压力逐拍与主报告汇总不一致")
    with (path / "style.csv").open() as f:
        styles = read_keyed(csv.DictReader(f), ("style", "reason"))
    by_style = {}
    for (style, reason), r in styles.items():
        if (
            style
            not in {"DeepValue", "Growth", "Balanced", "Defensive", "ActiveTrader"}
            or reason not in REASONS
        ):
            raise ValueError(f"未识别的风格或原因 {r}")
        by_style.setdefault(style, {})[reason] = int(r["count"])
    totals = Counter()
    for r in records:
        totals.update(r[-1])
    check_style = Counter()
    for counts in by_style.values():
        check_style.update(counts)
    if totals != check_style or any(sum(z.values()) % 5914 for z in by_style.values()):
        raise ValueError("机构按风格汇总与逐拍户数不一致")
    return dict(records=sorted(records), reasons=REASONS, styles=by_style)


def publish(root, label):
    if (root / "gallery/trial/label.txt").read_text() != label:
        raise ValueError("总览与分时实验名不同")
    payload = json.dumps(
        dict(
            label=label, stress=pressure(root / "stress/trace"), **data(root / "trial")
        ),
        ensure_ascii=False,
        separators=(",", ":"),
        allow_nan=False,
    )
    page = portal.gallery.patch(
        (HERE / "index.html").read_text(), "<!--R29-->", payload.replace("<", "\\u003c")
    )
    with (root / "gallery/index.html").open("x") as f:
        f.write(page)


if __name__ == "__main__":
    root, action, label = sys.argv[1:]
    if not re.fullmatch(r"[\u4e00-\u9fffA-Za-z0-9 ·（）_+-]{1,26}", label):
        raise ValueError("实验名不合法")
    {"trial": build, "index": publish}[action](Path(root).resolve(strict=True), label)
