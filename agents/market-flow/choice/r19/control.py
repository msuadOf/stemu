"""同种子同资产对照机构主动计划，核对两组实际成交。"""

import csv
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from gallery import prior, read, summary

MODES = ("dual", "passive")


def match_opening(a, b):
    def assets(rows):
        start = {}
        for row in rows:
            if row["day"] != "1":
                continue
            key = row["code"], row["owner"], row["kind"]
            if key in start or not all(key):
                raise ValueError(f"首日账户缺失或重复 {key}")
            start[key] = int(row["cash0"]), int(row["qty0"])
        if not start:
            raise ValueError("缺少首日资产")
        return start

    if assets(a) != assets(b):
        raise ValueError("主动开关两组初始资金或股份不一致")


def paired(job):
    root, seed = job
    accounts = []
    groups = {}
    for mode in MODES:
        with (root / mode / f"{seed}.accounts").open() as f:
            accounts.append(list(csv.DictReader(f)))
        groups[mode] = read((root, mode, seed, 5))
    match_opening(*accounts)

    def align(rows):
        if any(r["own"] for r in rows):
            raise ValueError(f"发生自成交 {seed}")
        return {
            (r["day"], r["date"], r["code"], r["prev"] if r["day"] == 1 else None)
            for r in rows
        }

    if align(groups["dual"]) != align(groups["passive"]):
        raise ValueError(f"开局价或股票日不匹配 {seed}")
    return groups


def main(root):
    print(f"同资产开关核对 {len(prior.SEEDS)} 路", flush=True)
    with ProcessPoolExecutor(len(prior.SEEDS)) as pool:
        groups = list(pool.map(paired, [(root, s) for s in prior.SEEDS]))
    records = []
    for mode in MODES:
        for group in groups:
            rows = group[mode]
            records.append(dict(mode=mode, seed=rows[0]["seed"], **summary(rows)))
        records.append(
            dict(
                mode=mode,
                seed="all",
                **summary([r for group in groups for r in group[mode]]),
            )
        )
    prior.write(root / "control.csv", records)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
