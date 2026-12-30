"""复核判断、真实在途和下次查看的边界。"""

from unittest import TestCase
from audit import Book, reconsider, revisit, validate
from retail import parse

SAMPLE = "R31,16,23,DipBuyer,3,TryBuy,Pullback,500,3,TryBuy,Pullback,200,200,20002,20003,0,0,0,0,0,0,1,1,20000,1,20003,20001,-154,0.5"


class Tests(TestCase):
    def test_evidence(self):
        for d in (-1, 1):
            self.assertEqual(reconsider(300 * d, 5 * d), ("confirm", 300 * d))
            self.assertEqual(reconsider(300 * d, -5 * d), ("trim", 100 * d))
            self.assertEqual(reconsider(300 * d, -2000 * d), ("veto", 0))
            self.assertEqual(reconsider(100 * d, -5 * d), ("wait", 0))
            self.assertEqual(reconsider(100 * d, None), ("unrated", 100 * d))
            self.assertEqual(reconsider(100 * d, 0), ("neutral", 100 * d))
            self.assertEqual(reconsider(0, -5 * d), ("idle", 0))

    def test_defer_and_quote(self):
        r = parse(SAMPLE)
        log = ("trim", "PersonalAnalysis", 0, -155, 0)
        self.assertEqual(validate(r, log, True, 0), ("trim", "PersonalAnalysis", 0))
        for bad in [
            ("veto", *log[1:]),
            ("trim", "Pullback", *log[2:]),
            ("trim", "PersonalAnalysis", 0, 154, 0),
            ("trim", "PersonalAnalysis", 3, 999, 0),
            (*log[:-1], 100),
        ]:
            with self.assertRaises(ValueError):
                validate(r, bad, True, 0)
        for change in [
            dict(reason="PersonalAnalysis"),
            dict(code=0),
            dict(want=-500),
            dict(want=300),
        ]:
            with self.assertRaises(ValueError):
                validate(r._replace(**change), log, True, 0)
        with self.assertRaises(ValueError):
            validate(r, log, False, 0)

    def test_unchanged_risk(self):
        r = parse(SAMPLE)._replace(
            reason="PositionRisk", motive="PositionRisk", delta=200
        )
        self.assertEqual(validate(r, None, True, 0), ("prior", "PositionRisk", -1))
        with self.assertRaises(ValueError):
            validate(r._replace(want=100), None, True, 0)

    def test_partial(self):
        book = Book()
        book.submit(4, 22, 500, True)
        book.submit(3, 11, 200, False)
        book.fill(4, 300)
        self.assertEqual(book.quantity(22), 200)
        self.assertEqual(book.quantity(11), -200)
        with self.assertRaises(ValueError):
            book.fill(4, 201)
        with self.assertRaises(ValueError):
            book.end(4, 199)
        book.fill(4, 200)
        book.end(3, 200)
        self.assertFalse(book.live)

    def test_again(self):
        r = parse(SAMPLE)
        later = r._replace(tick=20, code=0)
        last = r._replace(tick=21)
        links = revisit([r, later, last])
        self.assertEqual(links[16, 23], (later, last))
        self.assertEqual(links[20, 23], (last, None))
        self.assertEqual(links[21, 23], (None, None))

    def test_old_ticket_after_reconsideration(self):
        from audit import stale

        same = stale("veto", 500, 0, 300, 200, 0)
        self.assertEqual(
            (same["veto_pending"], same["veto_filled"], same["veto_qty"]), (1, 1, 200)
        )
        smaller = stale("trim", -500, -200, -500, 0, 100)
        self.assertTrue(smaller["trim_large"])
        self.assertFalse(smaller["trim_excess"])
        self.assertEqual(
            stale("trim", -500, -200, -500, 0, 300)["trim_excess_qty"], 100
        )
        other = stale("veto", 500, 0, -500, 0, 500)
        self.assertFalse(other["veto_filled"])
        self.assertEqual(other["opposite_pending"], 1)
        self.assertFalse(stale("confirm", 500, 500, 200, 200, 0))

    def test_source(self):
        from causes import source

        self.assertEqual(source(0, 0, 100, 100), "buy")
        self.assertEqual(source(0, 0, -100, 100), "reverse")
        self.assertEqual(source(0, 0, 0, 100), "idle")
        self.assertEqual(source(0, 1, -100, 100), "switch")
        with self.assertRaises(ValueError):
            source(0, 0, 100, -1)
