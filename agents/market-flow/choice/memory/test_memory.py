"""核对日内分账向跨日库存和损益的转换。"""
import io
import unittest
from memory import HERE, Leg, archive, reconcile, summarize, write


class Mark(unittest.TestCase):
    def test_missing_trade_day_and_round_trip(self):
        book = Leg()
        book.step(1000, 100, -500, 100)
        book.step(980, 0, 0, 0)
        self.assertEqual((book.pnl, book.net), (-2500, 100))
        book.step(1010, -100, -600, 100)
        self.assertEqual((book.pnl, book.net), (-100, 0))
        self.assertEqual(book.exit, 1)

    def test_sale_of_initial_holding_is_relative(self):
        book = Leg()
        book.step(2000, -200, -100, 200)
        book.step(1900, 100, -50, 100)
        self.assertEqual((book.pnl, book.net, book.entry), (19850, -100, 0))
        book.step(1950, 200, -150, 200)
        self.assertEqual((book.pnl, book.net, book.entry), (14700, 100, 1))

    def test_add_reduce_reentry(self):
        book = Leg()
        for net in (100, 100, -100, -200, 0, 100, 200):
            book.step(1000, net, 0, abs(net))
        self.assertEqual((book.entry, book.add, book.reduce, book.exit), (2, 1, 1, 1))
        self.assertEqual(book.reentry, 1)
        self.assertEqual(book.long_days, 4)

    def test_late_first_trade_and_bad_quantity(self):
        book = Leg()
        book.step(1000, 0, 0, 0)
        book.step(1200, 100, -600, 100)
        self.assertEqual(book.pnl, -600)
        for qty in [99, 101]:
            with self.assertRaises(ValueError):
                book.step(1010, 100, 0, qty)

    def test_legs_must_reconcile(self):
        with self.assertRaises(ValueError):
            reconcile(dict(t_net=5, p_net=0, net=10, t_external=5, p_external=0, external=5,
                           p_pnl=0, t_pnl=-10, pnl=-10))

    def test_opposite_exposure_excludes_flat(self):
        rows = [dict(seed=7, t_external=1, p_external=1, t_pnl=-1, p_pnl=1,
                     t_day_sum=-1, p_day_sum=1, t_net=-1, p_net=net,
                     **{role+k:0 for role in ("t_", "p_")
                        for k in ("entry", "add", "reduce", "exit", "reentry")})
                for net in (-1, 0, 1)]
        total = list(summarize(rows))[-1]
        self.assertEqual((total["opposite"], total["reverse_net"], total["opposite_reverse_net"]), (3, 1, 1))

    def test_archive(self):
        paths = list(archive())
        self.assertEqual(len(paths), 869)
        for name, rows in [('paths', paths), ('summary', list(summarize(paths)))]:
            buf = io.StringIO()
            write(buf, rows)
            self.assertEqual(buf.getvalue(), (HERE / f'{name}.csv').read_text())
