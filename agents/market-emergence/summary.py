"""汇总同一组固定 seed 的股票日和事件样本。无成交个股保留零成交占位。"""
import csv
import sys
from pathlib import Path
from statistics import mean


def summarize(rows):
    drops = [(r["upper"] - r["after_low"]) * 100 / r["upper"]
             for r in rows if r["after_low"] is not None]
    return [
        len(rows),
        mean((r["close"] - r["prev"]) * 100 / r["prev"] for r in rows),
        mean((r["high"] - r["low"]) * 100 / r["prev"] for r in rows),
        mean(r["qty"] * 100 / r["float"] for r in rows),
        sum(r["upper_qty"] > 0 for r in rows),
        sum(r["lower_qty"] > 0 for r in rows),
        sum(r["qty"] > 0 and r["close"] == r["upper"] for r in rows),
        sum(r["qty"] > 0 and r["close"] == r["lower"] for r in rows),
        sum(r["sealed_ticks"] > 0 for r in rows),
        sum(r["lower_sealed"] for r in rows),
        sum(r["sealed_ticks"] for r in rows),
        sum(r["upper_qty"] for r in rows),
        sum(r["lower_qty"] for r in rows),
        sum(r["reopened"] for r in rows),
        len(drops), mean(drops) if drops else None,
    ]


def after_warmup(rows):
    dates = sorted({key[2] for key in rows})
    codes = ("600101", "002156", "300260", "600610", "000812")
    expected = {("horizon", seed, date, code)
                for seed in (42, 7, 13) for date in dates for code in codes}
    if len(dates) != 25 or rows.keys() != expected:
        raise ValueError("预模拟与观察期须包含完整的三种子、25 日、五股样本")
    for seed in (42, 7, 13):
        for code in codes:
            series = [rows["horizon", seed, d, code] for d in dates]
            if any(a["close"] != b["prev"] for a, b in zip(series, series[1:])):
                raise ValueError(f"{seed} {code} 跨日昨收不连续")
    return {k: v for k, v in rows.items() if k[2] in dates[5:]}


def read_batch(folder):
    rows = {}
    mode = (folder / "complete").read_text().strip()
    if mode not in ("horizon", "small", "web", "fine", "second", "form", "multi"):
        raise ValueError(f"{folder} 实验规模无效 {mode}")
    seeds = (42, 7, 13, 19, 73, 101) if mode == "small" else (42, 7, 13)
    if mode == "multi":
        seeds = (42,)
    for seed in seeds:
        path = folder / f"{seed}.csv"
        if seed == 42 and path.read_bytes() != (folder / "42-repeat.csv").read_bytes():
            raise ValueError(f"{path} 重复运行结果不一致")
        with path.open() as f:
            for row in csv.DictReader(f):
                key = (mode, seed, row.pop("date"), row.pop("code"))
                if int(row["seed"]) != seed or key in rows:
                    raise ValueError(f"{path} 样本身份不匹配或重复 {key}")
                rows[key] = {k: None if k in ("after_low", "post_break_high") and v == "" else int(v)
                             for k, v in row.items()}
    if mode == "horizon":
        return after_warmup(rows)
    if len(rows) != (90 if mode == "small" else 15):
        raise ValueError(f"{folder} 样本数异常 {len(rows)}")
    return rows


if __name__ == "__main__":
    if not sys.argv[1:]:
        raise SystemExit("请提供至少一个批次目录")
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow("批次,股票日,平均收益%,平均振幅%,平均换手%,触涨,触跌,收涨停,收跌停,封涨,封跌,封涨拍数,涨停成交股,跌停成交股,开板,开板后有低价成交,平均回撤%".split(","))
    keys = None
    for folder in map(Path, sys.argv[1:]):
        batch = read_batch(folder)
        if keys is not None and batch.keys() != keys:
            raise ValueError(f"{folder} 样本未配对")
        keys = batch.keys()
        writer.writerow([folder.name, *summarize(batch.values())])
