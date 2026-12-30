"""从 R24 图廊生成独立的 R25 对照页，按原始买腿另计做 T 的受理和成交。"""

import csv
import json
import shutil
import subprocess
import sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from r24.charts import gallery  # noqa: E402
from r20.metrics import metrics  # noqa: E402

NAMES = {"pace": "仅精细等待", "decay": "仅参考价重评", "both": "等待与重评组合"}
DAYS = range(21, 26)


def match(lines, buys=None):
    rows = defaultdict(lambda: [0, 0, 0])
    remaining, serials = {}, {}
    for line in lines:
        if not line.startswith("O,"):
            continue
        _, day, tick, stock, role, buy, sell, size, *fields = line.strip().split(",")
        d, t, i, q = map(int, (day, tick, stock, size))
        if not (
            1 <= d <= 25 and 1 <= t <= 255 and 0 <= i < len(metrics.CODES) and q > 0
        ):
            raise ValueError(f"不合法的交易日、拍、股票或股数 {line}")
        row = rows[d, metrics.CODES[i]]
        if role == "N":
            if buy == "T" and sell == "B":
                (owner,) = fields
                ticket = d, i, owner, t
                if ticket in remaining:
                    raise ValueError(f"无法确定同拍做 T 买单 {line}")
                remaining[ticket] = q
                row[0] += q
            continue
        if role not in ("B", "S", "A"):
            raise ValueError(f"未知成交方向 {line}")
        row[2] += q
        if buy == "T":
            owner, counterparty, start, _, _, serial, _ = fields
            at = int(start)
            ticket = d, i, owner, at
            if (
                at > t
                or (role == "B" and at != t)
                or ticket not in remaining
                or remaining[ticket] < q
                or serials.setdefault(ticket, serial) != serial
            ):
                raise ValueError(f"做 T 买入受理与实成时序、余量或编号不符 {line}")
            remaining[ticket] -= q
            if owner != counterparty:
                row[1] += q
                if buys is not None and i == 0 and d in DAYS:
                    buys[d, t] += q
    return dict(rows)


def prepare(bars, counts):
    result = {}
    for bar in bars:
        day, code = bar["day"], bar["code"]
        # 没有任何受理和成交时，逐笔表中也没有该日记录。
        row = counts.pop((day, code), [0, 0, 0])
        if row[2] != bar["qty"]:
            raise ValueError(f"逐笔成交量与日线不一致 {day} {code}")
        result[f"{day}/{code}"] = [*row, bar["lower_qty"], bar["close"]]
    if counts:
        raise ValueError(f"有逐笔记录但缺少日线 {counts.keys()}")
    return result


def scan(job):
    root, arm, seed, _ = job
    _, _, bars, _, _ = metrics.read(job)
    with (root / f"arm-{arm}/{seed}.log").open() as stream:
        return prepare(bars, match(stream))


def overview(root):
    print("按逐笔受理、成交和交割核对做 T 买入，24 路", flush=True)
    facts = {}
    jobs = [(root, a, s, 25) for a in gallery.ARMS for s in metrics.SEEDS]
    with ProcessPoolExecutor(24) as pool:
        for (_, arm, seed, _), result in zip(jobs, pool.map(scan, jobs), strict=True):
            price, side = gallery.ARMS[arm]
            for key, row in result.items():
                facts.setdefault(f"{price}/{seed}/{key}", [None, None])[side] = row
    if len(facts) != 6750 or any(None in pair for pair in facts.values()):
        raise ValueError("双价格图廊配对不完整")
    return facts


def decorate(html, name, facts):
    # 只替换包含中文或标签的锚点。压缩数据可能含有 R24 字母序列。
    html = html.replace("R24 候选", NAMES[name])
    patch = gallery.patch
    html = patch(html, "R24 · 机构主动卖出与同步杀跌", "R25 · " + NAMES[name])
    html = patch(
        html,
        "<b>R24</b>",
        '<a href="../index.html" style="color:var(--blue)">← R25 总览</a>',
    )
    html = patch(
        html, "<h1>机构主动卖出与同步杀跌</h1>", f"<h1>R22 统一与{NAMES[name]}</h1>"
    )
    html = patch(
        html, '<div id="info"></div>', '<div id="info"></div><nav id="buyT"></nav>'
    )
    html = patch(
        html,
        "const indices=[0,1];",
        "const indices=[0,1];\nconst facts="
        + json.dumps(facts, separators=(",", ":"))
        + ";",
    )
    return patch(
        html,
        "wireEvents(seed,day,code,target);",
        """wireEvents(seed,day,code,target);
    const rows=facts[[$("price").value,seed,day,code].join("/")];
    $("buyT").innerHTML='<b style="color:var(--blue)">做 T 买入 · 受理 / 异户实成</b>'+rows.map(([accepted,filled,qty,lower,close],id)=>{
      if(qty!==pair[id].qty || close!==pair[id].close) throw new Error("逐笔与分时不一致");
      return '<span>'+names[id]+'　'+num(accepted)+' / '+num(filled)+' 股　全市场跌停价成交 '+num(lower)+' 股</span>';
    }).join("");
    """,
    )


