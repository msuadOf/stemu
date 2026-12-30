"""把最近端点和换算后重做的独立试验对齐原矩阵，检查每一份共用对照。"""

from concurrent.futures import ProcessPoolExecutor
import csv
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(HERE / d) for d in ("stats", "tape")]
from batch import SEEDS, publish, check_replay  # noqa: E402
from orders import check  # noqa: E402
from paths import paired  # noqa: E402

MATCHED = ("matched-trend", "matched-permute", "matched-cross", "matched-edge")
FIELDS = "two no_trade missing_bid lower upper frozen60 penny60 quoted60 active sweeps sweep100 sweep5 jump100 pairs".split()


def read(path):
    with path.open() as f:
        return list(csv.DictReader(f))


def arm(data, price, version):
    rows = [row for row in data if row["price"] == price and row["version"] == version]
    check(rows, price, version)
    return rows


def same(actual, reference):
    def plain(rows):
        result = {
            (r["price"], r["code"], r["seed"]): {
                k: v for k, v in r.items() if k != "version"
            }
            for r in rows
        }
        check(result and len(result) == len(rows), "重复或空缺", len(result), len(rows))
        return result

    check(
        plain(actual) == plain(reference), "共用对照未能复现", actual[0], reference[0]
    )


def tally(rows, field):
    seeds = {r["seed"]: int(r[field]) for r in rows}
    check(len(rows) == len(seeds) and "all" in seeds, "种子汇总不全", field)
    total = seeds.pop("all")
    check(total == sum(seeds.values()), field, total)
    return seeds


def effects(a, b, records):
    left, right = a[0], b[0]
    price = left["price"]
    out = []
    for code in ("all", "600101"):
        for k in FIELDS:

            def extract(rows):
                return tally([r for r in rows if r["code"] == code], k)

            old, new = extract(a), extract(b)
            check(old.keys() == new.keys() == {str(x) for x in SEEDS}, price, k, code)
            change = paired({s: new[str(s)] - old[str(s)] for s in SEEDS})
            if k != "upper" and k != "pairs":
                (record,) = [
                    r
                    for r in records
                    if r["price"] == price and r["code"] == code and r["field"] == k
                ]
                check(
                    all(str(v) == record[f] for f, v in change.items()), record, change
                )
            out.append(
                dict(
                    price=price,
                    reference=left["version"],
                    version=right["version"],
                    code=code,
                    field=k,
                    before=sum(old.values()),
                    after=sum(new.values()),
                    **change,
                )
            )
    return out


def check_edge(job):
    root, seed = job
    check_replay(root / "edge/arm-317" / str(seed), root / "base/arm-316" / str(seed))
    return seed


def confirm(root, out):
    baseline = read(HERE / "stats/results/market.csv")
    edge = read(root / "edge/verified/market.csv")
    compare = read(root / "edge/verified/paired.csv")
    all_changes = []
    for price in ("original", "200"):
        a = arm(edge, price, "main")
        b = arm(edge, price, "edge")
        same(a, arm(baseline, price, "main"))
        if price == "200":
            same(a, b)
        all_changes.extend(effects(a, b, compare))
    anchor = arm(baseline, "200", "value")
    matched = list(anchor)
    for variant in MATCHED:
        folder = root / variant / "verified"
        extra = read(folder / "market.csv")
        single = variant.removeprefix("matched-")
        check(
            {r["version"] for r in extra} == {variant, "main"} and len(extra) == 240,
            variant,
            "价档或版本缺失",
        )
        same(arm(extra, "200", "main"), anchor)
        same(arm(extra, "original", "main"), arm(baseline, "original", "main"))
        same(
            arm(extra, "original", variant),
            arm(edge if single == "edge" else baseline, "original", single),
        )
        group = arm(extra, "200", variant)
        all_changes.extend(effects(anchor, group, read(folder / "paired.csv")))
        matched.extend(group)

    print("16 路复核旧高价最近端点实验的完整交易路径", flush=True)
    with ProcessPoolExecutor(16) as pool:
        check(
            list(pool.map(check_edge, [(root, s) for s in SEEDS])) == list(SEEDS),
            "旧高价不一致",
        )
    print("27 局日线、分钟、计划、申报成交记录与交割完全一致")
    out.mkdir(exist_ok=True)
    publish(out / "edge.csv", edge)
    publish(out / "matched.csv", matched)
    publish(out / "effects.csv", all_changes)
    print("最近端点、同尺度、配对增量", len(edge), len(matched), len(all_changes))


if __name__ == "__main__":
    confirm(*map(Path, sys.argv[1:]))
