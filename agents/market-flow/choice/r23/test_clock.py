"""按一分钟观察的 ActiveTrader 计划检验耐心倍率的分辨率。"""

import unittest

from clock_check import check


class Clock(unittest.TestCase):
    def test_first_minute_cap_and_price_side(self):
        lines = [
            "Y,S,271,0,502,0,ActiveTrader,1,7500,6250,10000",
            "Y,S,271,0,503,0,ActiveTrader,0,2500,6250,7500",
            "Y,S,272,0,503,0,ActiveTrader,2,7502,6250,10001",
            "Y,S,271,0,504,1,ActiveTrader,0,2500,6250,7500",
            "Y,S,271,0,505,0,Growth,0,2500,7750,9000",
        ]
        result = check(lines, [{(271, 0, 502), (271, 0, 503)}])
        self.assertEqual((result["sales"], result["capped"]), (3, 2))
        self.assertEqual((result["pure"], result["all_capped"]), (1, 1))
        self.assertEqual(check(lines, [{(271, 0, 502), (271, 0, 505)}])["pure"], 0)

    def test_missing_and_duplicate_actors_fail(self):
        line = "Y,S,271,0,502,0,ActiveTrader,1,7500,6250,10000"
        for rows in [[], [line, line]]:
            with self.assertRaises(ValueError):
                check(rows, [{(271, 0, 502)}])
