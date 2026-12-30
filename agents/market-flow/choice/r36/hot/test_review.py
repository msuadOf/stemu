"""复查承接等待门槛和实际成交，专门覆盖重复申报及同价相互撤空。"""

from unittest import TestCase

from review import required, continuity, Fill, mutual, prefix


class Review(TestCase):
    def test_volume(self):
        self.assertEqual(required(3, 1000, 0, 0, 0), 3)
        self.assertEqual(required(3, 1000, 0, 0, 5000), 4)
        self.assertEqual(required(3, 1000, 1000, 0, 5000), 6)
        self.assertEqual(required(3, 1000, 1000, 400, 5000), 5)
        with self.assertRaises(ValueError):
            required(3, 1000, 0, 100, 0)

    def test_history(self):
        self.assertEqual(continuity([(100, 1200), (100, 3000)], 4000), (2, 1200))
        self.assertEqual(continuity([(99, 1200), (100, 3000)], 4000), (1, 3000))
        self.assertEqual(continuity([(100, 1200), (100, 800)], 4000), (0, 0))
        self.assertEqual(continuity([(100, 1200), (0, 0)], 4000), (0, 0))

    def test_partial(self):
        f = Fill()
        f.add(22, 2, 526, 2, 1000)
        f.execute(22, 400)
        self.assertEqual(f.total(2, 526, 2), (1000, 400))
        self.assertEqual(f.total(3, 526, 2), (0, 0))
        self.assertEqual(f.total(2, 528, 2), (0, 0))
        f.add(23, 2, 526, 2, 500)
        self.assertEqual(f.total(2, 526, 2), (1500, 400))
        with self.assertRaises(ValueError):
            f.execute(22, 700)

    def test_matched(self):
        a = dict(
            owner=526,
            sell=True,
            ready=True,
            reason="stay",
            bid=111,
            price=111,
            left=1200,
            depth=2300,
        )
        b = dict(a, owner=528, left=2300, depth=1200)
        self.assertTrue(mutual([a, b]))
        self.assertFalse(mutual([a, dict(b, depth=1400)]))
        self.assertFalse(mutual([a, dict(b, ready=False)]))

    def test_first_split(self):
        first = ["F31,1,11,A", "F31,1,14,B"]
        new = ["F31,1,11,A", "F31,1,15,C"]
        self.assertEqual(prefix(first, new, [14]), (1, 14))
        self.assertEqual(prefix(first, first, []), (2, 0))
        with self.assertRaises(ValueError):
            prefix(first, new, [])
        with self.assertRaises(ValueError):
            prefix(first, new, [16])

    def test_distinguish_feedback(self):
        from review import changes

        # 旧确认不足、仅外量已足以延迟、只有结合个人记忆才延迟、达到新阈值。
        self.assertEqual(changes(2, 3, 1000, 1000, 0, 5000), "waiting")
        self.assertEqual(changes(3, 3, 1000, 1000, 0, 5000), "volume")
        self.assertEqual(changes(4, 3, 1000, 1000, 0, 5000), "memory")
        self.assertEqual(changes(6, 3, 1000, 1000, 0, 5000), "ready")

    def test_compare_prior(self):
        from review import reference

        row = dict(
            version="base",
            arm=16,
            seed=13,
            orders=230,
            rescue=31,
            filled=16,
            multi=4,
            triple=0,
            mutual=4,
            turns=11,
            turns10=23,
            review=57,
            confirmed=11,
        )
        reference([row])
        with self.assertRaises(ValueError):
            reference([dict(row, mutual=0)])

    def test_review_from_receipts(self):
        from review import study
        from pathlib import Path
        import tempfile
        import json

        def sent(k, o):
            return "F31,1,16," + json.dumps(
                {
                    "Submitted": {
                        "code": 2,
                        "order": k,
                        "account": str(o),
                        "side": "Buy",
                        "qty": "1000",
                        "motive": {"Hot": {"style": "Momentum"}} if o == 526 else None,
                    }
                }
            )

        def expire(k):
            return "F31,1,255," + json.dumps(
                {"Terminated": {"order": k, "reason": "DayEnd", "qty": "1000"}}
            )

        # 本人和其他人各在同一分价挂一千股，卖出需要的观测次数从三次增至五次。
        lines = [
            "HP31,16,526,Momentum,20,0.03,1,4000,0,0,1",
            "H31,16,526,2,2,110,100,100,0,100,101",
            "A33,16,526,2",
            "HO31,16,526,2,Buy,100,1000",
            "K31,10,100,90,110",
            "K31,11,100,90,110",
            sent(10, 526),
            sent(11, 101),
            "Y33,17,526,2,10,16,100,1000,100,stay,1",
            "Y34,17,526,2,10,1000,32,1,1,5,1,0",
            "Y36,17,526,2,10,1000,0,0,1000,3,5",
            expire(10),
            expire(11),
        ]
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sample.log"
            path.write_text("\n".join(lines) + "\n")
            stats, rows, *_ = study(path, "hot_base", 16, 13, True)
            self.assertEqual(stats["review"], 1)
            self.assertEqual((rows[0]["stable"], rows[0]["stage"]), (1000, "waiting"))
            path.write_text(path.read_text().replace(",1000,3,5", ",900,3,5"))
            with self.assertRaises(ValueError):
                study(path, "hot_base", 16, 13, True)
