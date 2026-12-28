"""至少五连跌后的主动买入。按连续竞价成交方向反查买单真实动机。"""
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import json
import io
from statistics import median
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'requote' / 'flow'))
sys.path.insert(0, str(ROOT / 'research'))
from flow import Day
from windows import load, summary, write

PRIMARY = {7, 13, 42, 89, 503, 607, 709}
VERIFY = set(range(1001, 1008))


def opportunities(rows):
    streak = 0
    for i, r in enumerate(rows):
        if streak >= 5:
            yield i, streak, 'zero' if not r['qty'] else 'up' if r['close'] > r['prev'] else 'not_up'
        streak = streak + 1 if r['qty'] and r['close'] < r['prev'] else 0


def classify(motive):
    if motive is None:
        return 'unknown', '', '', ''
    if isinstance(motive, str):
        return motive, '', '', ''
    (kind, detail), = motive.items()
    if kind == 'Retail':
        return kind, detail['style'], detail['action'], detail['reason']
    if kind == 'Hot':
        return kind, detail['style'], '', ''
    if kind == 'InstitutionPlan':
        score = detail['opinion']['signal_score_bp']
        return kind, '', detail['opinion']['source'], 'positive' if score > 0 else 'negative' if score < 0 else 'flat'
    raise ValueError(f'未知委托动机 {motive}')


class Book(Day):
    def __init__(self):
        super().__init__()
        self.labels = {}
        self.qty = self.external = self.active = self.self_qty = 0
        self.groups = defaultdict(Counter)
        self.ids = defaultdict(set)
        self.owners = defaultdict(set)

    def submit(self, tick, fact):
        super().submit(tick, fact)
        if fact['side'] == 'Buy':
            self.labels[fact['order']] = classify(fact['motive'])

    def trade(self, row):
        active = row['side']
        if (active not in ('Buy','Sell') if row['phase'] == 'Continuous' else active is not None):
            raise ValueError('成交方向与阶段不一致')
        super().trade(row)
        qty = row['qty']
        self.qty += qty
        if row['buyer'] == row['seller']:
            self.self_qty += qty
        elif row['phase'] == 'Continuous':
            self.external += qty
            if active == 'Buy':
                self.active += qty
                key = self.labels[row['buy_order']]
                self.groups[key].update(qty=qty, first_hour=qty if row['tick'] <= 75 else 0)
                self.ids[key].add(row['buy_order'])
                self.owners[key].add(row['buyer'])

    def details(self):
        for key, counts in sorted(self.groups.items()):
            kind, style, action, reason = key
            yield dict(kind=kind, style=style, action=action, reason=reason,
                       buyers=len(self.owners[key]), orders=len(self.ids[key]), **counts)


def replay(path):
    books = defaultdict(Book)
    with path.open() as f:
        rows = map(json.loads, f)
        h = next(rows)
        if (h['type'],h['version'],h['ticks_per_minute'],h['days']) != ('start',1,1,25):
            raise ValueError('需要 25 日分钟档')
        seed = h['seed']
        for row in rows:
            if row['seed'] != seed:
                raise ValueError('跨种子')
            if row['type'] == 'end':
                if next(rows, None) is not None:
                    raise ValueError('结束后仍有事件')
                break
            book = books[row['code'],row['date']]
            book.event(row)
            if row['type'] == 'tick' and row['tick'] == 255:
                book.close = row['bar']['close']
                if row['bar']['volume'] != book.qty:
                    raise ValueError('收盘量与逐笔数量不符')
        else:
            raise ValueError('日志不完整')
    if any(b.tick != 256 for b in books.values()):
        raise ValueError('分钟不完整')
    return seed, {(code, date): (b.qty,b.close,b.external,b.active,b.self_qty,list(b.details()))
                  for (code,date), b in books.items()}