def build(root, name):
    target = root / "gallery" / name
    if target.exists():
        raise FileExistsError(target)
    target.parent.mkdir(exist_ok=True)
    raw = root / name
    with TemporaryDirectory(dir=root) as stage:
        stage = Path(stage)
        # 新建独立输出，绝不在只读的历史工作目录生成图表。
        for source in ["risk-results", *(f"arm-{a}" for a in gallery.ARMS)]:
            (stage / source).symlink_to((raw / source).resolve(strict=True))
        gallery.main(stage)
        page = stage / "charts"
        subprocess.run(
            ["node", HERE.parents[1] / "r24/charts/verify.cjs", page], check=True
        )
        facts = overview(stage)
        for file in ("original.png", "200.png"):
            (page / file).unlink()
        index = page / "index.html"
        index.write_text(decorate(index.read_text(), name, facts))
        samples = page / "samples.csv"
        samples.write_text(samples.read_text().replace("R24 候选", NAMES[name]))
        (page / "focus.json").write_text(
            json.dumps([facts[f"200/2001/{d}/000812"] for d in DAYS])
        )
        shutil.move(page, target)
    print(f"{NAMES[name]}图廊已生成 {target}", flush=True)


def points(chart, buys, facts):
    if (chart["qty"], chart["close"], sum(buys.values())) != (
        facts[2],
        facts[4],
        facts[1],
    ):
        raise ValueError("重点日的做 T 实成、总成交或收盘价不符")
    result = []
    for index, (tick, price, _, qty, *_) in enumerate(chart["pts"]):
        bought = buys.pop(tick, 0)
        if bought > qty:
            raise ValueError(f"第 {tick} 拍做 T 买入超出总成交")
        if qty:
            delta = (price - chart["prev"]) * 10000 / chart["prev"]
            result.append((index, delta, bool(bought)))
    if buys:
        raise ValueError(f"未知成交拍 {buys.keys()}")
    return result


def focus(job):
    root, name, rows = job
    _, charts = gallery.charts.g.read((root / name, 317, 2001, 25))
    buys = defaultdict(int)
    with (root / name / "arm-317/2001.log").open() as log:
        match(log, buys)
    return [
        points(
            charts[2001, d, "000812"],
            {t: q for (day, t), q in buys.items() if day == d},
            row,
        )
        for d, row in zip(DAYS, rows, strict=True)
    ]


def spark(dots, lo, hi):
    def y(delta):
        return 3 + 39 * (hi - delta) / (hi - lo)

    items = []
    # 后绘制有做 T 买入实成的拍，避免其他时间点重叠时将其盖住。
    for pos, delta, bought in sorted(dots, key=lambda p: p[2]):
        marker = 'class="t0" r="2"' if bought else 'r="1.3"'
        items.append(
            f'<circle cx="{3 + 174 * pos / 238:.1f}" cy="{y(delta):.1f}" {marker}/>'
        )
    return f'<svg viewBox="0 0 180 45" aria-hidden="true"><path d="M0 {y(0):.1f}h180"/>{"".join(items)}</svg>'


