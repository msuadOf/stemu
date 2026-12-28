"""对齐每股首个交易日的 237 个连续竞价分钟。"""
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import csv
import json
import sys

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parents[1] / 'seconds'), str(HERE.parents[1] / 'research')]
from seconds import Day, require
from windows import write, CODES, parse, metrics

PRIMARY = [7, 13, 42, 89, 503, 607, 709]
SEEDS = PRIMARY + list(range(1001, 1008))


class Minutes:
    def __init__(self, rate):
        self.rate = rate
        self.n = self.active = self.silent_two = self.run = self.longest = 0
        self.any_fill, self.both = False, True

    def observe(self, traded, both):
        self.n += 1
        self.any_fill |= traded
        self.both &= both
        if self.n % self.rate == 0:
            self.active += self.any_fill
            self.silent_two += self.both and not self.any_fill
            self.run = 0 if self.any_fill else self.run + 1
            self.longest = max(self.longest, self.run)
            self.any_fill, self.both = False, True

    def finish(self, expected):
        require(self.n == expected * self.rate, '分钟数不完整')
        return dict(active=self.active, silent_two=self.silent_two, longest=self.longest)


class Sample(Day):
    def __init__(self, row, rate):
        super().__init__(row, rate, None)
        self.clock = Minutes(rate)

    def continuous(self, bids, asks, upper):
        self.clock.observe(bool(self.trades), bool(bids and asks))
        super().continuous(bids, asks, upper)

    def report(self):
        return dict(**self.key, rate=self.rate, **self.clock.finish(237),
                    **{k:self.s[k] for k in ('buy_trades','sell_trades','buy_qty','sell_qty',
                                              'order_facts','cancel_facts','volume')})


def replay(job):
    seed, rate, path = job
    with path.open() as f:
        rows = map(json.loads, f)
        h = next(rows)
        require(h['type'] == 'start' and h['seed'] == seed and h['version'] == 1
                and h['ticks_per_minute'] == rate and sorted(h['codes']) == sorted(CODES),
                '日志头与样本不符')
        books, results = {}, []
        for r in rows:
            require(r['seed'] == seed and r['date'] == '2030-01-02' and r['code'] in CODES,
                    '首日股票或种子错位')
            if r['code'] not in books:
                books[r['code']] = Sample(r, rate)
            result = books[r['code']].consume(r)
            if result is not None:
                results.append(result)
            if len(results) == len(CODES):
                if rate == 60:
                    require(next(rows)['type'] == 'end' and next(rows, None) is None, '秒档结尾异常')
                return results
        raise ValueError('首日数据不全')


def aggregate(rows):
    keys = {(int(r['seed']), r['code'], int(r['rate'])) for r in rows}
    require(len(keys) == len(rows) and keys == {(s,c,t) for s in SEEDS for c in CODES for t in (1,60)},
            '分钟与秒档配对失败')
    out = []
    for rate in (1,60):
        for code in ['all', *CODES]:
            sample = [r for r in rows if int(r['rate']) == rate and code in ('all',r['code'])]
            out.append(dict(rate=rate, code=code, n=len(sample),
                longest=max(int(r['longest']) for r in sample),
                **{k:sum(int(r[k]) for r in sample) for k in sample[0]
                   if k not in ('seed','date','rate','code','longest')}))
    return out


def large(rows):
    days = {r['date'] for r in rows}
    require(len(days) == 3 and len(rows) == 210 and
            {(r['seed'],r['date'],r['code']) for r in rows} == {(s,d,c) for s in SEEDS for d in days for c in CODES},
            '大盘样本缺失或重复')
    return [dict(code=c, **metrics([r for r in rows if c in ('all',r['code'])])) for c in ['all', *CODES]]


if __name__ == '__main__':
    root, out = map(Path, sys.argv[1:])
    jobs, market = [], []
    for seed in SEEDS:
        group = 'trace' if seed in PRIMARY else 'rqverify'
        jobs.extend([(seed, 1, root / f'rqfull-{group}/{seed}.jsonl'),
                     (seed, 60, out / f'seconds/{seed}.jsonl')])
        with (out / f'multi/{seed}.csv').open() as f:
            market.extend(map(parse, csv.DictReader(f)))
    with ProcessPoolExecutor(max_workers=14) as pool:
        days = [r for sample in pool.map(replay,jobs) for r in sample]
    for name, data in [('clock', aggregate(days)), ('large', large(market)),
                       ('first',days), ('multi',market)]:
        with (HERE / f'{name}.csv').open('w') as f:
            write(f,data)