def analyze(root, tag, verify):
    seeds = PRIMARY | VERIFY if verify else PRIMARY
    groups = ['original', 'hold'] if verify else ['original']
    daily = [row for group in groups for row in load(root, tag, group)]
    list(summary(daily))
    paths = list((root / f'{tag}-trace').glob('*.jsonl'))
    if verify:
        paths.extend((root / f'{tag}-rqverify').glob('*.jsonl'))
    with ProcessPoolExecutor(max_workers=len(seeds)) as pool:
        results = list(pool.map(replay, paths))
    books = dict(results)
    if len(results) != len(seeds) or set(books) != seeds:
        raise ValueError('日志种子集合不符')
    series = defaultdict(list)
    for row in daily:
        seed, code = row['seed'], row['code']
        if seed in seeds:
            values = books[seed][code,row['date']]
            if values[:2] != (row['qty'],row['close']):
                raise ValueError('逐笔与日线不符')
            series[seed,code].append(row)
    if any(len(days) != 125 for days in books.values()):
        raise ValueError('股票日不完整')
    windows, details = [], []
    for (seed,code), sample in sorted(series.items()):
        sample.sort(key=lambda r:r['date'])
        for i, streak, result in opportunities(sample):
            day = sample[i]
            qty, close, external, active, same, records = books[seed][code,day['date']]
            key = dict(seed=seed,code=code,date=day['date'],result=result)
            windows.append(dict(**key,streak=streak,prev=day['prev'],close=close,qty=qty,
                                self_qty=same,external=external,active=active))
            details.extend(dict(**key, **r) for r in records)
    return windows, details


def report(folder):
    """只使用股票日和买方分表，复算各组总量及按股票日计算的中位数。"""
    def identity(row):
        return row['seed'], row['date'], row['code'], row['result']

    with (folder / 'windows.csv').open() as f:
        days = {}
        for row in csv.DictReader(f):
            key = identity(row)
            if key in days or not 0 <= int(row['active']) <= int(row['external']) <= int(row['qty']) - int(row['self_qty']):
                raise ValueError('重复股票日或成交量不守恒')
            days[key] = Counter(external=int(row['external']),active=int(row['active']))
    with (folder / 'buyers.csv').open() as f:
        for row in csv.DictReader(f):
            qty, early = int(row['qty']), int(row['first_hour'])
            if not 0 <= early <= qty:
                raise ValueError('首小时成交超过当日')
            kind = row['kind']
            day = days[identity(row)]
            day.update({'total':qty, kind:qty, 'first':early, 'first_'+kind:early})
    if any(d['total'] != d['active'] for d in days.values()):
        raise ValueError('主动买入与动机分表不符')
    groups = defaultdict(list)
    for (seed, date, code, result), values in days.items():
        for name in ('all', code, 'primary' if int(seed) in PRIMARY else 'verify'):
            groups[name,result].append(values)
    out = io.StringIO()
    fields = ('external','active','InstitutionPlan','InstitutionIntraday','Retail','Hot',
              'first','first_InstitutionPlan')
    rows = []
    for (name,result), sample in sorted(groups.items()):
        rows.append(dict(group=name,result=result,n=len(sample),
                         no_active=sum(d['active']==0 for d in sample),
                         **{k:sum(d[k] for d in sample) for k in fields},
                         plan_days=sum(d['InstitutionPlan']>0 for d in sample),
                         plan_median=median(d['InstitutionPlan'] for d in sample),
                         first_plan_median=median(d['first_InstitutionPlan'] for d in sample)))
    write(out, rows)
    return out.getvalue()


if __name__ == '__main__':
    if len(sys.argv) != 5 or sys.argv[4] not in ('primary', 'both'):
        raise SystemExit('用法：dip.py 输出目录 数据根目录 版本 primary或both')
    output = Path(sys.argv[1])
    result = analyze(Path(sys.argv[2]), sys.argv[3], sys.argv[4] == 'both')
    output.mkdir(exist_ok=True,parents=True)
    for name, data in zip(('windows','buyers'),result):
        with (output / f'{name}.csv').open('w', newline='') as f:
            write(f, data)
    (output / 'summary.csv').write_text(report(output))
