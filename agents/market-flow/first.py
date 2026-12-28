"""从已按 analyze.py 验收的完整 intraday_trace 读取首笔成交、原始原因和竞价风险单。"""
import csv
import json
import sys
from dataclasses import dataclass, field


@dataclass
class Opening:
    orders: dict = field(default_factory=dict)
    first: dict = field(default_factory=dict)
    reference: int | None = None
    buy: int = 0
    sell: int = 0

    def update(self, row):
        if row["type"] == "tick" and row["tick"] == 1:
            if self.first:
                raise ValueError("首拍已成交，不能用拍末价代替开盘前参考价")
            self.reference = row["last_cents"]
        elif row["type"] == "order" and (not self.first or row["phase"] == "CallAuction"):
            order = row["fact"]["kind"]["Submitted"]
            raw = order["motive"]
            if isinstance(raw, dict):
                name, = raw
                if name == "Retail":
                    name += "." + raw[name]["reason"]
            elif isinstance(raw, str):
                name = raw
            else:
                raise ValueError(f"委托缺少可解释来源 {order}")
            if row["phase"] == "CallAuction" and name == "Retail.PositionRisk":
                self.buy += order["side"] == "Buy"
                self.sell += order["side"] == "Sell"
            self.orders[order["order"]] = (order["side"], int(order["account"]), name, row["phase"])
        elif row["type"] == "trade" and not self.first:
            result = dict(price=row["price_cents"], tick=row["tick"], phase=row["phase"],
                          active=row["side"])
            for side, account in (("buy", "buyer"), ("sell", "seller")):
                order = row[side + "_order"]
                if order not in self.orders:
                    raise ValueError(f"无对应委托 {order}")
                direction, owner, motive, phase = self.orders[order]
                if (direction, owner) != (side.title(), row[account]):
                    raise ValueError(f"委托 {order} 与成交方向或账户不符")
                result[side] = motive
                result[side + "_phase"] = phase
            self.first = result
            self.orders.clear()

    def finish(self, bar):
        if self.reference is None or bool(bar["volume"]) != bool(self.first):
            raise ValueError("缺少首拍或首笔记录与日成交量不符")
        if self.first and self.first["price"] != bar["open"]:
            raise ValueError("首笔成交价与日开盘价不符")


def report(rows):
    rows = iter(rows)
    start = next(rows)
    if start["type"] != "start":
        raise ValueError("缺少 start")
    pending, result = {}, {}
    for row in rows:
        if row["seed"] != start["seed"]:
            raise ValueError("混入其他 seed")
        if row["type"] == "end":
            if pending or next(rows, None) is not None:
                raise ValueError("存在未完成交易日或额外行")
            break
        key = row["date"], row["code"]
        if key in result or row["code"] not in start["codes"]:
            raise ValueError(f"错误股票日 {key}")
        if key not in pending:
            pending[key] = Opening()
        day = pending[key]
        day.update(row)
        if row["type"] == "tick" and row["day_end"]:
            day.finish(row["bar"])
            result[key] = dict(seed=row["seed"], date=key[0], code=key[1], reference=day.reference,
                               risk_buy=day.buy, risk_sell=day.sell, **day.first)
            del pending[key]
    else:
        raise ValueError("缺少 end")
    dates = {date for date, _ in result}
    if len(dates) != start["days"] or len(result) != len(dates) * len(start["codes"]):
        raise ValueError("股票日不完整")
    return result.values()


if __name__ == "__main__":
    writer = csv.DictWriter(sys.stdout, fieldnames=(
        "seed date code reference risk_buy risk_sell price tick phase active buy buy_phase sell sell_phase"
    ).split(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(report(map(json.loads, sys.stdin)))
