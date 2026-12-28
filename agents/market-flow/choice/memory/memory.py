"""重放两类策略相对首日开盘底仓的增量损益，成交日在归档分账中核对。"""
from collections import defaultdict
import csv
from dataclasses import dataclass
import gzip
from pathlib import Path

HERE = Path(__file__).resolve().parent
SOURCE = HERE.parents[1] / 'loss'
SEEDS = {7, 13, 42, 89, 503, 607, 709}


@dataclass
class Leg:
    net: int = 0
    pnl: int = 0
    day_sum: int = 0
    external: int = 0
    entry: int = 0
    add: int = 0
    reduce: int = 0
    exit: int = 0
    long_days: int = 0
    last: int | None = None

    @property
    def reentry(self):
        return max(0, self.entry - 1)

    def step(self, close, delta, pnl, external):
        if close <= 0 or abs(delta) > external or (external - delta) % 2:
            raise ValueError('价格或外部成交数量异常')
        after = self.net + delta
        self.entry += self.net <= 0 < after
        self.add += 0 < self.net < after
        self.reduce += 0 < after < self.net
        self.exit += after <= 0 < self.net
        self.long_days += after > 0
        self.external += external
        self.day_sum += pnl
        if self.last is not None:
            self.pnl += self.net * (close - self.last)
        self.pnl += pnl
        self.net = after
        self.last = close


def reconcile(row):
    for key in ('net', 'external', 'pnl'):
        if int(row['t_'+key]) + int(row['p_'+key]) != int(row[key]):
            raise ValueError(f'分账不符：{key}')


def archive():
    closes = defaultdict(dict)
    with gzip.open(SOURCE / 'daily.csv.gz', 'rt') as f:
        for r in csv.DictReader(f):
            seed = int(r['seed'])
            if r['variant'] != 'rqfull' or seed not in SEEDS:
                continue
            days = closes[seed, r['code']]
            if r['date'] in days:
                raise ValueError('重复日线')
            days[r['date']] = int(r['close'])
    if (len(closes) != 35 or len(set(code for seed, code in closes)) != 5
            or len(set(d for days in closes.values() for d in days)) != 25
            or any(len(days) != 25 for days in closes.values())):
        raise ValueError('七种子日线不完整')
    paths = defaultdict(dict)
    with gzip.open(SOURCE / 'ledger/rqfull/accounts.csv.gz', 'rt') as f:
        for r in csv.DictReader(f):
            reconcile(r)
            seed, code = int(r['seed']), r['code']
            history = paths[seed, code, int(r['account'])]
            if r['date'] in history or r['date'] not in closes[seed, code]:
                raise ValueError('重复或越界的账户证券日')
            history[r['date']] = r
    for (seed, code, account), history in sorted(paths.items()):
        legs = {'t_': Leg(), 'p_': Leg()}
        cash = 0
        for day, close in sorted(closes[seed, code].items()):
            # 逐笔重放仅为当日有两类委托之一的账户建行。无行日仍要重估隔夜存量。
            if day in history:
                r = history[day]
                cash += int(r['pnl']) - close * int(r['net'])
                for k, leg in legs.items():
                    leg.step(close, int(r[k+'net']), int(r[k+'pnl']), int(r[k+'external']))
            else:
                for leg in legs.values():
                    leg.step(close, 0, 0, 0)
            if sum(leg.pnl - leg.net * close for leg in legs.values()) != cash:
                raise ValueError('合账现金流与分账盯市不符')
        result = dict(seed=seed, code=code, account=account)
        for k, leg in legs.items():
            for key in ('external', 'net', 'day_sum', 'pnl', 'entry', 'add', 'reduce',
                        'exit', 'reentry', 'long_days'):
                result[k+key] = getattr(leg, key)
        yield result


def summarize(paths):
    for seed in [*sorted(SEEDS), 'all']:
        part = [r for r in paths if seed == 'all' or r['seed'] == seed]
        both = [r for r in part if r['t_external'] and r['p_external']]
        row = dict(seed=seed, paths=len(part), both=len(both),
                   reverse_net=sum(r["t_net"] * r["p_net"] < 0 for r in both),
                   opposite_reverse_net=sum(r["t_net"] * r["p_net"] < 0 and r["t_pnl"] * r["p_pnl"] < 0
                                            for r in both),
                   opposite=sum(r['t_pnl'] * r['p_pnl'] < 0 for r in both),
                   t_win_p_loss=sum(r['t_pnl'] > 0 > r['p_pnl'] for r in both),
                   t_loss_p_win=sum(r['t_pnl'] < 0 < r['p_pnl'] for r in both))
        for k in ('t_', 'p_'):
            active = [r for r in part if r[k+'external']]
            row[k+'active'] = len(active)
            row[k+'flip'] = sum(r[k+'day_sum'] * r[k+'pnl'] < 0 for r in active)
            for field in ('entry', 'add', 'reduce', 'exit', 'reentry'):
                row[k+field] = sum(r[k+field] > 0 for r in active)
        yield row


def write(out, rows):
    writer = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator='\n')
    writer.writeheader()
    writer.writerows(rows)


if __name__ == '__main__':
    paths = list(archive())
    for name, rows in [('paths', paths), ('summary', list(summarize(paths)))]:
        with (HERE / f'{name}.csv').open('w', newline='') as out:
            write(out, rows)
