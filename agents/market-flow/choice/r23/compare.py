"""R23 机构实验。对齐四个版本，保留相同种子和逐股比较，复用 R22 离线图廊。"""

import argparse
import csv
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r20.metrics.metrics import CODES, SEEDS, write  # noqa: E402
from r22.charts import charts  # noqa: E402


def join(market, risk):
    def index(rows):
        result = {(int(r["arm"]), r.get("seed", "all"), r["code"]): r for r in rows}
        if len(result) != len(rows):
            raise ValueError("同一分组、种子和股票重复")
        return result

    a, b = index(market), index(risk)
    if not a or a.keys() != b.keys():
        raise ValueError("行情和风险样本不齐")
    for k, r in a.items():
        for field in r.keys() & b[k].keys():
            if r[field] != b[k][field]:
                raise ValueError(f"独立核算不一致 {k} {field}")
    return {k: {**r, **b[k]} for k, r in a.items()}


def paired(a, b, field):
    if not a or a.keys() != b.keys():
        raise ValueError("版本间种子不齐")
    delta = [
        float(b[k][field]) - float(a[k][field])
        for k in a
        if a[k][field] and b[k][field]
    ]
    return (
        sum(x < 0 for x in delta),
        delta.count(0),
        sum(x > 0 for x in delta),
        len(a) - len(delta),
    )


def header(text):
    for old, new in [
        ("R22 · 机构委托与执行记忆", "R23 · 机构等待与成交学习"),
        ("<b>R22</b>", "<b>R23</b>"),
        ("机构委托与执行记忆", "机构等待与成交学习"),
        ("执行记忆", "R23 异质"),
        ("基线", "R22 统一"),
        ("记忆成交等待最久", "异质成交等待最久"),
        ("记忆计划主动量最大", "异质计划主动量最大"),
        ("记忆收盘绝对涨跌幅最大", "异质收盘绝对涨跌幅最大"),
    ]:
        text = text.replace(old, new)
    if "R22 统一" not in text or "R23 异质" not in text:
        raise ValueError("缺少图廊版本标签")
    return text


def read(path):
    with path.open() as f:
        return list(csv.DictReader(f))


def series(root):
    rows = {}
    for suffix, table in (("", "summary"), ("_seeds", "seeds")):
        data = join(
            read(root / f"metrics-results/metrics{suffix}.csv"),
            read(root / f"risk-results/{table}.csv"),
        )
        expected = {
            (a, str(s), c)
            for a in (16, 17, 316, 317)
            for s in (SEEDS if suffix else ["all"])
            for c in ("all", *CODES)
        }
        if data.keys() != expected:
            raise ValueError(f"预期四组完整五股及汇总 {root}")
        rows.update(data)
    return rows


def compare(root, old):
    previous = series(old)
    style = series(root / "style")
    learned = series(root / "inst")
    fields = "days two zero_pct no_trade flat60 silent60 own cv upper lower abs_p95_bp p05_bp p95_bp one multi buy_trend buy_chase_sync buy_chase_sync_pct sell_trend sell_chase_sync sell_chase_sync_pct peak wan_min yuan_bp eligible next_sold next_pct next_return_bp unsold_pct longest_down".split()
    results = []
    comparisons = []
    for price, base in (("original", 16), ("200", 316)):
        for code in ("all", *CODES):
            groups = {}
            for version, table, arm in [
                ("main", previous, base),
                ("uniform", previous, base + 1),
                ("style", style, base + 1),
                ("learned", learned, base + 1),
            ]:
                values = {s: table[arm, str(s), code] for s in ("all", *SEEDS)}
                if version == "uniform":
                    for s, row in values.items():
                        for other in (style, learned):
                            if dict(row, arm=str(base)) != other[base, str(s), code]:
                                raise ValueError(f"R22 对照不一致 {price} {s} {code}")
                sample = values.pop("all")
                results.append(
                    dict(
                        price=price,
                        code=code,
                        version=version,
                        **{k: sample[k] for k in fields},
                    )
                )
                groups[version] = values
            for left, right in (
                ("main", "learned"),
                ("uniform", "style"),
                ("uniform", "learned"),
                ("style", "learned"),
            ):
                for k in fields:
                    lower, same, higher, missing = paired(
                        groups[left], groups[right], k
                    )
                    comparisons.append(
                        dict(
                            price=price,
                            code=code,
                            left=left,
                            right=right,
                            field=k,
                            lower=lower,
                            same=same,
                            higher=higher,
                            missing=missing,
                        )
                    )
    out = root / "comparison"
    out.mkdir()
    write(out / "versions.csv", results)
    write(out / "paired.csv", comparisons)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--r22", type=Path)
    parser.add_argument("--gallery", action="store_true")
    args = parser.parse_args()
    if args.gallery:
        target = args.root / "inst"
        charts.main(target)
        path = target / "charts/index.html"
        path.write_text(header(path.read_text()))
    elif args.r22:
        compare(args.root, args.r22)
    else:
        parser.error("请提供 --r22 对照目录或 --gallery")
