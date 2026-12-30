"""逐单重建先区分可成交性、实际成交腿、同拍拒单和收盘终止。"""

import unittest

from orders import Tape, liquidity, summary


def submit(
    tape,
    order,
    side,
    price,
    qty,
    bid,
    ask,
    tick=16,
    reject=None,
    phase="Continuous",
    owner=10,
):
    tape.enter(tick, order, phase, f"Fixed({price})", side, qty, bid, ask)
    if reject:
        tape.reject(order, reject)
    else:
        tape.accept(order, price, 1, 1200)
    tape.fact(
        1,
        tick,
        {
            "Submitted": dict(
                account=owner,
                code=3,
                order=order,
                qty=qty,
                side=side,
                motive="InstitutionIntraday",
                plan=None,
            )
        },
    )


def close(tape, order, qty, account=10, reason="DayEnd", tick=255):
    tape.fact(
        1,
        tick,
        {
            "Terminated": dict(
                order=order, code=3, account=account, qty=qty, reason=reason
            )
        },
    )


class OrderTests(unittest.TestCase):
    def test_which_side_can_fill(self):
        for own, price, bid, ask, result in [
            ("Buy", 998, 998, 999, 0),
            ("Sell", 999, 998, 999, 0),
            ("Sell", 998, 998, 999, 1),
            ("Buy", 999, 998, 999, 1),
            ("Sell", 900, 0, 999, 0),
            ("Buy", 999, 998, 0, 0),
        ]:
            self.assertEqual(liquidity(own, price, bid, ask), result)

    def test_partial_sale_later_bought(self):
        t = Tape()
        submit(t, 1, "Buy", 998, 300, 0, 0)
        submit(t, 2, "Sell", 998, 500, 998, 0, owner=9)
        t.fact(
            1,
            16,
            {
                "Execution": dict(
                    code=3, maker=2, taker=1, side="Sell", qty=300, price_cents=998
                )
            },
        )
        close(t, 2, 200, 9)
        first, second = t.finish()
        self.assertEqual(
            (first["passive"], second["aggressive"], second["remaining"]),
            (300, 300, 200),
        )
        self.assertEqual((first["reason"], second["reason"]), ("Filled", "DayEnd"))
        self.assertEqual(summary([first, second])["volume"], 300)

    def test_aborted_never_entered_book(self):
        t = Tape()
        submit(t, 1, "Buy", 998, 100, 901, 998, reject="PriceCageExceeded")
        close(t, 1, 100, reason="Aborted", tick=16)
        (one,) = t.finish()
        self.assertEqual(
            (one["marketable"], one["rejection"]), ("", "PriceCageExceeded")
        )

    def test_auction(self):
        t = Tape()
        submit(t, 1, "Buy", 998, 100, 0, 0, tick=5, phase="CallAuction")
        submit(t, 2, "Sell", 998, 100, 998, 0, tick=9, phase="CallAuction")
        t.fact(
            1,
            10,
            {
                "Execution": dict(
                    code=3, maker=2, taker=1, side=None, qty=100, price_cents=998
                )
            },
        )
        first, second = t.finish()
        self.assertEqual(
            (first["marketable"], second["auction"], second["aggressive"]), ("", 100, 0)
        )

    def test_must_reconcile(self):
        t = Tape()
        submit(t, 1, "Sell", 999, 100, 998, 1000)
        with self.assertRaises(ValueError):
            t.finish()
        with self.assertRaises(ValueError):
            close(t, 1, 200)
        with self.assertRaises(ValueError):
            close(t, 1, 100, account=11)

    def test_crossing_order_must_execute(self):
        t = Tape()
        submit(t, 1, "Buy", 999, 100, 998, 999)
        close(t, 1, 100)
        with self.assertRaises(ValueError):
            t.finish()

    def test_identifiers(self):
        t = Tape()
        t.enter(16, 1, "Continuous", "Fixed(100)", "Buy", 100, 0, 0)
        with self.assertRaises(ValueError):
            t.enter(16, 1, "Continuous", "Fixed(100)", "Buy", 100, 0, 0)
        with self.assertRaises(ValueError):
            t.accept(1, 100, 101, 120)
        with self.assertRaises(ValueError):
            t.accept(1, 102, 99, 120)
