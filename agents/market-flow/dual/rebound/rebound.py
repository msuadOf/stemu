"""以每个已连续收跌至少五日的观察日为起点，核对后续表现和连续竞价买卖。"""
from collections import Counter, defaultdict, deque
from concurrent.futures import ProcessPoolExecutor
import csv
import gzip
import json
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / 'research'))
from windows import combined, write

SEEDS = {7, 13, 42, 89, 503, 607, 709, *range(1001, 1008)}


def windows(rows):
    streak = 0
    for i, row in enumerate(rows):
        if streak >= 5:
            up = bool(row['qty']) and row['close'] > row['prev']
            ahead = rows[i+1:i+3]
            next_up = hold2 = None
            if up and ahead and ahead[0]['qty']:
                next_up = ahead[0]['close'] > row['close']
                if len(ahead) == 2 and ahead[1]['qty']:
                    hold2 = all(r['close'] > row['prev'] for r in ahead)
            yield dict(date=row['date'], streak=streak, up=up, next_up=next_up, hold2=hold2)
        streak = streak + 1 if row['qty'] and row['close'] < row['prev'] else 0


class Day:
    def __init__(self):
        self.orders = {}
        self.scores = {}
        self.count = Counter()
        self.fills = defaultdict(Counter)
        self.passive = defaultdict(Counter)
        self.resting = {}
        self.unpaired = defaultdict(deque)
        self.tick = 0
        self.qty = 0

    def order(self, o):
        oid, account, side = o['order'], int(o['account']), o['side']
        if oid in self.orders or side not in ('Buy', 'Sell'):
            raise ValueError('委托号重复或方向异常')
        motive = o['motive']
        kind = motive if isinstance(motive, str) else next(iter(motive))
        if kind == 'InstitutionPlan':
            self.scores[account] = motive[kind]['opinion']['signal_score_bp']
        self.orders[oid] = account, side, kind
        if kind == 'InstitutionIntraday':
            self.resting[oid] = int(o['qty'])

    def cancel(self, c):
        oid = c['order']
        if self.orders[oid][2] == 'InstitutionIntraday':
            if self.orders[oid][0] != int(c['account']) or self.resting.pop(oid) != int(c['qty']):
                raise ValueError('做 T 终止数量或归属异常')

    def snapshot(self):
        seen = {}
        for oid in self.resting:
            account, side, _ = self.orders[oid]
            if seen.setdefault(account, side) != side:
                self.count['dual'] += 1
                return

    def passive_fill(self, account, side, qty, price):
        self.passive[account][side] += qty
        # 各账户按提交后真实成交顺序配对。允许先卖出已有底仓，后买回。
        queue = self.unpaired[account]
        while qty and queue and queue[0][0] != side:
            _, first, available = queue[0]
            used = min(qty, available)
            self.count['gross'] += used * (price-first if side == 'Sell' else first-price)
            qty -= used
            if used == available:
                queue.popleft()
            else:
                queue[0][2] -= used
        if qty:
            queue.append([side, price, qty])

    def trade(self, r):
        qty, active = r['qty'], r['side']
        same = r['buyer'] == r['seller']
        if active not in (None, 'Buy', 'Sell') or qty <= 0:
            raise ValueError('成交方向或数量异常')
        if not same and active:
            self.count['external'] += qty
            if active == 'Buy':
                self.count['active_buy'] += qty
        for side, field, owner in [('Buy', 'buy_order', 'buyer'), ('Sell', 'sell_order', 'seller')]:
            account, direction, kind = self.orders[r[field]]
            if account != r[owner] or direction != side:
                raise ValueError('成交归属与原委托不一致')
            if kind == 'InstitutionIntraday':
                oid = r[field]
                if self.resting[oid] < qty:
                    raise ValueError('做 T 成交超出余量')
                self.resting[oid] -= qty
                if not self.resting[oid]:
                    del self.resting[oid]
                if not same and active:
                    self.fills[account][side] += qty
                    if active != side:
                        self.passive_fill(account, side, qty, r['price_cents'])
            if not same and active == side and side == 'Buy':
                self.count[kind] += qty

    def result(self):
        def pairs(data):
            return [min(c['Buy'], c['Sell']) for c in data.values()]
        return dict(external=self.count['external'], active_buy=self.count['active_buy'],
                    plan_buy=self.count['InstitutionPlan'], t_buy=self.count['InstitutionIntraday'],
                    retail_buy=self.count['Retail'], positive=sum(s > 0 for s in self.scores.values()),
                    negative=sum(s < 0 for s in self.scores.values()),
                    t_both=sum(n > 0 for n in pairs(self.fills)), t_matched=sum(pairs(self.fills)),
                    t_passive_matched=sum(pairs(self.passive)), t_dual_minutes=self.count['dual'],
                    passive_gross_cents=self.count['gross'])


