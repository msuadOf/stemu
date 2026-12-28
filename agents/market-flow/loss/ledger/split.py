"""按实际委托动机分开重放机构计划和做 T，按账户证券日对账。"""
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import gzip
import io
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'coord' / 'memory'))
from ledger import Fees, Ledger, write

KEYS = ('early_net', 'early_pnl', 'early_fees', 'early_external', 'first_buy', 'first_sell',
        'next_buy', 'next_sell', 'net', 'fees', 'pnl', 'external', 'self_leg_qty')
SEEDS = {7, 13, 42, 89, 503, 607, 709}


class Day:
    def __init__(self):
        self.tick = 1
        self.orders = {}
        self.accounts = defaultdict(lambda: {'t': Ledger(), 'p': Ledger(), 'total': Ledger()})
        self.close = None

    def submit(self, o):
        oid, owner, qty, side = o['order'], int(o['account']), int(o['qty']), o['side']
        m = o['motive']
        role = ('t' if m == 'InstitutionIntraday' else
                'p' if isinstance(m, dict) and 'InstitutionPlan' in m else None)
        if oid in self.orders or qty <= 0 or side not in ('Buy', 'Sell'):
            raise ValueError('重复委托或方向、数量异常')
        self.orders[oid] = owner, Fees(side), qty, role
        if role:
            account = self.accounts[owner]
            if 16 <= self.tick <= 135:
                for leg in (role, 'total'):
                    account[leg].orders['first' if self.tick <= 75 else 'next', side] += qty

    def fill(self, r):
        qty, price = r['qty'], r['price_cents']
        for side, oid, owner in [('Buy', r['buy_order'], r['buyer']),
                                 ('Sell', r['sell_order'], r['seller'])]:
            if oid not in self.orders:
                raise ValueError('成交没有对应委托')
            account, fees, remaining, role = self.orders[oid]
            if owner != account or side != fees.side or not 0 < qty <= remaining or price <= 0:
                raise ValueError('成交身份、方向、价格或数量不符')
            self.orders[oid] = owner, fees, remaining - qty, role
            if role:
                paid = fees.paid
                fees.execute(qty * price)
                for leg in (role, 'total'):
                    self.accounts[owner][leg].execute(qty if side == 'Buy' else -qty,
                        price, fees.paid-paid, r['buyer'] == r['seller'])

    def event(self, row):
        t = self.tick
        phase = ('CallAuction' if t <= 10 else 'PreOpen' if t <= 15 else
                 'Continuous' if t <= 252 else 'ClosingAuction')
        if t != row['tick'] or t > 255 or row['phase'] != phase:
            raise ValueError('交易拍或阶段错误')
        event = row['type']
        if event == 'order':
            self.submit(row['fact']['kind']['Submitted'])
        elif event == 'trade':
            self.fill(row)
        elif event == 'cancel':
            c = row['fact']['kind']['Terminated']
            oid = c['order']
            owner, fees, remaining, role = self.orders[oid]
            if owner != int(c['account']) or remaining != int(c['qty']) or remaining <= 0:
                raise ValueError('终止归属或余量不符')
            self.orders[oid] = owner, fees, 0, role
        elif event == 'tick':
            if t == 75:
                for account in self.accounts.values():
                    for leg in account.values():
                        leg.snapshot(row['last_cents'])
            if t == 255:
                self.close = row['bar']['close']
            self.tick += 1
        elif event != 'quote':
            raise ValueError(event)

    def records(self, seed, date, code):
        for owner, account in sorted(self.accounts.items()):
            values = {leg: book.record(self.close) for leg, book in account.items()}
            row = dict(seed=seed, date=date, code=code, account=owner)
            for k in KEYS:
                if values['t'][k] + values['p'][k] != values['total'][k]:
                    raise ValueError(f'{row} 分账不符 {k}')
                row['t_'+k], row['p_'+k], row[k] = values['t'][k], values['p'][k], values['total'][k]
            yield row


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
        books[row['date'], row['code']].event(row)
    else:
        raise ValueError('缺少结束记录')
    days = {d for d, c in books}
    if (len(days) != h['days'] or set(books) != {(d,c) for d in days for c in h['codes']}
            or any(book.tick != 256 for book in books.values())):
        raise ValueError('股票日不完整')
    return [r for (d,c), book in sorted(books.items()) for r in book.records(h['seed'], d, c)]


def summary(rows):
    totals = defaultdict(Counter)
    for row in rows:
        r = {k:int(v) for k,v in row.items() if k not in ('seed','date','code','account')}
        stats = dict(n=1)
        for period in ('early_', ''):
            both = all(r[role+period+'external'] > 0 for role in ('t_', 'p_'))
            stats[period+'both'] = int(both)
            stats[period+'opposite'] = int(both and r['t_'+period+'pnl'] * r['p_'+period+'pnl'] < 0)
        for k in ('t_next_buy', 't_next_sell', 'p_next_buy', 'p_next_sell'):
            stats[k+'_accounts'] = int(r[k] > 0)
        stats['stopped_buying_selling'] = int(r['t_first_buy'] > 0 and not r['next_buy'] and r['next_sell'] > 0)
        stats['t_lost'] = int(r['t_pnl'] < 0)
        groups = ['all']
        if r['t_early_net'] > 0:
            groups.append('loss_long' if r['t_early_pnl'] < 0 else 'gain_long' if r['t_early_pnl'] > 0 else 'flat_long')
        for group in groups:
            totals[group].update(stats)
            totals[group].update(r)
    return [dict(group=group, **values) for group,values in sorted(totals.items())]


def replay(path):
    with open(path) as stream:
        return analyze(map(json.loads, stream))


if __name__ == '__main__':
    root = Path(sys.argv[1])
    with ProcessPoolExecutor(max_workers=7) as pool:
        groups = list(pool.map(replay, sys.argv[2:]))
    if len(groups) != 7 or any(not g for g in groups) or {g[0]['seed'] for g in groups} != SEEDS:
        raise ValueError('种子不全或重复')
    rows = [r for g in sorted(groups,key=lambda g:g[0]['seed']) for r in g]
    root.mkdir(parents=True, exist_ok=True)
    with gzip.GzipFile(root/'accounts.csv.gz', 'wb', mtime=0) as stream:
        with io.TextIOWrapper(stream, encoding='utf-8', newline='') as f:
            write(f,rows)
    with open(root/'summary.csv','w',newline='') as f:
        write(f,summary(rows))
