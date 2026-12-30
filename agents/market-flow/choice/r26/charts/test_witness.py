import unittest
from witness import verify


def data():
    days = [
        dict(
            day="31",
            code="000812",
            tick=str(t),
            qty="0",
            prev="2306",
            ask="2080" if t == 16 else "",
        )
        for t in range(1, 17)
    ]
    log = [
        "M,7667,512,5443,4318,7201,2306,2306,933,0,0,0",
        "O,31,17,0,N,T,B,1100,512",
        "O,31,18,0,S,T,R,100,512,423,17,18,2079,15772,15775",
        "O,31,23,0,S,T,R,1000,512,7,17,23,2079,15772,15776",
        "O,31,59,0,B,R,R,100,458,2,59,16,2080,15877,15763",
    ]
    return days, log


class Witness(unittest.TestCase):
    def test_uses_previous_tick_and_real_fills(self):
        html = verify(*data())
        for label in ["23.06", "20.80", "20.79", "1,100", "9.33%", "18–23"]:
            self.assertIn(label, html)

    def test_requires_independent_visible_seller(self):
        days, log = data()
        log[-1] = log[-1].replace("458,2", "458,512")
        with self.assertRaises(ValueError):
            verify(days, log)

    def test_fills_need_same_order(self):
        days, log = data()
        log[3] = log[3].replace("15772", "15779")
        with self.assertRaises(ValueError):
            verify(days, log)

    def test_must_be_before_first_trade(self):
        days, log = data()
        days[-1]["qty"] = "10"
        with self.assertRaises(ValueError):
            verify(days, log)

    def test_refuse_price_that_would_not_pause(self):
        days, log = data()
        days[-1]["ask"] = "2305"
        log[-1] = log[-1].replace("2080", "2305")
        with self.assertRaises(ValueError):
            verify(days, log)

    def test_reject_impossible_clock(self):
        days, log = data()
        log[0] = log[0].replace("7201", "7300")
        with self.assertRaises(ValueError):
            verify(days, log)

    def test_reject_price_above_visible_ask(self):
        days, log = data()
        log[2:4] = [x.replace("2079", "2081") for x in log[2:4]]
        with self.assertRaises(ValueError):
            verify(days, log)

    def test_real_rerun_uses_end_of_previous_tick(self):
        from witness import rerun

        days, _ = data()
        days.append(dict(day="31", code="000812", tick="17", qty="0", ask="2075"))
        self.assertEqual(rerun(days), (2306, 2080))

    def test_real_rerun_checks_tick_and_prior_close(self):
        from witness import rerun

        days, _ = data()
        days[5]["prev"] = "2400"
        with self.assertRaises(ValueError):
            rerun(days)
