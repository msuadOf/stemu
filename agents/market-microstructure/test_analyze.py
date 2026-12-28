"""流式分析契约，按日校验完整性并区分集合竞价与连续竞价。"""
import io
import json
import unittest

from analyze import analyze

START = dict(type="start", version=1, seed=42, codes=["600101"], ticks_per_minute=1, days=1)
END = dict(type="end", seed=42)


def tick(n, bids=(), asks=(), phase="Continuous", volume=None, **fields):
    return dict(type="tick", seed=42, code="600101", date="2030-01-02", tick=n,
                phase=phase, bids=bids, asks=asks, upper=110, lower=90, last_cents=100,
                day_end=volume is not None, bar=None if volume is None else
                dict(high=100, low=100, close=100, volume=volume)) | fields


def trade(row, side, qty=100):
    return {k: row[k] for k in ("seed", "date", "code", "tick", "phase")} | dict(
        type="trade", side=side, qty=qty, price_cents=100, buy_order=3, sell_order=5,
        before=dict(bid_cents="100", ask_cents="102", bid_depth="300", ask_depth="100"))


def complete(rows):
    # 只为单股短样本补齐不参与连续竞价统计的收盘阶段。
    last = rows[-1]
    if last.get("day_end") and last["tick"] < 255:
        yield from rows[:-1]
        yield last | dict(day_end=False, bar=None)
        for n in range(last["tick"] + 1, 256):
            yield tick(n, phase="ClosingAuction", volume=last["bar"]["volume"] if n == 255 else None)
    else:
        yield from rows


def run(*rows):
    out = io.StringIO()
    analyze((json.dumps(r) for r in (START, *complete(rows), END)), out)
    return json.loads(out.getvalue())


