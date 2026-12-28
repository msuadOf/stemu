"""stdin 接收一次完整的 JSONL 调试流，stdout 按股票日输出 JSONL。"""
import argparse
from collections import Counter
from datetime import date
import heapq
import json
import sys


def require(ok, msg):
    if not ok:
        raise ValueError(msg)


def number(value, minimum=1):
    require(type(value) is int and value >= minimum, f"需要 ≥ {minimum} 的整数，收到 {value!r}")
    return value


def mean(total, n):
    return total / n if n else None


def levels(rows, sign):
    require(isinstance(rows, list), "盘口须为数组")
    previous = None
    for price, qty in rows:
        number(price)
        number(qty)
        require(previous is None or sign * (price - previous) > 0, "盘口档位重复或价格乱序")
        previous = price
    return rows[:5]


class Day:
    def __init__(self, row, rate, alerts):
        self.key = {k: row[k] for k in ("seed", "date", "code")}
        self.rate, self.alerts = rate, alerts
        self.tick = 1
        self.phase = None
        self.trades = []
        self.terminations = 0
        self.upper_bid_qty = None
        self.s = Counter()
        self.previous = None
        self.depth = {}
        self.losses = {"bid": [], "ask": []}
        self.changes = []
        self.responses = {w: Counter(hit=0, miss=0, censored=0) for w in (1, 5, 30)}
        self.events = dict(first_seal_tick=None, first_queue_loss_tick=None, first_below_tick=None,
                           prior_upper_bid_qty=None, loss_upper_sell_qty=None, loss_terminations=None)

    def alert(self, event):
        if self.alerts is not None:
            print(json.dumps(dict(self.key, tick=self.tick, event=event)), file=self.alerts, flush=True)

    def mark(self, event):
        if self.events[event] is None:
            self.events[event] = self.tick
            self.alert(event)

    def respond(self, end=False):
        # 每次变价只查之后的首笔主动成交，同拍成交无法证明先后因果。
        for start in self.changes:
            elapsed = self.s["continuous_ticks"] - start
            for w, counts in self.responses.items():
                if end:
                    counts["miss" if elapsed >= w * self.rate else "censored"] += 1
                else:
                    counts["hit" if elapsed <= w * self.rate else "miss"] += 1
        self.changes.clear()

    def observe_depth(self, side, book):
        size = sum(q for _, q in book)
        self.s[side + "_depth5"] += size
        self.s[side + "_levels5"] += len(book)
        # 当前探针股票的最小报价单位均为 1 分。只数可见档内的缺口。
        self.s[side + "_gap_ticks"] += any(abs(p[0] - q[0]) > 1 for p, q in zip(book, book[1:]))
        # 每侧深度分别计时，恢复到下降前的股数。允许同一拍恢复多个下降样本。
        losses = self.losses[side]
        n = self.s["continuous_ticks"]
        while losses and losses[0][0] <= size:
            _, start = heapq.heappop(losses)
            self.s["recovered"] += 1
            self.s["recovery_ticks"] += n - start
        if side in self.depth and self.depth[side] > size:
            heapq.heappush(losses, (self.depth[side], n))
        self.depth[side] = size

    def continuous(self, bids, asks, upper):
        s = self.s
        s["continuous_ticks"] += 1
        if self.trades:
            self.respond()
            # 先读取真实主动方向，再用该腿订单号归并同一拍的多笔成交。
            orders = {}
            for t in self.trades:
                side = t["side"].lower()
                order = number(t[side + "_order"], 0)
                orders.setdefault((side, order), set()).add(t["price_cents"])
            for (side, _), prices in orders.items():
                s[side + "_orders_filled"] += 1
                s["sweep_orders"] += len(prices) > 1
                s["max_sweep_levels"] = max(s["max_sweep_levels"], len(prices))
            s["waiting"] = 0
        else:
            s["no_trade_ticks"] += 1
            s["waiting"] += 1
            s["max_no_trade_ticks"] = max(s["waiting"], s["max_no_trade_ticks"])
            if s["waiting"] == 5 * self.rate:
                self.alert("no_trade_5m")
        self.observe_depth("bid", bids)
        self.observe_depth("ask", asks)
        bid = bids[0][0] if bids else None
        ask = asks[0][0] if asks else None
        if bid and ask:
            require(ask > bid, "连续竞价拍末盘口交叉")
            s["two_sided_ticks"] += 1
            s["spread"] += ask - bid
            s["spread_max"] = max(s["spread_max"], ask - bid)
            for t in self.trades:
                before = t["before"]
                b, a = before["bid_cents"], before["ask_cents"]
                if b is None or a is None:
                    continue
                b, a = int(b), int(a)
                if 0 < b < a:
                    sign = 1 if t["side"] == "Buy" else -1
                    s["impact_samples"] += 1
                    s["impact_bp"] += sign * (bid + ask - b - a) * 10000 / (b + a)
        elif bid:
            s["bid_only_ticks"] += 1
        elif ask:
            s["ask_only_ticks"] += 1
        else:
            s["both_empty_ticks"] += 1
            if self.previous != (None, None):
                self.alert("both_empty")
        if bid == upper and ask is None:
            self.mark("first_seal_tick")
            s["sealed_ticks"] += 1
            self.upper_bid_qty = bids[0][1]
        elif self.events["first_seal_tick"] and self.events["first_queue_loss_tick"] is None:
            self.events.update(prior_upper_bid_qty=self.upper_bid_qty,
                               loss_upper_sell_qty=sum(t["qty"] for t in self.trades
                                                       if t["side"] == "Sell" and t["price_cents"] == upper),
                               loss_terminations=self.terminations)
            self.mark("first_queue_loss_tick")
        if self.previous is not None and self.previous != (bid, ask):
            s["best_changed_ticks"] += 1
            if not self.trades:
                s["best_changed_without_trade_ticks"] += 1
            self.changes.append(s["continuous_ticks"])
        self.previous = bid, ask

    def consume(self, row):
        require(number(row["tick"]) == self.tick, f"预期 tick {self.tick}，日志不连续")
        phase, kind = row["phase"], row["type"]
        require(phase in ("CallAuction", "PreOpen", "Continuous", "ClosingAuction")
                and self.phase in (None, phase), "同拍阶段不一致或未知")
        self.phase = phase
        if kind in ("order", "cancel", "quote"):
            if kind == "order":
                origin = row["fact"]["kind"]["Submitted"]
                side = origin["side"]
                require(side in ("Buy", "Sell"), "未知委托方向")
                qty = origin["qty"]
                require(isinstance(qty, str) and qty.isascii() and qty.isdecimal(), "委托股数格式错误")
                self.s[side.lower() + "_submitted"] += 1
                self.s[side.lower() + "_submitted_qty"] += number(int(qty))
            self.terminations += kind == "cancel"
            self.s[kind + "_facts"] += 1
            return
        if kind == "trade":
            side = row["side"]
            require((phase == "Continuous" and side in ("Buy", "Sell"))
                    or (phase in ("CallAuction", "ClosingAuction") and side is None),
                    f"{phase} 的主动方向无效 {side!r}")
            name = side.lower() if side else "auction"
            self.s[name + "_trades"] += 1
            self.s[name + "_qty"] += number(row["qty"])
            self.s["volume"] += row["qty"]
            self.trades.append(row)
            return
        require(kind == "tick", f"未知行类型 {kind!r}")
        upper, lower = number(row["upper"]), number(row["lower"])
        for t in self.trades:
            require(lower <= number(t["price_cents"]) <= upper, "成交价超出范围")
            if self.events["first_seal_tick"]:
                if t["price_cents"] < upper:
                    self.mark("first_below_tick")
                else:
                    self.s["post_seal_upper_qty"] += t["qty"]
        if phase == "Continuous":
            self.continuous(levels(row["bids"], -1), levels(row["asks"], 1), upper)
        self.phase = None
        self.trades.clear()
        self.terminations = 0
        require(row["day_end"] is (self.tick == 255 * self.rate), "day_end 与每日拍数不符")
        self.tick += 1
        if row["day_end"]:
            require(number(row["bar"]["volume"], 0) == self.s["volume"], "逐笔股数与日 K 不符")
            return self.report()
        require(row["bar"] is None, "非日终不应有日 K")

    def report(self):
        self.respond(end=True)
        s = self.s
        fields = ("continuous_ticks both_empty_ticks bid_only_ticks ask_only_ticks two_sided_ticks "
                  "no_trade_ticks max_no_trade_ticks best_changed_ticks best_changed_without_trade_ticks "
                  "buy_submitted sell_submitted buy_submitted_qty sell_submitted_qty "
                  "order_facts cancel_facts quote_facts buy_trades sell_trades auction_trades "
                  "buy_orders_filled sell_orders_filled sweep_orders max_sweep_levels "
                  "buy_qty sell_qty auction_qty volume sealed_ticks post_seal_upper_qty "
                  "bid_gap_ticks ask_gap_ticks impact_samples recovered")
        out = self.key | self.events | {k: s[k] for k in fields.split()}
        for k in ("bid_depth5", "ask_depth5", "bid_levels5", "ask_levels5"):
            out[k + "_mean"] = mean(s[k], s["continuous_ticks"])
        return dict(out, ticks_per_minute=self.rate,
                    spread_mean_cents=mean(s["spread"], s["two_sided_ticks"]),
                    spread_max_cents=s["spread_max"] or None,
                    impact_mean_bp=mean(s["impact_bp"], s["impact_samples"]),
                    recovery_mean_ticks=mean(s["recovery_ticks"], s["recovered"]),
                    recovery_censored=sum(map(len, self.losses.values())),
                    active_after={f"{w}m": c for w, c in self.responses.items()})


