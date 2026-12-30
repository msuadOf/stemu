"""R30 自包含分时图廊。按种子拆包，用日线、拍末盘口和 O 申报交叉复核。"""

import csv
import io
import json
import re
import shutil
import sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

from evidence import examples, read_isolated, read_replays
from moments import audit

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from r29.charts import gallery as old  # noqa: E402

portal = old.portal
encode = portal.gallery.charts.encode
ARMS = portal.gallery.ARMS
CODES = old.tail.CODES


def decode_label(spec):
    key, title, note = spec.split(":", 2)
    if (
        not re.fullmatch("[a-z][a-z0-9_-]{0,29}", key)
        or key in ("main", "index", "constructor", "prototype")
        or not title.strip()
        or not note.strip()
        or re.search(r"[<>&\"'\n\r]", title + note)
    ):
        raise ValueError(f"分组名称不合法 {spec}")
    return key, dict(title=title, note=note)


def groups(specs):
    lab = dict(map(decode_label, specs))
    if not lab or len(lab) != len(specs):
        raise ValueError("实验组不得重复或为空")
    return lab


def orders(lines):
    # 只取连续竞价的 Submitted。不得从后来的成交反推申报时的主动意愿。
    submissions = defaultdict(lambda: [0] * 6)
    for line in lines:
        if not line.startswith("O,"):
            continue
        _, d, t, i, role, motive, side, qty, *ids = line.strip().split(",")
        if role != "N":
            if role not in ("B", "S", "A"):
                raise ValueError(f"未知成交方向 {line}")
            continue
        d, t, i, qty = map(int, (d, t, i, qty))
        if not (
            1 <= d <= 25
            and 1 <= t <= 255
            and 0 <= i < len(CODES)
            and qty > 0
            and side in ("B", "S")
            and motive in ("T", "P", "R", "H")
            and len(ids) == 1
            and int(ids[0]) > 0
        ):
            raise ValueError(f"连续期申报记录异常 {line}")
        if 16 <= t <= 252:
            current = submissions[d, CODES[i], t]
            j = int(side == "S")
            current[j] += 1
            current[j + 2] += qty
            current[j + 4] += int(motive == "T")
    return dict(submissions)


def row(values):
    price, qty, amount, bid, ask, own, buy, sell = (
        int(v) if v else None for v in values
    )
    if (
        min(qty, amount, own, buy, sell) < 0
        or own + buy + sell != qty
        or any(x is not None and x <= 0 for x in (price, bid, ask))
        or (bid is not None and ask is not None and bid >= ask)
        or bool(price) != bool(qty)
        or bool(amount) != bool(qty)
    ):
        raise ValueError(f"连续拍成交与盘口不符 {values}")
    return [bid, ask, qty, price, buy, sell]


def packet(ticks):
    if len(ticks) != 237:
        raise ValueError("连续竞价必须含 237 拍")
    gaps = [a - b for b, a, *_ in ticks if a is not None and b is not None]
    return dict(
        both=len(gaps),
        one=gaps.count(1),
        b=sum(r[6] for r in ticks),
        s=sum(r[7] for r in ticks),
        tb=sum(r[10] for r in ticks),
        ts=sum(r[11] for r in ticks),
    ), encode(ticks)


def quote_day(ticks, stats, raw):
    facts, block = packet(ticks)
    if raw["timeline"] != "".join(
        old.minute((t, b, a, q, buy, sell))
        for t, (b, a, q, _, buy, sell, *_) in enumerate(ticks, 16)
    ):
        raise ValueError("盘口标志与逐拍行情不一致")
    if raw["no_trade"] != int(stats["qty"] == 0):
        raise ValueError("日线零成交与分时不符")
    return dict(**facts, **stats), block


