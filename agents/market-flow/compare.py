"""按同配置、同种子的完整股票日比较。参数为一个或多个 版本-组名 目录。"""
import csv
from collections import defaultdict
from pathlib import Path
from statistics import mean
import sys

SEEDS = {"train": [42, 7, 89], "extra": [13, 31, 59], "fresh": [113, 227, 349],
         "check": [401, 503, 607, 709, 811, 919],
         "multi": [42, 7, 89], "form": [42, 7, 13]}
CODES = ["600101", "002156", "300260", "600610", "000812"]


def validate(rows, group):
    dates = {r["date"] for r in rows}
    keys = {(r["seed"], r["date"], r["code"]) for r in rows}
    expected = {(s, day, c) for s in SEEDS[group] for day in dates for c in CODES}
    if len(dates) != {"multi": 3, "form": 1}.get(group, 25) or keys != expected or len(keys) != len(rows):
        raise ValueError(f"{group} 股票日缺失、重复或样本范围不符")
    prior = {}
    for r in sorted(rows, key=lambda x: x["date"]):
        key = r["seed"], r["code"]
        if key in prior and prior[key] != r["prev"]:
            raise ValueError(f"{key} 在 {r['date']} 的昨收不连续")
        prior[key] = r["close"]


def metrics(rows):
    def pct(values):
        values = list(values)
        return round(100 * mean(values), 5) if values else None

    down = defaultdict(int)
    longest = 0
    for r in sorted(rows, key=lambda x: x["date"]):
        key = r["seed"], r["code"]
        down[key] = down[key] + 1 if r["qty"] and r["close"] < r["prev"] else 0
        longest = max(longest, down[key])
    below = [r for r in rows if r["after_low"] is not None]
    sealed = [r for r in rows if r["sealed_ticks"]]
    return dict(n=len(rows), zero=sum(r["qty"] == 0 for r in rows),
                up_days=sum(r["close"] > r["prev"] for r in rows if r["qty"]),
                down_days=sum(r["close"] < r["prev"] for r in rows if r["qty"]),
                longest_decline=longest,
                upper=sum(r["upper_qty"] > 0 for r in rows),
                lower=sum(r["lower_qty"] > 0 for r in rows),
                sealed=len(sealed), reopened=sum(r["reopened"] for r in rows),
                reopen_pct=pct(r["reopened"] for r in sealed),
                upper_after=sum(r["post_seal_upper_qty"] for r in rows),
                below=len(below),
                post_amp=pct((r["post_break_high"]-r["after_low"])/r["prev"] for r in below),
                drawdown=pct((r["upper"]-r["after_low"])/r["upper"] for r in below),
                amplitude=pct((r["high"]-r["low"])/r["prev"] for r in rows),
                daily_return=pct((r["close"]-r["prev"])/r["prev"] for r in rows),
                turnover=pct(r["qty"]/r["float"] for r in rows),
                volume=sum(r["qty"] for r in rows))


def paired(left, right):
    """同一股票日在两边都成交或都出现板下成交时，分别计算均值。"""
    def index(rows):
        result = {(r["seed"], r["date"], r["code"]): r for r in rows}
        if len(result) != len(rows):
            raise ValueError("配对股票日重复")
        return result

    a, b = index(left), index(right)
    if a.keys() != b.keys():
        raise ValueError("配对股票日集合不同")
    traded = [k for k in a if a[k]["qty"] and b[k]["qty"]]
    opened = [k for k in a if a[k]["after_low"] is not None and b[k]["after_low"] is not None]
    return [dict(traded=len(traded), opened=len(opened),
                 amplitude=metrics([data[k] for k in traded])["amplitude"],
                 post_amp=metrics([data[k] for k in opened])["post_amp"])
            for data in (a, b)]


def parse(row):
    return {k: v if k in ("code", "date") else int(v) if v is not None and v != "" else None
            for k, v in row.items()}


def summarize(records, *, include_fifteen=False):
    """从归档复算，保留各版本首次出现顺序，额外验证组不计入 nine。"""
    variants = defaultdict(lambda: defaultdict(list))
    for record in records:
        row = dict(record)
        variants[row.pop("variant")][row.pop("group")].append(parse(row))
    for variant, groups in variants.items():
        for group, rows in groups.items():
            validate(rows, group)
        primary = ("train", "extra", "fresh")
        if all(group in groups for group in primary):
            groups["nine"] = [r for group in primary for r in groups[group]]
            if include_fifteen and "check" in groups:
                groups["fifteen"] = groups["nine"] + groups["check"]
        for group, rows in groups.items():
            for code in ["all", *CODES]:
                subset = rows if code == "all" else [r for r in rows if r["code"] == code]
                yield dict(variant=variant, group=group, code=code, **metrics(subset))


def read(folder):
    variant, group = folder.name.rsplit("-", 1)
    rows = []
    for seed in SEEDS[group]:
        with (folder / f"{seed}.csv").open() as f:
            for row in csv.DictReader(f):
                if row["seed"] != str(seed):
                    raise ValueError(f"{folder} 的 {seed} 文件含有其他种子")
                rows.append(parse(row))
    validate(rows, group)
    return variant, group, rows


if __name__ == "__main__":
    writer = None
    for path in sys.argv[1:]:
        variant, group, rows = read(Path(path))
        for code in ["all", *CODES]:
            subset = rows if code == "all" else [r for r in rows if r["code"] == code]
            result = dict(variant=variant, group=group, code=code, **metrics(subset))
            if writer is None:
                writer = csv.DictWriter(sys.stdout, fieldnames=result, lineterminator="\n")
                writer.writeheader()
            writer.writerow(result)
