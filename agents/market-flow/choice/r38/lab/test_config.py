import os
import subprocess
import unittest
from pathlib import Path


class Matrix(unittest.TestCase):
    def test_arms(self):
        def get(name):
            text = subprocess.check_output(
                [
                    "bash",
                    "-euc",
                    'source "$1" "$2";env|grep -E "^R(29|3[0-8])_"',
                    "_",
                    str(Path(__file__).with_name("config.sh")),
                    name,
                ],
                text=True,
                env={
                    **os.environ,
                    "R38_RETAIL": "20000",
                    "R38_GUARD": "1",
                    "R38_QUEUE": "1",
                    "R38_AUCTION": "1",
                    "R37_SHOCK": "1",
                },
            )
            return dict(line.split("=", 1) for line in text.splitlines())

        combo = get("combo")
        self.assertEqual(
            [
                combo[k]
                for k in "R37_INTENT R37_TECH R37_SHOCK R36_WAIT R35_CAGE R38_RETAIL R38_FLOAT R38_GUARD R38_QUEUE R38_AUCTION".split()
            ],
            ["1", "1", "0", "4", "1", "500", "small", "0", "0", "0"],
        )
        wait = dict(combo, R37_INTENT="0", R37_TECH="0")
        both = dict(combo, R38_GUARD="1", R38_QUEUE="1")
        for k, v in [
            ("guard_only", dict(combo, R38_GUARD="1")),
            ("queue_only", dict(combo, R38_QUEUE="1")),
            ("t_cost_guard", both),
            ("cost_combo", dict(combo, R37_SHOCK="1")),
            ("both_cost", dict(both, R37_SHOCK="1")),
            ("auction_reason", dict(combo, R38_AUCTION="1")),
            ("combined", dict(both, R38_AUCTION="1")),
            ("wait_budget", wait),
            ("auction_wait", dict(wait, R38_AUCTION="1")),
            ("t_wait", dict(wait, R38_GUARD="1", R38_QUEUE="1")),
        ]:
            self.assertEqual(get(k), v, k)
