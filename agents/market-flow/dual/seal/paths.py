"""按分钟拍末封板状态，保留同股最近一次报价转换的邻接事件及账户。"""
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import json
from pathlib import Path
import sys


def identity(order):
    motive = order['motive']
    if isinstance(motive, str):
        return motive
    kind, = motive
    style = motive[kind].get('style') if isinstance(motive[kind], dict) else None
    return f'{kind}/{style}' if style else kind


class Book:
    def __init__(self):
        self.queue = 0
        self.upper = None
        self.changes = []
        self.sales = Counter()
        self.pending = []
        self.tick = 16

    def event(self, row):
        if row['type'] != 'tick':
            self.pending.append(row)
            return
        if self.tick != row['tick'] or self.tick > 252:
            raise ValueError('连续竞价拍重复或缺失')
        upper = row['upper']
        if self.upper is not None and upper != self.upper:
            raise ValueError('涨停价中途变更')
        self.upper = upper
        last = ('unknown', '', '', '', '', '')
        incoming = None
        candidate = last
        sealed = self.queue > 0
        for r in self.pending:
            kind = r['type']
            if kind == 'order':
                o = r['fact']['kind']['Submitted']
                last = (kind, int(o['account']), o['order'], identity(o), o['side'], '')
                incoming = o
            elif kind == 'cancel':
                c = r['fact']['kind']['Terminated']
                last = (kind, int(c['account']), c['order'], c['reason'], '', '')
            elif kind == 'trade':
                side = r['side']
                if side not in ('Buy', 'Sell'):
                    raise ValueError('缺少连续竞价主动方')
                who, oid = (r['seller'], r['sell_order']) if side == 'Sell' else (r['buyer'], r['buy_order'])
                if (incoming is None or incoming['order'] != oid or incoming['side'] != side
                        or int(incoming['account']) != who or r['qty'] <= 0):
                    raise ValueError('主动方与委托身份不符')
                style = identity(incoming)
                last = (kind, who, oid, style, side, r['qty'])
                if (self.changes and side == 'Sell' and r['price_cents'] == upper
                        and r['buyer'] != r['seller']):
                    self.sales[who, style] += r['qty']
            elif kind == 'quote':
                q = r['fact']['kind']['Quote']
                now = q['bid_cents'] is not None and int(q['bid_cents']) == upper and q['ask_cents'] is None
                if now != sealed:
                    candidate = last
                    sealed = now
                last = ('unknown', '', '', '', '', '')
            else:
                raise ValueError(kind)
        new = row['bids'][0][1] if row['bids'] and row['bids'][0][0] == upper and not row['asks'] else 0
        if bool(new) != sealed:
            raise ValueError('最新报价与拍末盘口不符')
        if bool(self.queue) != sealed:
            action = ('reseal' if self.changes else 'seal') if sealed else 'open'
            source, account, order, motive, side, trade_qty = candidate
            self.changes.append(dict(tick=self.tick, action=action, prior_queue=self.queue,
                                     queue=new, upper=upper, last=row['last_cents'],
                                     source=source, account=account, order=order, motive=motive,
                                     side=side, trade_qty=trade_qty))
        self.queue = new
        self.tick += 1
        self.pending.clear()


def replay(path):
    with open(path) as f:
        rows = map(json.loads, f)
        head = next(rows)
        if head['type'] != 'start' or head['version'] != 1 or head['ticks_per_minute'] != 1:
            raise ValueError('需要完整分钟日志')
        books = defaultdict(Book)
        for r in rows:
            if r['seed'] != head['seed']:
                raise ValueError('种子不同')
            if r['type'] == 'end':
                if next(rows, None) is not None:
                    raise ValueError('终止标记后仍有记录')
                break
            if r['phase'] == 'Continuous':
                b = books[r['date'], r['code']]
                if r['tick'] != b.tick:
                    raise ValueError('当前盘口事件所属分钟不符')
                b.event(r)
        else:
            raise ValueError('日志被截断')
    days = {d for d, _ in books}
    if (len(days) != head['days'] or set(books) != {(d, c) for d in days for c in head['codes']}
            or any(b.tick != 253 or b.pending for b in books.values())):
        raise ValueError('股票日不完整')
    return head['seed'], books


if __name__ == '__main__':
    dest = Path(sys.argv[1])
    with ProcessPoolExecutor(max_workers=14) as pool:
        samples = list(pool.map(replay, sys.argv[2:]))
    if not samples or len({s for s, _ in samples}) != len(samples):
        raise ValueError('无样本或重复种子')
    with (dest / 'paths.csv').open('w') as a, (dest / 'sales.csv').open('w') as b:
        changes = csv.writer(a, lineterminator='\n')
        sales = csv.writer(b, lineterminator='\n')
        changes.writerow('seed date code tick action prior_queue queue upper last source account order motive side trade_qty'.split())
        sales.writerow('seed date code seller motive shares'.split())
        for seed, books in sorted(samples):
            for (date, code), book in sorted(books.items()):
                for change in book.changes:
                    changes.writerow([seed, date, code, *change.values()])
                for (who, motive), qty in sorted(book.sales.items()):
                    sales.writerow([seed, date, code, who, motive, qty])
