"""按账户和证券重放日内做 T 的实际成交，逐个交易日重置相对底仓。"""
from collections import Counter, defaultdict, deque
from concurrent.futures import ProcessPoolExecutor
import csv
import gzip
import io
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'dual' / 'pairs'))
from pairs import Fees


class Ledger:
    def __init__(self):
        self.lots = deque()
        self.net = self.basis = self.cash = self.gross = self.fees = 0
        self.early_net = self.early_pnl = self.early_fees = self.early_external = 0
        self.external = self.self_leg_qty = self.self_fee_delta = self.capital = 0
        self.orders = Counter()

    def execute(self, qty, price, fees, same):
        self.fees += fees
        if same:
            self.self_leg_qty += abs(qty)
            self.self_fee_delta += fees
            return
        self.external += abs(qty)
        self.cash -= qty * price
        self.net += qty
        # 用有符号数量表示相对开盘底仓的增减，卖出先发生时为负。
        while qty and self.lots and self.lots[0][0] * qty < 0:
            prior, entry = self.lots.popleft()
            matched = min(abs(prior), abs(qty)) * (1 if prior > 0 else -1)
            self.gross += matched * (price - entry)
            self.basis -= matched * entry
            qty += matched
            if prior != matched:
                self.lots.appendleft((prior - matched, entry))
        if qty:
            self.lots.append((qty, price))
            self.basis += qty * price

    def snapshot(self, mark):
        self.early_net = self.net
        self.early_fees = self.fees
        self.early_external = self.external
        self.early_pnl = self.cash + self.net * mark - self.fees

    def record(self, close):
        open_pnl = self.net * close - self.basis
        if self.gross + open_pnl != self.cash + self.net * close:
            raise ValueError('成交款与逐笔配对不守恒')
        return dict(early_net=self.early_net, early_pnl=self.early_pnl, early_fees=self.early_fees,
                    early_external=self.early_external,
                    first_buy=self.orders['first','Buy'], first_sell=self.orders['first','Sell'],
                    next_buy=self.orders['next','Buy'], next_sell=self.orders['next','Sell'],
                    gross=self.gross, open_pnl=open_pnl, net=self.net, fees=self.fees,
                    pnl=self.gross+open_pnl-self.fees, positive_cost_minutes=self.capital,
                    external=self.external, self_leg_qty=self.self_leg_qty, self_fee_delta=self.self_fee_delta)


class Day:
    def __init__(self):
        self.tick = 16
        self.accounts = defaultdict(Ledger)
        self.orders = {}
        self.seen = set()
        self.close = None

    def event(self, row):
        t = self.tick
        if (t != row['tick'] or t > 255
                or row['phase'] != ('Continuous' if t <= 252 else 'ClosingAuction')):
            raise ValueError('交易拍缺失、重复或阶段错误')
        event = row['type']
        if event == 'order':
            o = row['fact']['kind']['Submitted']
            oid = o['order']
            if oid in self.seen:
                raise ValueError('重复委托')
            self.seen.add(oid)
            if o['motive'] != 'InstitutionIntraday':
                return
            owner, side, qty = int(o['account']), o['side'], int(o['qty'])
            if t > 252 or side not in ('Buy','Sell') or qty <= 0:
                raise ValueError('日内做 T 委托异常')
            self.orders[oid] = owner, Fees(side), qty
            ledger = self.accounts[owner]
            if t <= 135:
                ledger.orders['first' if t <= 75 else 'next', side] += qty
        elif event == 'trade':
            qty, price = row['qty'], row['price_cents']
            for side, oid, owner in [('Buy',row['buy_order'],row['buyer']),
                                     ('Sell',row['sell_order'],row['seller'])]:
                if oid not in self.orders:
                    continue
                identity, fees, remaining = self.orders[oid]
                if owner != identity or side != fees.side or not 0 < qty <= remaining:
                    raise ValueError('成交归属或余量不符')
                paid = fees.paid
                fees.execute(qty * price)
                self.accounts[owner].execute(qty if side == 'Buy' else -qty,
                                             price, fees.paid-paid, row['buyer'] == row['seller'])
                if remaining == qty:
                    del self.orders[oid]
                else:
                    self.orders[oid] = owner, fees, remaining-qty
        elif event == 'cancel':
            c = row['fact']['kind']['Terminated']
            if c['order'] in self.orders:
                owner, _, remaining = self.orders.pop(c['order'])
                if owner != int(c['account']) or remaining != int(c['qty']):
                    raise ValueError('终止归属或余量不符')
        elif event == 'tick':
            if t <= 252:
                for ledger in self.accounts.values():
                    ledger.capital += max(0, ledger.basis)
                    if t == 75:
                        ledger.snapshot(row['last_cents'])
            if t == 255:
                self.close = row['bar']['close']
            self.tick += 1
        elif event != 'quote':
            raise ValueError(event)


