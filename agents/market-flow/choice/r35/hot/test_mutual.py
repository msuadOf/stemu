"""用撤余和拍前扣己深度辨认互相确认，午休及收盘截尾不记成恢复。"""

import unittest

from mutual import mutual, recovery


class Mutual(unittest.TestCase):
    def test_pair(self):
        a = dict(
            owner=1,
            left=300,
            price=50,
            bid=50,
            depth=400,
            sell=1,
            ready=1,
            reason="stay",
        )
        b = dict(
            owner=2,
            left=400,
            price=50,
            bid=50,
            depth=300,
            sell=1,
            ready=1,
            reason="stay",
        )
        self.assertTrue(mutual([a, b]))
        for field, wrong in [
            ("owner", 1),
            ("left", 399),
            ("depth", 301),
            ("ready", 0),
            ("sell", 0),
            ("reason", "cost"),
            ("bid", 49),
        ]:
            self.assertFalse(mutual([a, dict(b, **{field: wrong})]))
        self.assertFalse(mutual([a]))
        self.assertFalse(mutual([a, b, b]))

    def test_recovery(self):
        self.assertEqual(recovery({134: 0, 135: 900, 136: 800}, 134), 1)
        self.assertEqual(recovery({135: 0, 136: 800}, 135), None)
        self.assertEqual(recovery({250: 700}, 250), 0)
        self.assertIsNone(recovery({252: 0, 255: 900}, 252))
        with self.assertRaises(KeyError):
            recovery({250: 0, 252: 500}, 250)


class FirstDifference(unittest.TestCase):
    def test_order_independent(self):
        from mutual import difference

        snapshots = {(16, 530, 2): "x", (16, 526, 2): "y"}
        a = {(16, 526, 2): ["B"], (16, 530, 2): ["S"]}
        b = {(16, 530, 2): ["S"], (16, 526, 2): ["B"]}
        self.assertEqual(difference((a, snapshots), (b, snapshots)), [])
        b[(16, 526, 2)].append("B")
        self.assertEqual(difference((a, snapshots), (b, snapshots)), [(16, 526, 2)])
        with self.assertRaises(ValueError):
            difference((a, snapshots), (b, {**snapshots, (16, 526, 2): "z"}))


class Quiet(unittest.TestCase):
    def test_no_signal_needs_evidence(self):
        from mutual import quiet

        sample = [
            "HP31,1,%d,Momentum,20,0.03,1,2000,0,0,0\n" % i for i in range(526, 532)
        ]
        sample += ["H31,16,%d,0,2,1000,995,970,0,0,0\n" % i for i in range(526, 532)]
        sample += [
            'F31,1,16,{"Submitted":{"motive":{"Hot":{"style":"Momentum"}},"account":"526","code":0,"side":"Buy"}}\n'
        ]
        self.assertEqual(quiet(sample)[0]["orders"], 1)
        self.assertIsNone(quiet(sample + ["H31,17,526,0,2,1000,995,960,0,0,0\n"]))
        with self.assertRaises(ValueError):
            quiet(sample + ["A33,16,526,0\n"])
        with self.assertRaises(ValueError):
            quiet(sample[:-1])