def replay(path):
    books = defaultdict(Day)
    with open(path) as f:
        rows = map(json.loads, f)
        start = next(rows)
        seed = start['seed']
        if (start['type'], start['version'], start['ticks_per_minute'], start['days']) != ('start', 1, 1, 25):
            raise ValueError('需要完整 25 日分钟档')
        for r in rows:
            if seed != r['seed']:
                raise ValueError('种子不一致')
            kind = r['type']
            if kind == 'end':
                if next(rows, None) is not None:
                    raise ValueError('结束标志后仍有记录')
                break
            book = books[seed, r['code'], r['date']]
            if r['tick'] != book.tick + 1:
                raise ValueError('缺少分钟或重复')
            if kind == 'tick':
                book.tick += 1
                if r['phase'] == 'Continuous':
                    book.snapshot()
            elif kind == 'order' and r['tick'] <= 252:
                book.order(r['fact']['kind']['Submitted'])
            elif kind == 'trade':
                book.qty += r['qty']
                if r['tick'] <= 252:
                    if (r['phase'] == 'Continuous') != (r['side'] is not None):
                        raise ValueError('成交方向与竞价阶段不匹配')
                    book.trade(r)
            elif kind == 'cancel' and r['tick'] <= 252:
                book.cancel(r['fact']['kind']['Terminated'])
            elif kind not in ('order', 'quote', 'cancel'):
                raise ValueError(kind)
        else:
            raise ValueError('无结束记录')
    if any(b.tick != 255 for b in books.values()):
        raise ValueError('股票日分钟不齐')
    return {k: dict(qty=b.qty, **b.result()) for k, b in books.items()}


def analyze(paths):
    with gzip.open(HERE.parents[1] / 'relist/daily.csv.gz', 'rt') as f:
        daily = [r for r in csv.DictReader(f) if r['variant'] == 'fpositive' and r['group'] != 'multi']
    list(combined(daily))
    groups = defaultdict(list)
    expected = {}
    for r in daily:
        seed, code = int(r['seed']), r['code']
        groups[seed, code].append(dict(date=r['date'], **{k:int(r[k]) for k in ('qty','prev','close')}))
        if seed in SEEDS:
            expected[seed, code, r['date']] = int(r['qty'])
    with ProcessPoolExecutor(max_workers=14) as pool:
        data = list(pool.map(replay, paths))
    books = {k:v for item in data for k, v in item.items()}
    if len(books) != sum(map(len, data)) or {k:v['qty'] for k, v in books.items()} != expected:
        raise ValueError('逐笔股票日或成交股数与日线不符')
    empty = dict.fromkeys(Day().result())
    for (seed, code), rows in sorted(groups.items()):
        for w in windows(sorted(rows, key=lambda r:r['date'])):
            data = books[seed, code, w['date']] if seed in SEEDS else empty
            yield dict(seed=seed, code=code, **w, **{k:data[k] for k in empty})


if __name__ == '__main__':
    write(sys.stdout, list(analyze(sys.argv[1:])))
