"""R26 两组独立基线的离线分时、真实机构交割和单户持仓复盘。"""

import csv
import json
import shutil
import subprocess
import sys
import witness
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from r25.charts import portal as old  # noqa: E402
from r25.loss.exposure import accounts  # noqa: E402

LABELS = {"bug": ("main", "可见价风控"), "learn": ("R25 组合", "退出能力学习")}
DAYS = old.DAYS
LONG = {
    "bug": ("bug/long/main", "bug/long/visible"),
    "learn": ("long/both", "long/learn"),
}
VERSIONS = (*LABELS["bug"], *LABELS["learn"])


def rename(text, name):
    # R25 的装饰器把组合版标记写入正文和样本名，中文锚点不会改动 Base64。
    base, candidate = LABELS[name]
    return (
        text.replace("R25 · ", "R26 · ")
        .replace("← R25 总览", "← R26 总览")
        .replace("R22 统一", base)
        .replace(old.NAMES["both"], candidate)
    )


def build(root, name):
    dest = root / "gallery" / name
    if dest.exists():
        raise FileExistsError(dest)
    dest.parent.mkdir(exist_ok=True)
    with TemporaryDirectory(dir=root) as staging:
        stage = Path(staging)
        for key in ["risk-results", *(f"arm-{a}" for a in old.gallery.ARMS)]:
            (stage / key).symlink_to((root / name / key).resolve(strict=True))
        old.gallery.main(stage)
        page = stage / "charts"
        subprocess.run(
            ["node", HERE.parents[1] / "r24/charts/verify.cjs", page], check=True
        )
        for image in ("original.png", "200.png"):
            (page / image).unlink()
        facts = old.overview(stage)
        html = page / "index.html"
        html.write_text(rename(old.decorate(html.read_text(), "both", facts), name))
        samples = page / "samples.csv"
        samples.write_text(
            rename(samples.read_text().replace("R24 候选", old.NAMES["both"]), name)
        )
        (page / "focus.json").write_text(
            json.dumps([facts[f"200/2001/{d}/000812"] for d in DAYS])
        )
        shutil.move(page, dest)
    print(f"{name} 两版本分时与做 T 买入核对完成", flush=True)


def focus(job):
    root, name, side, pairs = job
    arm = 316 + side
    _, charts = old.gallery.charts.g.read((root / name, arm, 2001, 25))
    buys = defaultdict(int)
    with (root / name / f"arm-{arm}/2001.log").open() as log:
        old.match(log, buys)
    return [
        old.points(
            charts[2001, d, "000812"],
            {t: q for (day, t), q in buys.items() if day == d},
            pair[side],
        )
        for d, pair in zip(DAYS, pairs, strict=True)
    ]


def inventory(first, days):
    """I,1 为第一日收盘。成交归属由 O、L 核实，持仓仅使用该户自身成交滚动。"""
    holding = first - days[0]["buy"] + days[0]["sell"]
    result = []
    for d, r in enumerate(days, 1):
        if not 0 <= r["sell"] <= holding or not 0 <= r["T"] <= r["buy"]:
            raise ValueError(f"第 {d} 日库存或买入动机不符")
        holding += r["buy"] - r["sell"]
        result.append(dict(held=holding, bought=r["buy"], sold=r["sell"], T=r["T"]))
    return result


def history(job):
    root, name, idx, selected = job
    key = LONG[name][idx]
    stem = root / key / "2001"
    short = root / f"{name}/arm-{316 + idx}/2001.csv"
    if not stem.with_suffix(".csv").read_bytes().startswith(short.read_bytes()):
        raise ValueError(f"25 日与延长日线不同 {key}")
    with stem.with_suffix(".csv").open() as f:
        bars = [r for r in csv.DictReader(f) if r["code"] == "000812"]
    if (
        len(bars) != 40
        or sorted(set(b["date"] for b in bars)) != [b["date"] for b in bars]
        or any(b["seed"] != "2001" for b in bars)
    ):
        raise ValueError(f"延长日期或种子不符 {key}")
    with stem.with_suffix(".log").open() as f:
        ledger = accounts(f, 40)
    with stem.with_suffix(".log").open() as f:
        (first,) = [
            int(line.split(",")[8])
            for line in f
            if line.startswith("I,1,000812,0,Inst,512,")
        ]
    days = [ledger.get((d, 512, 0), Counter()) for d in range(1, 41)]
    rows = inventory(first, days)
    for d, (bar, row) in enumerate(zip(bars, rows, strict=True), 1):
        total = sum(ledger.get((d, i, 0), Counter())["T"] for i in range(501, 526))
        row.update(
            total=total,
            close=int(bar["close"]),
            touch=int(int(bar["lower_qty"]) > 0),
            qty=int(bar["qty"]),
        )
        if d in DAYS:
            _, filled, q, lower, close = selected[d - DAYS.start][idx]
            if (filled, q, lower, close) != (
                total,
                row["qty"],
                int(bar["lower_qty"]),
                row["close"],
            ):
                raise ValueError(f"25 日与延长样本买入、成交量或日线不同 {key} {d}")
    return rows


