"""验证待成交余量、成交时间和资格口径。"""

import unittest

from audit import Order, study


def sample():
    sale = Order(1, 16, 511, 0, False, 10003, 400)
    sale.fill(16, 100)
    sale.fill(22, 100)
    earlier = Order(2, 17, 511, 0, True, 10000, 100)
    current = Order(3, 22, 511, 0, True, 10001, 100)
    current.fill(22, 100)
    current.initial_taker = True
    return [sale, earlier, current]


ROW = "Q38,22,0,511,Buy,9990,10001,10000,10001,-100,100,5,150,200,100"


class TestStudy(unittest.TestCase):
    def test_current_tick_is_after_decision(self):
        c = study(sample(), [ROW])
        self.assertEqual((c["changed"], c["sent"], c["active"]), (1, 1, 1))

    def test_net_and_queue_age_checked(self):
        for bad in (ROW.replace("-100", "-200"), ROW.replace(",5,", ",6,")):
            with self.assertRaises(ValueError):
                study(sample(), [bad])

    def test_prior_day_fill_does_not_count(self):
        orders = sample()
        orders[1].t += 255
        line = "Q38,277,0,511,Buy,9990,9990,10000,10001,0,100,5,150,200,100"
        self.assertEqual(study(orders, [line])["flat"], 1)

    def test_wrong_side_and_own_only(self):
        own = ROW.replace("9990,10001", "9990,9990").replace("200,100", "100,100")
        self.assertEqual(study(sample(), [own])["own_only"], 1)
        wrong = "Q38,22,0,511,Sell,10009,10009,10000,10003,-100,100,6,150,400,300"
        self.assertEqual(study(sample(), [wrong])["wrong_side"], 1)

    def test_prior_quiet_and_old_limit_concession(self):
        orders = sample()
        for x in orders:
            x.t += 10
            x.fills = [(t + 10, q) for t, q in x.fills]
        c = study(orders, [ROW.replace(",22,", ",32,")], {(31, 0): (15, True)})
        self.assertEqual(
            (c["prior_checked"], c["prior_active"], c["over_one_cent"]), (1, 1, 1)
        )

    def test_opposite_t_ownership(self):
        sale, earlier, _ = sample()
        sale.limit = 10001
        c = study([sale, earlier], [ROW])
        self.assertEqual((c["unsent"], c["own_cross"]), (1, 1))

    def test_incomplete_batch(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from audit import completed

        with TemporaryDirectory() as root:
            stem = Path(root) / "run"
            stem.with_suffix(".csv").write_text("x\n" * 125)
            stem.with_suffix(".log").write_text("W30,[]\n")
            self.assertFalse(completed(stem))
            stem.with_suffix(".csv").write_text("x\n" * 126)
            self.assertTrue(completed(stem))
            stem.with_suffix(".log").write_text("W30,[]\nW30,[")
            self.assertFalse(completed(stem))