def analyze(rows):
    rows = iter(rows)
    h = next(rows)
    if (h['type'] != 'start' or h['version'] != 1 or h['ticks_per_minute'] != 1
            or not h['codes'] or h['days'] <= 0):
        raise ValueError('要求完整分钟档')
    books = defaultdict(Day)
    for row in rows:
        if row['seed'] != h['seed']:
            raise ValueError('种子不一致')
        if row['type'] == 'end':
            if next(rows, None) is not None:
                raise ValueError('结束后仍有事件')
            break
        if row['tick'] >= 16:
            books[row['date'], row['code']].event(row)
    else:
        raise ValueError('缺少结束记录')
    days = {d for d, c in books}
    if (len(days) != h['days'] or set(books) != {(d,c) for d in days for c in h['codes']}
            or any(book.tick != 256 for book in books.values())):
        raise ValueError('股票日不完整')
    return [dict(seed=h['seed'], date=d, code=c, account=a, **ledger.record(book.close))
            for (d,c), book in sorted(books.items()) for a, ledger in sorted(book.accounts.items())]


def summary(rows):
    totals = defaultdict(Counter)
    for row in rows:
        r = {k:int(v) for k,v in row.items() if k not in ('seed','date','code','account')}
        group = 'no_external' if not r['early_external'] else (
            'loss' if r['early_pnl'] < 0 else 'gain' if r['early_pnl'] > 0 else 'flat')
        inventory = 'long' if r['early_net'] > 0 else 'reduced' if r['early_net'] < 0 else 'even'
        for key in (('all','all'),(group,'all'),(group,inventory)):
            totals[key].update(r)
            totals[key].update(n=1, negative_mark=int(r['open_pnl'] < 0),
                               mark_losses=min(0,r['open_pnl']), losing=int(r['pnl'] < 0),
                               next_any=int(r['next_buy'] + r['next_sell'] > 0))
    return [dict(result=g, inventory=i, **v) for (g,i),v in sorted(totals.items())]


def replay(path):
    with open(path) as f:
        return analyze(map(json.loads, f))


def write(out, rows):
    writer = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator='\n')
    writer.writeheader()
    writer.writerows(rows)


if __name__ == '__main__':
    root = Path(sys.argv[1])
    with ProcessPoolExecutor(max_workers=14) as pool:
        groups = list(pool.map(replay, sys.argv[2:]))
    if not groups or any(not g for g in groups) or len({g[0]['seed'] for g in groups}) != len(groups):
        raise ValueError('未见日内委托或种子重复')
    rows = [r for g in sorted(groups,key=lambda g:g[0]['seed']) for r in g]
    with gzip.GzipFile(root/'accounts.csv.gz', 'wb', mtime=0) as stream:
        with io.TextIOWrapper(stream, encoding='utf-8', newline='') as f:
            write(f,rows)
    with open(root/'summary.csv','w',newline='') as f:
        write(f,summary(rows))