def quotes(job):
    root, dst, name, price, seed, side, stocks, dates = job
    (arm,) = (a for a, k in ARMS.items() if k == (price, side))
    stem = root / f"arm-{arm}/{seed}"
    with stem.with_suffix(".log").open() as f:
        submitted = orders(f)
    with stem.with_suffix(".csv").open() as f:
        daily = old.read_keyed(csv.DictReader(f), ("date", "code"))
    series, bars = defaultdict(list), {}
    with stem.with_suffix(".minute").open() as f:
        rows = csv.reader(f)
        if next(rows) != old.tail.HEADER:
            raise ValueError(f"分时表头不同 {stem}")
        for d, date, c, t, prev, *fields in rows:
            d, t = int(d), int(t)
            if c not in CODES or not 1 <= d <= 25 or date != dates[d - 1]:
                raise ValueError(f"股票日不符 {d} {date} {c}")
            key = (d, c)
            if key not in bars:
                bars[key] = [0, 0]
            bars[key][0] += 1
            bars[key][1] += int(fields[1])
            if bars[key][0] != t or int(prev) != int(daily[date, c]["prev"]):
                raise ValueError(f"时间或前收错位 {stem} {date} {c} {t}")
            if 16 <= t <= 252:
                series[key].append(row(fields) + submitted.pop((d, c, t), [0] * 6))
    if submitted or len(series) != 125 or len(daily) != 125:
        raise ValueError(f"股票日或逐笔缺失 {stem}")
    extra, blocks = {}, {}
    for (d, c), ticks in series.items():
        s = daily[dates[d - 1], c]
        stats = {k: int(s[k]) for k in ("qty", "close", "prev")}
        if bars[d, c] != [255, stats["qty"]]:
            raise ValueError(f"日线与 255 拍总量不符 {stem} {d} {c}")
        key = f"{c}/{d}"
        extra[key], blocks[key] = quote_day(ticks, stats, stocks[c][d - 1])
    # 每局独立 JS 文件，仅在选择相应种子时本地加载。离线 file URL 不依赖 fetch。
    slot = f"{name if side else 'main'}-{price}-{seed}"
    with (dst / (slot + ".js")).open("x") as f:
        f.write(
            f"window.quotePack({json.dumps(slot)},{json.dumps(blocks, separators=(',', ':'))});"
        )
    return extra


def relabel(text, title):
    # 不全局替换 Base64 中也可能出现的纯英文片段。
    return (
        old.relabel(text, title)
        .replace("R29 · ", "R30 · ")
        .replace("← R29 总览", "← R30 总览")
        .replace("受理", "申报")
    )


def daily_versions(lines, key):
    """旧版分时导出的两条路径有历史名称。统一成当次实验与 Submitted 口径。"""
    rows = csv.reader(lines)
    header = next(rows)
    header[header.index("accepted")] = "submitted"
    column = header.index("version")
    stream = io.StringIO()
    out = csv.writer(stream, lineterminator="\n")
    out.writerow(header)
    for record in rows:
        if len(record) != len(header) or record[column] not in ("base", "memory"):
            raise ValueError(f"旧分时版次无法识别 {record}")
        record[column] = "main" if record[column] == "base" else key
        out.writerow(record)
    return stream.getvalue()


def detail(root, key, title):
    target = root / "gallery" / key
    if target.exists():
        raise FileExistsError(target)
    target.parent.mkdir(exist_ok=True)
    with TemporaryDirectory(dir=root / "gallery-tmp") as folder:
        temp = Path(folder)
        (temp / "both").symlink_to((root / key).resolve(strict=True))
        portal.build(temp, "both")
        page = temp / "gallery/both"
        for file in (page / "index.html", page / "samples.csv"):
            text = relabel(file.read_text(), title)
            if file.suffix == ".html":
                text = portal.gallery.patch(
                    text, 'href="../index.html"', f'href="../index.html?group={key}"'
                )
            file.write_text(text)
        daily = page / "daily.csv"
        daily.write_text(daily_versions(daily.read_text().splitlines(), key))
        (page / "label.txt").write_text(title)
        shutil.move(page, target)


