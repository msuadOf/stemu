"""复核前拍只有买方时，机构做 T 真实主动卖单的余量去向。"""
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'loss' / 'ledger'))
from split import Day, SEEDS


class Book(Day):
    def __init__(self):
        super().__init__()
        self.previous = None
        self.sales = {}

    def submit(self, order):
        super().submit(order)
        prior = self.previous
        if (16 <= self.tick <= 252 and order['motive'] == 'InstitutionIntraday'
                and order['side'] == 'Sell' and prior and not prior['asks'] and prior['bids']):
            bid, depth = prior['bids'][0]
            self.sales[order['order']] = dict(tick=self.tick, seller=int(order['account']),
                bid=bid, depth=depth, upper_bid=bid == prior['upper'], qty=int(order['qty']),
                hit=0, later=0, cancelled=0, reason='')

    def fill(self, row):
        super().fill(row)
        if row['sell_order'] in self.sales:
            sale = self.sales[row['sell_order']]
            if row['buyer'] == row['seller']:
                raise ValueError('发现本人对敲，不能计入外部成交')
            if row['side'] == 'Sell':
                if row['tick'] != sale['tick']:
                    raise ValueError('主动成交与委托不在同拍')
                if sale['hit'] == 0:
                    before = row['before']
                    sale['arrival_bid'] = int(before['bid_cents'])
                    sale['arrival_book_depth'] = int(before['bid_depth'])
                    if sale['arrival_bid'] != row['price_cents'] or sale['arrival_book_depth'] < row['qty']:
                        raise ValueError('首笔主动成交与到簿前买价或买侧总量不符')
                sale['hit'] += row['qty']
            else:
                sale['later'] += row['qty']

    def event(self, row):
        super().event(row)
        if row['type'] == 'tick':
            self.previous = row
        elif row['type'] == 'cancel':
            c = row['fact']['kind']['Terminated']
            if c['order'] in self.sales:
                self.sales[c['order']].update(cancelled=int(c['qty']), reason=c['reason'])

    def records(self, seed, date, code):
        for oid, r in self.sales.items():
            if r['hit']:
                if r['hit'] + r['later'] + r['cancelled'] != r['qty']:
                    raise ValueError('主动卖单余量未结清')
                yield dict(seed=seed, date=date, code=code, order=oid, **r)


def replay(path):
    books = defaultdict(Book)
    with path.open() as f:
        records = map(json.loads, f)
        h = next(records)
        if (h['type'] != 'start' or h['version'] != 1 or h['ticks_per_minute'] != 1
                or h['days'] != 25 or len(set(h['codes'])) != 5):
            raise ValueError('需要五股 25 日分钟日志')
        for row in records:
            if row['seed'] != h['seed']:
                raise ValueError('种子不符')
            if row['type'] == 'end':
                if next(records, None) is not None:
                    raise ValueError('结束后存在事件')
                break
            books[row['date'], row['code']].event(row)
        else:
            raise ValueError('未正常结束')
    dates = {d for d, c in books}
    if (len(dates) != 25 or set(books) != {(d, c) for d in dates for c in h['codes']}
            or any(b.tick != 256 for b in books.values())):
        raise ValueError('股票日或交易拍不完整')
    return h['seed'], [r for (d,c), b in sorted(books.items()) for r in b.records(h['seed'], d, c)]


def summarize(rows):
    for r in rows:
        if int(r['qty']) != sum(int(r[k]) for k in ('hit', 'later', 'cancelled')):
            raise ValueError('主动卖单分项不守恒')
    excess = [r for r in rows if int(r['qty']) > int(r['depth'])]
    groups = [('all', rows), ('excess', excess),
              ('excess_upper', [r for r in excess if r['upper_bid'] == 'True']),
              ('excess_other', [r for r in excess if r['upper_bid'] == 'False'])]
    return [dict(group=name, n=len(sample),
                 first_tick=sum(int(r['tick']) == 16 for r in sample),
                 book_covers=sum(int(r['arrival_book_depth']) >= int(r['qty']) for r in sample),
                 now=sum(int(r['hit']) == int(r['qty']) for r in sample),
                 eventually=sum(int(r['cancelled']) == 0 for r in sample),
                 **{k:sum(int(r[k]) for r in sample) for k in ('qty','hit','later','cancelled')})
            for name, sample in groups]


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == 'summary':
        with Path(sys.argv[2]).open() as f:
            result = summarize(list(csv.DictReader(f)))
        writer = csv.DictWriter(sys.stdout, fieldnames=list(result[0]), lineterminator='\n')
        writer.writeheader()
        writer.writerows(result)
        sys.exit(0)
    with ProcessPoolExecutor(max_workers=7) as pool:
        results = list(pool.map(replay, Path(sys.argv[1]).glob('*.jsonl')))
    if len(results) != 7 or {seed for seed, _ in results} != SEEDS:
        raise ValueError('需要七个对照种子')
    rows = [r for seed, sample in sorted(results) for r in sample]
    fields = 'seed date code order tick seller bid depth upper_bid arrival_bid arrival_book_depth qty hit later cancelled reason'.split()
    writer = csv.DictWriter(sys.stdout, fieldnames=fields, lineterminator='\n')
    writer.writeheader()
    writer.writerows(rows)
