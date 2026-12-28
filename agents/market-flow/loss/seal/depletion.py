"""从已核验的封板转换表定位主动卖单，只累计该单主动扫掉的涨停价股数。"""
import csv
from dataclasses import dataclass
import json
from pathlib import Path
import sys


@dataclass
class Sale:
    order: int
    seller: int
    qty: int
    tick: int
    upper: int
    fills: int = 0
    hit: int = 0
    last: int = 0
    other: int = 0
    terminated: int = 0
    reason: str = ''

    def close(self, termination):
        qty = int(termination['qty'])
        if self.reason or int(termination['account']) != self.seller or not 0 < qty == self.unsettled:
            raise ValueError('终止数量或归属不一致')
        self.terminated = qty
        self.reason = termination['reason']

    @property
    def rest(self):
        return self.qty - self.hit

    @property
    def unsettled(self):
        return self.rest - self.other - self.terminated

    def trade(self, row):
        if row['sell_order'] != self.order or row['seller'] != self.seller:
            raise ValueError('开板委托归属不一致')
        if not 0 < row['qty'] <= self.unsettled:
            raise ValueError('成交数量异常')
        if row['side'] != 'Sell' or row['price_cents'] != self.upper:
            self.other += row['qty']
            return
        if row['tick'] != self.tick:
            raise ValueError('主动卖出成交拍或数量异常')
        self.fills += 1
        self.hit += row['qty']
        self.last = row['qty']


def collect(root, changes):
    targets = {(r['seed'], r['date'], r['code'], int(r['order'])): r for r in changes
               if r['action'] == 'open' and r['source'] == 'trade' and r['side'] == 'Sell'}
    found = {}
    for seed in sorted({key[0] for key in targets}):
        with (root / f'{seed}.jsonl').open() as tape:
            for line in tape:
                row = json.loads(line)
                if str(row['seed']) != seed:
                    raise ValueError('种子不符')
                kind = row['type']
                if kind == 'order':
                    order = row['fact']['kind']['Submitted']
                    oid = order['order']
                elif kind == 'cancel':
                    termination = row['fact']['kind']['Terminated']
                    oid = termination['order']
                elif kind == 'trade':
                    oid = row['sell_order']
                else:
                    continue
                key = seed, row['date'], row['code'], oid
                if key not in targets:
                    continue
                event = targets[key]
                if kind == 'order':
                    if (key in found or order['side'] != 'Sell' or row['tick'] != int(event['tick'])
                            or int(order['account']) != int(event['account'])):
                        raise ValueError('开板委托与报价转换不一致')
                    found[key] = Sale(oid, int(order['account']), int(order['qty']),
                                      row['tick'], int(event['upper']))
                elif kind == 'cancel':
                    found[key].close(termination)
                else:
                    found[key].trade(row)
    for key, event in targets.items():
        sale = found[key]
        if sale.last != int(event['trade_qty']):
            raise ValueError('主动卖单最后一笔与转换邻接记录不符')
        if sale.unsettled:
            raise ValueError('开板委托未完整结算')
        yield [*key, sale.tick, sale.seller, event['motive'], event['prior_queue'], sale.qty,
               sale.fills, sale.hit, sale.last, sale.rest, sale.other, sale.terminated, sale.reason]


if __name__ == '__main__':
    with Path(sys.argv[2]).open() as source:
        rows = list(collect(Path(sys.argv[1]), csv.DictReader(source)))
    writer = csv.writer(sys.stdout, lineterminator='\n')
    writer.writerow('seed date code order tick seller motive prior_queue qty fills hit last uncounted other terminated reason'.split())
    writer.writerows(rows)