def collect(root, key):
    src, dst = root / key, root / "gallery" / key
    if not (dst / "index.html").is_file():
        raise FileNotFoundError(f"先构建 {key} 分时")
    data = old.data(src)
    with TemporaryDirectory(dir=root / "gallery-tmp") as tmp:
        out = Path(tmp)
        jobs = [
            (src, out, key, p, s, i, r["stocks"], data["dates"])
            for p, versions in data["prices"].items()
            for i, version in enumerate(versions)
            for s, r in version["sample"].items()
        ]
        print(f"24 路逐拍复核 {len(jobs)} 局报价、委托和成交", flush=True)
        with ProcessPoolExecutor(24) as pool:
            for job, extra in zip(jobs, pool.map(quotes, jobs), strict=True):
                for code, records in job[-2].items():
                    for d, r in enumerate(records, 1):
                        del r["timeline"]
                        r.update(extra.pop(f"{code}/{d}"))
                if extra:
                    raise ValueError(f"额外的股票日 {extra.keys()}")
        if (dst / "quotes").exists():
            raise FileExistsError(dst / "quotes")
        shutil.move(tmp, dst / "quotes")
    with (root / "gallery-tmp" / f"{key}.json").open("x") as f:
        json.dump(data, f, separators=(",", ":"), allow_nan=False)


def landing(root, labels):
    data = dict(variants=labels, books={}, peaks={})
    print(f"独立日表及典型委托并行核对，共 {len(labels) + 1} 路", flush=True)
    with ProcessPoolExecutor(len(labels) + 1) as pool:
        jobs = {}
        assemble(root, labels, data, pool, jobs)
        tape = pool.submit(examples, root / "tape", data["books"])
        data["peaks"] = {key: j.result() for key, j in jobs.items()}
        data["tapes"] = tape.result()
    data["isolate"] = read_isolated(
        root / "isolate/316-503-11/orders.csv", data["tapes"]
    )
    data["replays"] = read_replays(root / "isolate", data["books"], data["dates"])
    publish(root, data)


def assemble(root, labels, data, pool, jobs):
    first = next(iter(labels))
    for key, meta in labels.items():
        dst = root / "gallery" / key
        if (dst / "label.txt").read_text() != meta["title"]:
            raise ValueError(f"标题不一致 {key}")
        raw = json.loads((root / "gallery-tmp" / f"{key}.json").read_text())
        jobs[key] = pool.submit(audit, root / "stats-tmp" / key, key, raw)
        for field in ("dates", "seeds", "codes"):
            if data.setdefault(field, raw[field]) != raw[field]:
                raise ValueError(f"组间样本不一致 {field}")
        for p, (base, trial) in raw["prices"].items():
            group = data["books"].setdefault(p, {})
            if group.setdefault("main", base) != base:
                raise ValueError(f"主线镜像不一致 {key} {p}")
            group[key] = trial
            for s in raw["seeds"]:
                for variant in ("main", key):
                    if not (dst / "quotes" / f"{variant}-{p}-{s}.js").is_file():
                        raise FileNotFoundError(f"缺 {key} {variant} {p} {s} 分时")
                if key != first:
                    path = f"quotes/main-{p}-{s}.js"
                    if (dst / path).read_bytes() != (
                        root / "gallery" / first / path
                    ).read_bytes():
                        raise ValueError(f"逐拍主线不一致 {key} {path}")


def publish(root, data):
    page = (HERE / "index.html").read_text()
    for tag, filename in [
        ("/*样式*/", "style.css"),
        ("/*交互*/", "inspect.js"),
        ("/*逐笔*/", "tape.js"),
    ]:
        page = portal.gallery.patch(page, tag, (HERE / filename).read_text())
    page = portal.gallery.patch(
        page,
        "<!--数据-->",
        json.dumps(
            data, separators=(",", ":"), allow_nan=False, ensure_ascii=False
        ).replace("<", r"\u003c"),
    )
    with (root / "gallery/index.html").open("x") as f:
        f.write(page)


if __name__ == "__main__":
    folder, command = Path(sys.argv[1]), sys.argv[2]
    labels = groups(sys.argv[3:])
    if command == "index":
        landing(folder, labels)
    elif command in ("detail", "collect") and len(labels) == 1:
        key, meta = next(iter(labels.items()))
        if command == "detail":
            detail(folder, key, meta["title"])
        else:
            collect(folder, key)
    else:
        raise ValueError("选择 detail、collect 或 index 并传入实验标识、标题和机制说明")
