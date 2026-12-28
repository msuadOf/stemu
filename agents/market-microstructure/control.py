"""对照未启用 diagnostics 的 horizon 实验，用 JSONL 逐笔重算量价与封单。"""

import argparse
import csv
from contextlib import ExitStack
import json
from dataclasses import dataclass
from pathlib import Path


ARCHIVE = Path(__file__).resolve().parents[1] / "market-lab" / "samples.csv"


@dataclass
class Day:
    ticks: int = 0
    trades: int = 0
    high: int | None = None
    low: int | None = None
    close: int | None = None
    qty: int = 0
    upper_qty: int = 0
    lower_qty: int = 0
    sealed_ticks: int = 0
    reopened: int = 0
    post_seal_upper_qty: int = 0

    def update(self, row, ref):
        upper, lower = int(ref["upper"]), int(ref["lower"])
        if self.ticks == 255 or row["tick"] != self.ticks + 1:
            raise ValueError(f"事件 tick 非预期，已读取 {self.ticks} 拍")
        if row["type"] == "trade":
            qty, price = row["qty"], row["price_cents"]
            if type(qty) is not int or qty <= 0 or type(price) is not int or not lower <= price <= upper:
                raise ValueError("成交量或价格越界")
            self.high = max(price, self.high) if self.trades else price
            self.low = min(price, self.low) if self.trades else price
            self.close = price
            self.trades += 1
            self.qty += qty
            if price == upper:
                self.upper_qty += qty
                if self.sealed_ticks:
                    self.post_seal_upper_qty += qty
            elif self.sealed_ticks:
                self.reopened = 1
            if price == lower:
                self.lower_qty += qty
        elif row["type"] == "tick":
            self.ticks += 1
            if (row["upper"], row["lower"]) != (upper, lower):
                raise ValueError("涨跌停价格不一致")
            # 复用 market-emergence 的观察口径，连续竞价只看每拍末。
            if row["phase"] == "Continuous":
                if row["bids"] and row["bids"][0][0] == upper and not row["asks"]:
                    self.sealed_ticks += 1
                elif self.sealed_ticks:
                    self.reopened = 1
            closing = self.ticks == 255
            if row["day_end"] is not closing or (row["bar"] is not None) != closing:
                raise ValueError("日终标志或日 K 出现时机错误")
            if closing:
                self.check(row["bar"], ref)
        elif row["type"] not in ("order", "cancel", "quote"):
            raise ValueError(f"未知记录 {row['type']}")

    def check(self, bar, ref):
        values = {key: bar[key] for key in ("high", "low", "close")}
        if self.trades:
            for key in values:
                if values[key] != getattr(self, key):
                    raise ValueError(f"{key} 的逐笔复算值与日 K 不符")
        for key in ("qty", "upper_qty", "lower_qty", "sealed_ticks", "reopened",
                    "post_seal_upper_qty"):
            values[key] = getattr(self, key)
        for key, actual in values.items():
            if actual != int(ref[key]):
                raise ValueError(f"{key} 为 {actual}，对照值为 {ref[key]}")
        if self.qty != bar["volume"]:
            raise ValueError(f"逐笔 {self.qty} 股，日 K 为 {bar['volume']} 股")


def compare(rows, reference, receipts=None):
    rows = iter(rows)
    start = next(rows, None)
    if not start or start["type"] != "start" or start["ticks_per_minute"] != 1:
        raise ValueError("需要从第一天开始的分钟档 horizon 记录")
    seed, days, codes = start["seed"], start["days"], start["codes"]
    if not codes or len(set(codes)) != len(codes) or not 1 <= days <= 25:
        raise ValueError("无效证券列表或天数")
    refs = {}
    for ref in reference:
        if int(ref["seed"]) == seed:
            key = ref["date"], ref["code"]
            if key in refs:
                raise ValueError(f"对照数据重复 {seed} {key}")
            refs[key] = ref
    dates = sorted({date for date, _ in refs})[:days]
    states = {(date, code): Day() for date in dates for code in codes}
    if len(dates) != days or not states.keys() <= refs.keys():
        raise ValueError(f"无对应对照数据，seed={seed} 天数={days} 证券={codes}")
    for n, row in enumerate(rows, 2):
        if row["seed"] != seed:
            raise ValueError(f"第 {n} 行 seed 不一致")
        if row["type"] == "end":
            if next(rows, ...) is not ...:
                raise ValueError("end 后存在额外数据")
            break
        key = row["date"], row["code"]
        if key not in states:
            raise ValueError(f"第 {n} 行不在选定样本内 {key}")
        try:
            if receipts is not None and row["type"] == "trade":
                actual = [str(row[k]) for k in
                          "date tick code price_cents qty seller buyer event_seq".split()]
                expected = next(receipts, None)
                if expected != actual:
                    raise ValueError(f"Trade 回执不同，预期 {expected}，实际 {actual}")
            states[key].update(row, refs[key])
        except (ValueError, KeyError, TypeError) as exc:
            raise ValueError(f"第 {n} 行 seed={seed} {key} 对照失败，{exc}") from exc
    else:
        raise ValueError("缺少 end，记录不完整")
    if receipts is not None and next(receipts, None) is not None:
        raise ValueError("对照还存在未匹配的 Trade 回执")
    for key, state in states.items():
        if state.ticks != 255:
            raise ValueError(f"{key} 仅记录 {state.ticks} 拍")
    return (len(states), len(states) * 255, sum(s.trades for s in states.values()),
            sum(s.qty for s in states.values()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    parser.add_argument("--reference", type=Path, help="未开启诊断的 probe.rs horizon 输出 CSV")
    parser.add_argument("--receipts", type=Path, help="同范围的未开诊断逐笔 Trade CSV，无表头")
    args = parser.parse_args()
    source = args.reference if args.reference is not None else ARCHIVE
    try:
        with ExitStack() as files:
            trace = files.enter_context(args.trace.open(encoding="utf-8"))
            csv_file = files.enter_context(source.open(encoding="utf-8"))
            receipts = None
            if args.receipts is not None:
                receipts = csv.reader(files.enter_context(args.receipts.open(encoding="utf-8")))
            refs = csv.DictReader(csv_file)
            if args.reference is None:
                refs = (r for r in refs if r["variant"] == "top" and r["mode"] in ("horizon", "holdout"))
            days, ticks, trades, qty = compare(map(json.loads, trace), refs, receipts)
    except (OSError, KeyError, ValueError, TypeError) as exc:
        parser.error(f"{args.trace} 与 {source} 核对失败，{exc}")
    print(f"一致，{days} 股票日，{ticks} 股票拍，成交 {trades} 笔，{qty} 股")


if __name__ == "__main__":
    main()
