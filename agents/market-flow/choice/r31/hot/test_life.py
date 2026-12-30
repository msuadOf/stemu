"""游资策略观察、逐笔库存及封板边界。"""

from unittest import TestCase
from life import View, signal, inventory, seals, mark, ticket


def view(**kwargs):
    return View(
        5,
        100,
        103,
        104,
        2,
        103,
        104,
        200,
        300,
        104,
        110,
        90,
        110,
        90,
        1.5,
        0.2,
        0,
        500,
        400,
        100,
        100,
        0,
        0,
    )._replace(**kwargs)


class Views(TestCase):
    def test_branches(self):
        for side in ["Momentum", "Reversal"]:
            self.assertEqual(signal(side, view(last=103), 1), "flat")
            self.assertEqual(signal(side, view(n=1), 1), "short")
            self.assertEqual(signal(side, view(vol=0.9), 1), "volume")
        self.assertEqual(signal("Momentum", view(), 1), "follow")
        self.assertEqual(signal("Momentum", view(last=105), 1), "pulse")
        self.assertEqual(signal("Momentum", view(bid=110, ask=0), 1), "queue")
        self.assertEqual(signal("Momentum", view(last=95, vol=0.3), 1), "sell")
        self.assertEqual(signal("Reversal", view(last=95), 1), "dip")
        self.assertEqual(signal("Reversal", view(), 1), "take")
        self.assertEqual(
            signal("Reversal", view(bid=110, ask=0, strength=0.6), 1), "hold"
        )
        self.assertEqual(
            signal("Reversal", view(last=94, bid=0, ask=90, strength=0.65), 1), "lower"
        )
        with self.assertRaises(ValueError):
            signal("Other", view(), 1)

    def test_inventory(self):
        self.assertEqual(inventory(500, 500, 100, 450), (150, 50))
        with self.assertRaises(ValueError):
            inventory(500, 500, 100, 550)
        with self.assertRaises(ValueError):
            inventory(500, 250, -100, 0)
        with self.assertRaises(ValueError):
            inventory(500, 540, 0, 0)

    def test_seal(self):
        self.assertEqual(
            seals([False, True, True, False, True, False]), ([17, 20], [19, 21])
        )
        self.assertEqual(seals([True, False]), ([16], [17]))
        self.assertEqual(seals([False] * 237), ([], []))

    def test_order(self):
        t = ticket(526, 16, 3, "Buy", 300, 110)
        mark(t, 17, "Sell", 100, 110)
        self.assertEqual(t["remaining"], 200)
        self.assertEqual(t["passive"], 100)
        with self.assertRaises(ValueError):
            mark(t, 18, "Sell", 300, 110)
        with self.assertRaises(ValueError):
            mark(t, 19, "Buy", 100, 110)
        with self.assertRaises(ValueError):
            mark(t, 18, "Sell", 100, 111)
        mark(t, 255, "A", 200, 109)
        self.assertEqual(t["reason"], "Filled")
        self.assertEqual(t["auction"], 200)
        with self.assertRaises(ValueError):
            mark(t, 255, "A", 100, 110)


class Parser(TestCase):
    def test_observation(self):
        from life import parse_view

        x = "H31,16,526,3,5,100,103,104,2,103,104,200,300,104,110,90,110,90,1.5,0.2,0,500,400,100,100,0,0"
        self.assertEqual(parse_view(x), ((16, 526, 3), view()))
        for bad in (
            x.replace(",500,", ",400,"),
            x.replace(",100,0,0", ",200,0,0"),
            x.replace(",1.5,", ",nan,"),
        ):
            with self.assertRaises(ValueError):
                parse_view(bad)

    def test_activity(self):
        from life import history

        held, cycles = history(
            100, [(19, 40, 0), (20, 0, 100), (272, 0, 40), (273, 100, 0), (532, 0, 100)]
        )
        self.assertEqual(held, 0)
        self.assertEqual(cycles, [(0, 272), (273, 532)])
        self.assertEqual(history(0, [(17, 200, 0)]), (200, [(17, 0)]))
        for fills in (
            [(18, 100, 0), (19, 0, 100)],
            [(18, 100, 0), (17, 100, 0)],
            [(17, 0, 100)],
        ):
            with self.assertRaises(ValueError):
                history(0, fills)

    def test_end(self):
        from life import terminate

        t = ticket(526, 16, 3, "Buy", 300, 110)
        mark(t, 17, "Sell", 100, 110)
        with self.assertRaises(ValueError):
            terminate(t, 18, 300, "DayEnd")
        terminate(t, 18, 200, "Voluntary")
        self.assertEqual((t["reason"], t["end"]), ("Voluntary", 18))
        with self.assertRaises(ValueError):
            terminate(t, 19, 200, "Voluntary")


class Days(TestCase):
    def test_windows(self):
        from life import strict_day

        self.assertEqual(strict_day(1000, 1030, False), "quiet")
        self.assertEqual(strict_day(1000, 1031, False), "swing")
        self.assertEqual(strict_day(1000, 1030, True), "limit")
        self.assertEqual(strict_day(0, 0, False), "empty")
        with self.assertRaises(ValueError):
            strict_day(1000, 999, False)

    def test_intent(self):
        from life import motive

        self.assertEqual(motive("Reversal", "dip", "Buy", 0), "dip")
        self.assertEqual(motive("Momentum", "sell", "Buy", 0), "rescue")
        self.assertEqual(motive("Momentum", "pulse", "Buy", 1), "pad")
        self.assertEqual(motive("Momentum", "dump", "Sell", 1), "cap")
        with self.assertRaises(ValueError):
            motive("Reversal", "flat", "Buy", 0)
        with self.assertRaises(ValueError):
            motive("Momentum", "follow", "Buy", 1)

    def test_day(self):
        from life import day, absolute

        self.assertEqual(day(absolute(2, 1)), 2)
        self.assertEqual(day(absolute(25, 255)), 25)
        with self.assertRaises(ValueError):
            absolute(25, 256)
