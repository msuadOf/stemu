"""流式读取 intraday_trace 秒档，输出逐股票日与全部样本的 CSV。"""
import argparse
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
import csv
import io
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "market-microstructure"))
from analyze import Day, analyze, mean, require


class SecondDay(Day):
    def __init__(self, row, rate, alerts):
        require(rate == 60, "仅接受每分钟 60 拍的秒档")
        super().__init__(row, rate, alerts)
        self.last = None
        self.gaps = Counter()
        self.jumps = Counter()

    def continuous(self, bids, asks, upper):
        super().continuous(bids, asks, upper)
        for trade in self.trades:
            price = trade["price_cents"]
            now = self.s["continuous_ticks"]
            if self.last is not None:
                previous_time, previous_price = self.last
                self.gaps[now - previous_time] += 1
                self.jumps[abs(price - previous_price)] += 1
            self.last = now, price

    def report(self):
        return dict(super().report(), gaps=self.gaps, jumps=self.jumps,
                    impact_sum=self.s["impact_bp"], recovery_sum=self.s["recovery_ticks"])


def distribution(days, field):
    hist = Counter()
    for day in days:
        for value, count in day[field].items():
            hist[int(value)] += count
    return hist


def quantile(hist, percent):
    target = (sum(hist.values()) * percent + 99) // 100
    for value, count in sorted(hist.items()):
        target -= count
        if target <= 0:
            return value
    return None


def summarize(days):
    require(days, "缺少完整股票日")
    keys = {(d["seed"], d["date"], d["code"]) for d in days}
    require(len(keys) == len(days), "重复的 seed、日期和证券")

    def total(field):
        return sum(day[field] for day in days)

    gaps, jumps = distribution(days, "gaps"), distribution(days, "jumps")
    pairs = sum(gaps.values())
    return dict(stock_days=len(days), continuous_seconds=total("continuous_ticks"),
                no_trade_seconds=total("no_trade_ticks"),
                max_silence_s=max(d["max_no_trade_ticks"] for d in days),
                trades=total("buy_trades") + total("sell_trades"), pairs=pairs,
                same_second=gaps[0], gap_mean_s=mean(sum(k * v for k, v in gaps.items()), pairs),
                gap_p50_s=quantile(gaps, 50), gap_p95_s=quantile(gaps, 95),
                jump_mean_cents=mean(sum(k * v for k, v in jumps.items()), pairs),
                jump_p95_cents=quantile(jumps, 95), jump_max_cents=max(jumps, default=None),
                jump_over_one_cent=pairs - jumps[0] - jumps[1],
                impact_samples=total("impact_samples"),
                impact_mean_bp=mean(total("impact_sum"), total("impact_samples")),
                recovered=total("recovered"), recovery_censored=total("recovery_censored"),
                recovery_mean_s=mean(total("recovery_sum"), total("recovered")))


def read_stream(source):
    # 仅留每股每天的统计与直方图，整条流校验成功后才对外输出。
    out = io.StringIO()
    analyze(source, out, day_factory=SecondDay)
    return [json.loads(line) for line in out.getvalue().splitlines()]


def read_path(path):
    try:
        with path.open(encoding="utf-8") as source:
            return read_stream(source)
    except (OSError, ValueError) as exc:
        raise ValueError(f"{path} 读取失败，{exc}") from exc


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="*", type=Path, help="一个或多个完整 JSONL 文件，省略时读 stdin")
    args = parser.parse_args()
    try:
        if args.paths:
            with ProcessPoolExecutor(max_workers=min(8, len(args.paths))) as pool:
                days = [day for group in pool.map(read_path, args.paths) for day in group]
        else:
            days = read_stream(sys.stdin)
        result = summarize(days)
        writer = csv.DictWriter(sys.stdout, fieldnames=["seed", "date", "code", *result],
                                lineterminator="\n")
        writer.writeheader()
        for day in days:
            writer.writerow(dict(seed=day["seed"], date=day["date"], code=day["code"],
                                 **summarize([day])))
        writer.writerow(dict(code="all", **result))
    except (OSError, ValueError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
