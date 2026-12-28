"""按相同市场配置复算下跌后的交易和开板后成交。"""
import csv
import gzip
import io
from collections import defaultdict
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from compare import SEEDS, CODES, metrics, parse, validate

GROUPS = {"original": ("train", "extra", "fresh", "check"),
          "hold": ("hold",), "multi": ("multi",)}
SEEDS["hold"] = list(range(1001, 1021))


def rebound(rows):
    """连续至少五日收跌后的每个下一日均计一次，只有成交才可确认反弹。"""
    streak = defaultdict(int)
    observed = up = above = missing = 0
    for r in sorted(rows, key=lambda r: r["date"]):
        key = r["seed"], r["code"]
        if streak[key] >= 5:
            observed += 1
            if r["qty"]:
                up += r["close"] > r["prev"]
                above += r["high"] > r["prev"]
            else:
                missing += 1
        streak[key] = streak[key] + 1 if r["qty"] and r["close"] < r["prev"] else 0
    return observed, up, above, missing


def summarize_group(version, group, rows):
    dates = {r["date"] for r in rows}
    for part in GROUPS[group]:
        sample = [r for r in rows if r["seed"] in SEEDS[part]]
        validate(sample, part)
        if dates != {r["date"] for r in sample}:
            raise ValueError("各组日期不一致")
    if len(rows) != sum(len(SEEDS[p]) * len(dates) * len(CODES) for p in GROUPS[group]):
        raise ValueError("存在未知种子")
    yield from aggregate(version, group, rows)


def aggregate(version, group, rows):
    for code in ["all", *CODES]:
        subset = [r for r in rows if code == "all" or r["code"] == code]
        n, up, above, missing = rebound(subset)
        peak = max((100 * (r["upper"] - r["after_low"]) / r["upper"]
                    for r in subset if r["after_low"] is not None), default=None)
        yield dict(variant=version, group=group, code=code, **metrics(subset),
                   next_days=n, up_after=up, above_after=above, missing_after=missing,
                   worst_drawdown_pct=round(peak, 5) if peak is not None else None)


def load(root, version, group):
    for part in GROUPS[group]:
        folder = root / f"{version}-{part}"
        for seed in SEEDS[part]:
            if (folder / f"{seed}.err").stat().st_size:
                raise ValueError(f"{folder}/{seed} 有执行错误")
            with (folder / f"{seed}.csv").open() as f:
                for row in csv.DictReader(f):
                    if int(row["seed"]) != seed:
                        raise ValueError("文件与种子不一致")
                    yield dict(variant=version, group=group, **parse(row))


def summary(rows):
    groups = defaultdict(list)
    for row in rows:
        raw = dict(row)
        groups[raw.pop("variant"), raw.pop("group")].append(parse(raw))
    calendars = {}
    for (version, group), sample in groups.items():
        keys = {(r["seed"], r["date"], r["code"], r["float"]) for r in sample}
        if calendars.setdefault(group, keys) != keys:
            raise ValueError("不同版本的股票日或流通盘不一致")
        yield from summarize_group(version, group, sample)


def combined(rows):
    """只合并两组完整的 25 日分钟样本，分开统计所有 25 日都收跌的证券路径。"""
    samples = defaultdict(lambda: defaultdict(list))
    for row in rows:
        raw = dict(row)
        samples[raw.pop("variant")][raw.pop("group")].append(parse(raw))
    for version, groups in samples.items():
        if "original" not in groups or "hold" not in groups:
            continue
        full = []
        counts = defaultdict(int)
        for name in ("original", "hold"):
            part = groups[name]
            for key in GROUPS[name]:
                validate([r for r in part if r["seed"] in SEEDS[key]], key)
            full.extend(part)
        if len(full) != 4375 or len({r["date"] for r in full}) != 25:
            raise ValueError("两组股票日不完整或日期不同")
        for r in full:
            if r["qty"] and r["close"] < r["prev"]:
                counts[r["seed"], r["code"]] += 1
        for row in aggregate(version, "combined", full):
            row["all_down"] = sum(n == 25 and row["code"] in ("all", code)
                                  for (_, code), n in counts.items())
            yield row


def write(out, rows):
    if not rows:
        return
    writer = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    root = Path(sys.argv[1])
    records = [r for arg in sys.argv[2:] for r in load(root, *arg.split(":"))]
    result = list(summary(records))
    with gzip.GzipFile("daily.csv.gz", "wb", mtime=0) as stream:
        with io.TextIOWrapper(stream, encoding="utf-8", newline="") as out:
            write(out, records)
    with open("comparison.csv", "w", newline="") as out:
        write(out, result)
    with open("combined.csv", "w", newline="") as out:
        write(out, list(combined(records)))
