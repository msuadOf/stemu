"""将多个「版本-组别」目录中的完整 CSV 和 train 的日内分析归档到当前目录。"""
import csv
import gzip
import io
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from compare import CODES, SEEDS, read, summarize


def collect(folders):
    records = []
    for folder in folders:
        for error in folder.glob("*.err"):
            if error.stat().st_size:
                raise ValueError(f"{error} 有执行错误")
        name, group, rows = read(folder)
        records.extend(dict(variant=name, group=group, **r) for r in rows)
    if not records:
        raise ValueError("至少提供一组完整的日级数据")
    return records


def micro(rows):
    keys = {(r["seed"], r["date"], r["code"]) for r in rows}
    dates = {r["date"] for r in rows}
    expected = {(s, d, c) for s in SEEDS["train"] for d in dates for c in CODES}
    if len(dates) != 25 or keys != expected or len(keys) != len(rows):
        raise ValueError("日内记录必须与 train 的 375 个股票日逐一对应")
    fields = ("continuous_ticks no_trade_ticks buy_trades sell_trades buy_qty sell_qty "
              "sweep_orders sealed_ticks volume").split()
    return dict(**{key: sum(r[key] for r in rows) for key in fields},
                miss_5m=sum(r["active_after"]["5m"]["miss"] for r in rows))


def write(out, rows):
    writer = csv.DictWriter(out, fieldnames=rows[0], lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


def comparisons(records):
    """合并四组分钟档，不把大规模档或已汇总的样本重复计入。"""
    return summarize(records, include_fifteen=True)


def main(paths):
    folders = [Path(p) for p in paths]
    records = collect([p for p in folders if not p.name.endswith("-trace")])
    daily = list(comparisons(records))
    flow = []
    for folder in folders:
        if not folder.name.endswith("-trace"):
            continue
        name = folder.name[:-6]
        rows = []
        for seed in SEEDS["train"]:
            error = folder / f"{seed}.err"
            if error.stat().st_size:
                raise ValueError(f"{error} 有执行错误")
            with (folder / f"{seed}.summary").open() as source:
                rows.extend(json.loads(line) for line in source)
        stats = micro(rows)
        ref = {(r["seed"], r["date"], r["code"]): r["qty"] for r in records
               if r["variant"] == name and r["group"] == "train"}
        if ref != {(r["seed"], r["date"], r["code"]): r["volume"] for r in rows}:
            raise ValueError(f"{name} 逐日成交量与日级重放不符")
        flow.append(dict(variant=name, **stats))
    if not flow:
        raise ValueError("至少提供一个对应的日内分析目录")
    with gzip.GzipFile("samples.csv.gz", "wb", mtime=0) as stream:
        with io.TextIOWrapper(stream, encoding="utf-8", newline="") as out:
            write(out, records)
    for path, rows in [("comparison.csv", daily), ("flow.csv", flow)]:
        with open(path, "w", encoding="utf-8", newline="") as out:
            write(out, rows)


if __name__ == "__main__":
    main(sys.argv[1:])
