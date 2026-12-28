"""逐笔复算对照，手工构造有封单、开板、再封与零成交的样本。"""

import unittest

from control import compare


def stream():
    yield dict(type="start", seed=7, ticks_per_minute=1, days=1, codes=["000812"])
    for tick in range(1, 256):
        phase = ("CallAuction" if tick <= 10 else "PreOpen" if tick <= 15
                 else "Continuous" if tick <= 252 else "ClosingAuction")
        base = dict(seed=7, date="2030-01-02", code="000812", tick=tick, phase=phase)
        if tick in (16, 17, 18):
            yield dict(base, type="trade", qty=100, price_cents=99 if tick == 17 else 110)
        bar = dict(high=110, low=99, close=110, volume=300) if tick == 255 else None
        yield dict(base, type="tick", bids=[[110, 100]] if tick in (16, 18) else [],
                   asks=[], upper=110, lower=90, bar=bar, day_end=tick == 255)
    yield dict(type="end", seed=7)


def reference():
    return dict(seed="7", date="2030-01-02", code="000812", high="110", low="99",
                close="110", qty="300", upper="110", lower="90", upper_qty="200",
                lower_qty="0", sealed_ticks="2", reopened="1", post_seal_upper_qty="100")


class Control(unittest.TestCase):
    def test_receipt_identity_and_order(self):
        rows = list(stream())
        receipts = []
        for row in rows:
            if row["type"] == "trade":
                row.update(seller=7, buyer=8, event_seq=row["tick"])
                receipts.append([str(row[k]) for k in
                                 "date tick code price_cents qty seller buyer event_seq".split()])
        self.assertEqual(compare(rows, [reference()], iter(receipts)), (1, 255, 3, 300))
        for bad in [receipts[:-1], receipts[::-1], receipts * 2]:
            with self.assertRaises(ValueError):
                compare(rows, [reference()], iter(bad))
        rows[16]["buyer"] = 9
        with self.assertRaises(ValueError):
            compare(rows, [reference()], iter(receipts))

    def test_filtered_code(self):
        other = dict(reference(), code="600101")
        self.assertEqual(compare(stream(), [reference(), other]), (1, 255, 3, 300))

    def test_empty_day(self):
        rows = [r for r in stream() if r["type"] != "trade"]
        for row in rows[1:-1]:
            row["bids"] = []
        rows[-2]["bar"] = dict(high=100, low=100, close=100, volume=0)
        empty = dict(reference(), high="100", low="100", close="100", qty="0",
                     upper_qty="0", sealed_ticks="0", reopened="0", post_seal_upper_qty="0")
        self.assertEqual(compare(rows, [empty]), (1, 255, 0, 0))

    def test_damaged_stream(self):
        for index in (0, 5, 16, -2, -1):
            rows = list(stream())
            del rows[index]
            with self.subTest(index=index), self.assertRaises(ValueError):
                compare(rows, [reference()])

    def test_trailing_null(self):
        with self.assertRaises(ValueError):
            compare([*stream(), None], [reference()])

    def test_control_mismatch(self):
        for key in ("high", "qty", "sealed_ticks", "post_seal_upper_qty", "reopened"):
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, key):
                compare(stream(), [dict(reference(), **{key: "999"})])

    def test_off_limit_trade_price_drift(self):
        rows = list(stream())
        for row in rows:
            if row["type"] == "trade" and row["price_cents"] == 99:
                row["price_cents"] = 98
        with self.assertRaisesRegex(ValueError, "low"):
            compare(rows, [reference()])

    def test_no_wrong_seed_or_duration(self):
        for key, value in (("seed", 42), ("days", 2), ("ticks_per_minute", 60)):
            rows = list(stream())
            rows[0][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                compare(rows, [reference()])