def analyze(lines, out, alerts=None, day_factory=Day):
    ended = False
    header = None
    days = 0
    current = None
    remaining = set()
    states = {}
    for n, line in enumerate(lines, 1):
        try:
            row = json.loads(line)
            kind = row["type"]
            require(not ended, "end 之后还有数据")
            if header is None:
                require(kind == "start", "首行应为 start")
                require(number(row["version"]) == 1, "不支持的调试格式版本")
                number(row["seed"], 0)
                number(row["days"])
                rate = number(row["ticks_per_minute"])
                codes = row["codes"]
                require(isinstance(codes, list) and codes and len(set(codes)) == len(codes)
                        and all(isinstance(c, str) and c for c in codes), "证券列表无效")
                header = row
                continue
            require(number(row["seed"], 0) == header["seed"], "seed 不一致")
            if kind == "end":
                require(days == header["days"] and not remaining, "股票日缺失或不完整")
                ended = True
                continue
            d, code = date.fromisoformat(row["date"]), row["code"]
            if d != current:
                require(not remaining and (current is None or d > current), "上一日不完整或日期乱序")
                days += 1
                require(days <= header["days"], "天数超出 start 声明")
                current, remaining = d, set(codes)
            require(code in remaining, f"意外证券或已日结 {code}")
            if code not in states:
                states[code] = day_factory(row, rate, alerts)
            result = states[code].consume(row)
            if result is not None:
                print(json.dumps(result, allow_nan=False), file=out, flush=True)
                remaining.remove(code)
                del states[code]
        except (KeyError, ValueError, TypeError, OverflowError) as e:
            raise ValueError(f"日志第 {n} 行错误，检查调试流与生成器版本：{e}") from e
    require(ended, "调试流缺少 end，请检查生成进程是否异常终止")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--alerts", action="store_true", help="实时向 stderr 输出异常和封板事件")
    args = parser.parse_args()
    try:
        analyze(sys.stdin, sys.stdout, sys.stderr if args.alerts else None)
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