class StreamTest(unittest.TestCase):
    def test_auction_and_signed_impact(self):
        opening = tick(1, phase="CallAuction")
        first = tick(2, [[99, 100], [97, 50]], [[101, 200]])
        second = tick(3, [[98, 20]], [[101, 200]])
        third = tick(4, [[99, 200]], [[101, 200]])
        end = tick(5, phase="ClosingAuction", volume=350)
        r = run(trade(opening, None, 250), opening, first, trade(second, "Sell"),
                second, third, end)
        self.assertEqual((r["auction_qty"], r["sell_qty"], r["buy_qty"]), (250, 100, 0))
        self.assertEqual((r["continuous_ticks"], r["both_empty_ticks"]), (3, 0))
        self.assertEqual((r["bid_gap_ticks"], r["bid_depth5_mean"]), (1, 370 / 3))
        self.assertEqual(r["spread_mean_cents"], 7 / 3)
        self.assertAlmostEqual(r["impact_mean_bp"], 1.5 / 101 * 10000)
        self.assertEqual((r["recovered"], r["recovery_mean_ticks"]), (1, 1))
        self.assertEqual(r["best_changed_ticks"], 2)
        self.assertEqual(r["active_after"]["1m"], dict(hit=0, miss=1, censored=1))

    def test_one_sided_submissions_without_trades(self):
        row = tick(1, asks=[[102, 100]], volume=0)
        order = row | dict(type="order", fact={"kind": {"Submitted": {"side": "Sell", "qty": "100"}}})
        r = run(order, row)
        self.assertEqual((r["buy_submitted"], r["sell_submitted"], r["sell_submitted_qty"],
                          r["sell_trades"]), (0, 1, 100, 0))

    def test_empty_and_waiting(self):
        r = run(tick(1), tick(2, [[90, 300]]), tick(3, [[90, 300]], volume=0))
        self.assertEqual((r["no_trade_ticks"], r["max_no_trade_ticks"]), (3, 3))
        self.assertEqual((r["both_empty_ticks"], r["bid_only_ticks"]), (1, 2))
        self.assertIsNone(r["spread_mean_cents"])
        self.assertIsNone(r["impact_mean_bp"])
        self.assertEqual(r["volume"], 0)

    def test_response_and_censor(self):
        row = tick(3, [[99, 1]], [[101, 1]], volume=100)
        r = run(tick(1, [[98, 100]], [[101, 200]]), tick(2), trade(row, "Buy"), row)
        self.assertEqual(r["active_after"]["1m"], dict(hit=1, miss=0, censored=1))
        self.assertEqual(r["recovery_censored"], 2)

    def test_seal_queue_is_distinct_from_trade(self):
        sealed = tick(1, [[110, 250]])
        broken = tick(2)
        end = tick(3, volume=100)
        r = run(sealed, broken, trade(end, "Sell"), end)
        self.assertEqual((r["first_seal_tick"], r["first_queue_loss_tick"],
                          r["first_below_tick"]), (1, 2, 3))

    def test_first_queue_loss_compares_last_depth_with_active_sales(self):
        sealed = tick(1, [[110, 250], [109, 500]])
        broken = tick(2, [[109, 500]], [[110, 100]], volume=250)
        sell = trade(broken, "Sell", 250) | dict(price_cents=110)
        r = run(sealed, sell, broken)
        self.assertEqual((r["prior_upper_bid_qty"], r["loss_upper_sell_qty"],
                          r["loss_terminations"]), (250, 250, 0))
        cancel = broken | dict(type="cancel")
        r = run(sealed, cancel, broken | dict(bar=dict(volume=0)))
        self.assertEqual((r["loss_upper_sell_qty"], r["loss_terminations"]), (0, 1))

    def test_multi_level_active_order(self):
        row = tick(1, [[98, 300]], [[104, 100]], volume=300)
        a = trade(row, "Buy")
        b = a | dict(price_cents=102)
        r = run(a, a, b, row)
        self.assertEqual((r["buy_trades"], r["buy_orders_filled"], r["sweep_orders"],
                          r["max_sweep_levels"]), (3, 1, 1, 2))

    def test_unknown_version(self):
        with self.assertRaises(ValueError):
            analyze(map(json.dumps, [START | dict(version=2), *complete([tick(1, volume=0)]), END]),
                    io.StringIO())

    def test_live_before_eof(self):
        out, alerts = io.StringIO(), io.StringIO()

        def source():
            yield json.dumps(START)
            yield json.dumps(tick(1))
            self.assertIn("both_empty", alerts.getvalue())
            yield from map(json.dumps, complete([tick(2, volume=0)]))
            self.assertEqual(json.loads(out.getvalue())["code"], "600101")
            yield json.dumps(END)
        analyze(source(), out, alerts)

    def test_corruption(self):
        for rows in ([tick(1, volume=100)], [tick(1), tick(3, volume=0)],
                     [tick(1, [[99, 1], [100, 1]], volume=0)],
                     [tick(1, [[101, 1]], [[99, 1]], volume=0)],
                     [trade(tick(1), "Bad"), tick(1, volume=100)],
                     [tick(1, volume=0), tick(1, volume=0)], [tick(1)]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                run(*rows)
        with self.assertRaises(ValueError):
            analyze([json.dumps(START)], io.StringIO())

    def test_parallel_stocks_and_date_reset(self):
        out = io.StringIO()
        rows = [START | dict(codes=["600101", "000812"], days=2)]
        for date in ("2030-01-02", "2030-01-03"):
            for n in range(1, 256):
                for code in ("600101", "000812"):
                    rows.append(tick(n, [[99, 1]], phase="Continuous" if n <= 2 else "ClosingAuction",
                                     volume=0 if n == 255 else None,
                                     date=date, code=code))
        analyze(map(json.dumps, [*rows, END]), out)
        days = list(map(json.loads, out.getvalue().splitlines()))
        self.assertEqual(len(days), 4)
        self.assertTrue(all(row["max_no_trade_ticks"] == 2 for row in days))