def landing(groups, dots):
    changes = [
        delta for by_day in dots.values() for day in by_day for _, delta, _ in day
    ]
    lo, hi = min([-1, *changes]), max([1, *changes])
    if groups.keys() != NAMES.keys() or any(
        len(days) != len(DAYS) for days in groups.values()
    ):
        raise ValueError("三组 000812 重点日期不全")
    uniform = [pair[0] for pair in groups["decay"]]
    nav = []
    for key, pairs in groups.items():
        if uniform != [pair[0] for pair in pairs]:
            raise ValueError(f"{key} 对照版本不一致")
        nav.append(f'<a href="{key}/index.html">R22 统一　/　{NAMES[key]}　↗</a>')
    rows = []
    for key, name in {"uniform": "R22 统一", **NAMES}.items():
        daily = uniform if key == "uniform" else [p[1] for p in groups[key]]
        target = "decay" if key == "uniform" else key
        cells = []
        for day, (accepted, filled, qty, lower, close) in zip(DAYS, daily, strict=True):
            where = f"{target}/index.html?price=200&amp;seed=2001&amp;code=000812&amp;day={day}"
            state = (
                "<i>触跌</i>"
                if lower
                else '<i class="none">无成交</i>'
                if not qty
                else ""
            )
            cells.append(f"""<td><a href="{where}" aria-label="{name} 第 {day} 日">
              <strong>{close / 100:.2f}</strong>{state}
              {spark(dots[key][day - DAYS.start], lo, hi)}
              <small>受理　{accepted:,}</small><small>实成　{filled:,}</small>
              <small>总量　{qty:,}</small></a></td>""")
        rows.append(
            f'<tr><th scope="row">{name}<small>触跌 {sum(d[3] > 0 for d in daily)} 日</small></th>{"".join(cells)}</tr>'
        )
    template = (HERE / "index.html").read_text()
    return gallery.patch(
        gallery.patch(template, "<!--NAV-->", "".join(nav)),
        "<!--ROWS-->",
        "".join(rows),
    )


def timeline(rows):
    fields = "close volume touch raw blocked accepted filled".split()
    data = {}
    for row in rows:
        key = row["mode"], int(row["day"]), int(row["owner"])
        if key in data:
            raise ValueError(f"重复账户日 {key}")
        data[key] = {k: int(row[k]) for k in fields}
    versions = {"uniform": "R22 统一", **NAMES}
    days = range(21, 41)
    if set(data) != {
        (v, d, o) for v in versions for d in range(1, 41) for o in (0, 512)
    }:
        raise ValueError("四版机构时钟必须含市场与 512 完整 40 日")
    blocks = []
    for variant, name in versions.items():
        cells = []
        vetoes = risks = 0
        for d in days:
            all_t = data[variant, d, 0]
            one = data[variant, d, 512]
            if (
                any(one[k] != all_t[k] for k in ("close", "volume", "touch"))
                or any(not 0 <= one[k] <= all_t[k] for k in fields)
                or any(
                    v["filled"] > min(v["accepted"], v["volume"])
                    or v["blocked"] > v["raw"]
                    for v in (all_t, one)
                )
                or one["touch"] not in (0, 1)
                or (one["touch"] and not one["volume"])
                or not one["close"]
            ):
                raise ValueError(f"成交、暂停或价格不一致 {variant} {d}")
            vetoes += one["blocked"]
            risks += one["raw"]
            state = (
                "filled"
                if all_t["filled"]
                else "waiting"
                if all_t["accepted"]
                else "empty"
            )
            if all_t["touch"]:
                state += " touch"
            label = f"{name}　第 {d} 日　收盘 {one['close'] / 100:.2f} 元"
            if all_t["touch"]:
                label += " · 触跌"
            label += f"　做 T 买入受理 / 实成（股）　全部机构 {all_t['accepted']:,} / {all_t['filled']:,}　512 户 {one['accepted']:,} / {one['filled']:,}　该户逆向暂停 {one['blocked']} / {one['raw']} 次"
            cells.append(
                f'<td><button class="{state}" data-day="{d}" aria-label="{label}">{one["close"] / 100:.2f}</button></td>'
            )
        blocks.append(
            f'<tr><th scope="row">{name}<small>512 户　{vetoes:,} / {risks:,}</small></th>{"".join(cells)}</tr>'
        )
    headings = "".join(f"<th>{d}</th>" for d in days)
    return f"<thead><tr><th>交易日</th>{headings}</tr></thead><tbody>{''.join(blocks)}</tbody>"


def publish(root):
    out = root / "gallery"
    groups = {}
    for name in NAMES:
        if not (out / name / "index.html").is_file():
            raise FileNotFoundError(f"缺少图廊 {name}")
        groups[name] = json.loads((out / name / "focus.json").read_text())
    jobs = [(root, "uniform", [pair[0] for pair in groups["decay"]])]
    jobs.extend((root, key, [pair[1] for pair in days]) for key, days in groups.items())
    with ProcessPoolExecutor(4) as pool:
        dots = {
            job[1]: result
            for job, result in zip(jobs, pool.map(focus, jobs), strict=True)
        }
    with (root / "clock.csv").open() as clocks:
        text = gallery.patch(
            landing(groups, dots), "<!--HISTORY-->", timeline(csv.DictReader(clocks))
        )
    with (out / "index.html").open("x") as f:
        f.write(text)


if __name__ == "__main__":
    root, name = Path(sys.argv[1]), sys.argv[2]
    if name == "index":
        publish(root)
    else:
        build(root, name)