def timeline(groups, names=LABELS["learn"]):
    if len(groups) != len(names) or any(len(rows) != 40 for rows in groups):
        raise ValueError("各版本必须有完整的 40 日")
    lines = []
    for name, rows in zip(names, groups, strict=True):
        cells = []
        for d, r in enumerate(rows[20:], 21):
            if (
                not 0 <= r["T"] <= r["total"] <= r["qty"]
                or r["close"] <= 0
                or (r["touch"] and not r["qty"])
            ):
                raise ValueError(f"成交或价格不一致 {name} {d}")
            state = "filled" if r["T"] else "other" if r["total"] else "empty"
            if r["touch"]:
                state += " touch"
            label = f"{name}　第 {d} 日　收盘 {r['close'] / 100:.2f} 元"
            if r["touch"]:
                label += " · 触跌"
            if not r["qty"]:
                state += " idle"
                label += " · 全天无成交"
            else:
                label += f"　本股成交 {r['qty']:,} 股"
            label += f"　做 T 买入（股）　全部机构 {r['total']:,}　512 户 {r['T']:,}　该户全部买入 / 卖出 {r['bought']:,} / {r['sold']:,}　收盘持仓 {r['held']:,} 股"
            cells.append(
                f'<td><button class="{state}" data-day="{d}" aria-label="{label}">{r["close"] / 100:.2f}</button></td>'
            )
        lines.append(
            f'<tr><th scope="row">{name}<small>期末 {rows[-1]["held"]:,} 股</small></th>{"".join(cells)}</tr>'
        )
    headings = "".join(f"<th>{d}</th>" for d in range(21, 41))
    return f"<thead><tr><th>交易日</th>{headings}</tr></thead><tbody>{''.join(lines)}</tbody>"


def landing(groups, dots):
    if groups.keys() != LABELS.keys() or any(
        len(group) != len(DAYS) for group in groups.values()
    ):
        raise ValueError("两个独立对照的日期不齐")
    changes = [v for values in dots.values() for items in values for _, v, _ in items]
    lo, hi = min([-1, *changes]), max([1, *changes])
    nav = []
    lines = []
    for key, labels in LABELS.items():
        nav.append(f'<a href="{key}/index.html">{labels[0]}　/　{labels[1]}　↗</a>')
        for side, name in enumerate(labels):
            cells = []
            for day, pair, points in zip(
                DAYS, groups[key], dots[key, side], strict=True
            ):
                accepted, filled, qty, lower, close = pair[side]
                where = f"{key}/index.html?price=200&amp;seed=2001&amp;code=000812&amp;day={day}"
                state = (
                    "<i>触跌</i>"
                    if lower
                    else '<i class="none">无成交</i>'
                    if not qty
                    else ""
                )
                cells.append(f"""<td><a href="{where}" aria-label="{name} 第 {day} 日">
                  <strong>{close / 100:.2f}</strong>{state}
                  {old.spark(points, lo, hi)}
                  <small>受理　{accepted:,}</small><small>实成　{filled:,}</small>
                  <small>总量　{qty:,}</small></a></td>""")
            caption = f"触跌 {sum(pair[side][3] > 0 for pair in groups[key])} 日"
            lines.append(
                f'<tr><th scope="row">{name}<small>{caption}</small></th>{"".join(cells)}</tr>'
            )
    template = (HERE / "index.html").read_text()
    patch = old.gallery.patch
    return patch(
        patch(template, "<!--NAV-->", "".join(nav)), "<!--ROWS-->", "".join(lines)
    )


def publish(root):
    out = root / "gallery"
    groups = {}
    for name in LABELS:
        if not (out / name / "index.html").is_file():
            raise FileNotFoundError(f"缺少 {name} 图廊")
        groups[name] = json.loads((out / name / "focus.json").read_text())
    jobs = [(root, name, i, groups[name]) for name in LABELS for i in [0, 1]]
    print("四版重点分时和四版 40 日成交交割并发核对，共 8 路", flush=True)
    with ProcessPoolExecutor(8) as pool:
        extended = [pool.submit(history, job) for job in jobs]
        dots = {
            (name, side): result
            for (_, name, side, _), result in zip(
                jobs, pool.map(focus, jobs), strict=True
            )
        }
        data = [task.result() for task in extended]
    text = old.gallery.patch(
        landing(groups, dots), "<!--HISTORY-->", timeline(data, VERSIONS)
    )
    text = old.gallery.patch(text, "<!--WITNESS-->", witness.read(root))
    with (out / "history.json").open("x") as f:
        json.dump(data, f)
    with (out / "index.html").open("x") as f:
        f.write(text)


if __name__ == "__main__":
    path, mode = Path(sys.argv[1]), sys.argv[2]
    if mode == "index":
        publish(path)
    elif mode in LABELS:
        build(path, mode)
    else:
        raise ValueError(f"未知对照 {mode}")
