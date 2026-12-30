import os
import subprocess
import unittest
from pathlib import Path

LAB = Path(__file__).resolve().parent


class TestBatch(unittest.TestCase):
    def test_matrix(self):
        def get(name):
            out = subprocess.check_output(
                ["bash", str(LAB / "batch.sh"), name, "config"],
                env={**os.environ, "R37_SHOCK": "1", "R36_WAIT": "4", "R35_CAGE": "1"},
                text=True,
            )
            return dict(line.split("=", 1) for line in out.splitlines())

        b = get("base")
        self.assertEqual(
            [b[k] for k in ("R35_CAGE", "R36_WAIT", "R37_SHOCK")], ["0"] * 3
        )
        cage = get("cage_wide10")
        self.assertEqual(
            cage,
            dict(
                b,
                R31_RETAIL="guard",
                R34_PRICE="1",
                R35_CAGE="1",
                R35_RETAIL="1",
                R35_T="1",
                R35_HOT="1",
                R35_UNIT="10",
                R35_DENSITY="1",
            ),
        )
        wait = dict(cage, R36_WAIT="4")
        combo = dict(wait, R37_INTENT="1", R37_TECH="1")
        for name, control in [
            ("wait_budget", wait),
            ("combo", combo),
            ("style", dict(wait, R37_TECH="1", R37_STYLE="1")),
            ("style_combo", dict(combo, R37_STYLE="1")),
            ("wait_adapt", dict(cage, R36_WAIT="1")),
            ("intent_hold", dict(wait, R37_INTENT="1")),
            ("tech_div", dict(wait, R37_TECH="1")),
            ("t_queue", dict(wait, R36_T="2")),
            ("hot_base", dict(b, R36_HOT="1")),
            ("hot_wait", dict(wait, R36_HOT="1")),
            ("hot_combo", dict(combo, R36_HOT="1")),
            ("cost_wait", dict(wait, R37_SHOCK="1")),
            ("cost_combo", dict(combo, R37_SHOCK="1")),
        ]:
            self.assertEqual(get(name), control, name)

    def test_seeds(self):
        seeds = set(map(int, (LAB / "seeds").read_text().split()))
        self.assertEqual(len(seeds), 7)
        self.assertTrue(seeds.isdisjoint([7, 13, 89, 503, 2001, 2004, 2018]))

    def test_confirm(self):
        from results import sample

        self.assertTrue(set(sample("seeds")).isdisjoint(sample("confirm")))
        self.assertEqual(len(sample("confirm")), 7)
        with self.assertRaises(ValueError):
            sample("accidental")
