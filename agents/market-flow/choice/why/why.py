"""重放研究补丁的运行时评估。以账户本人抵达报价入口为分母。"""
import csv
import gzip
import io
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
SEEDS = (7, 13, 42, 89, 503, 607, 709)
CODES = ('000812','002156','300260','600101','600610')
REASONS = set("""Closed Terminal InFlight NoRemaining IntradayDropAcceleration RiskPressure
AdverseSelection Withdraw NoGrant NoRoutableQty NoDepthQty ZeroQty OwnConflict SubmitAuction
SubmitCross SubmitPassive Cancel SameSidePatience OppositeQuoteProbe UrgentProtectedLimit
ExistingQuoteMatches QueuePriorityLost PauseRequested PendingReconsideration EmptyBook
IncompleteBook NoLegalPriceWithinProtection InsufficientBudget""".split())


def window(tick):
    t = (tick - 1) % 255 + 1
    return ('auction' if t <= 15 or t > 252 else 'first' if t <= 75 else
            'second' if t <= 135 else 'later')


def events(rows, strict=True):
    reviews = {}
    plans = defaultdict(dict)
    for line in rows:
        tag, t, account, field, side, reason = line.strip().split(',')
        tick, owner, stock = int(t), int(account), int(field)
        if not (1 <= tick <= 25*255 and 501 <= owner <= 525):
            raise ValueError(f'时钟或账户异常 {line}')
        key = tick, owner
        if tag == 'C':
            if key in reviews or (side, reason) != ('All', 'Review') or not 0 <= stock <= 5:
                raise ValueError(f'报价入口计数异常 {line}')
            reviews[key] = stock
            continue
        if not 0 <= stock < len(CODES) or side not in ('Buy','Sell'):
            raise ValueError(f'股票或方向异常 {line}')
        if tag == 'F' and reason == 'Completed':
            yield tick, owner, stock, reason if side == 'Buy' else 'SellCompleted'
        elif tag == 'Q' and reason in REASONS and stock not in plans[key]:
            plans[key][stock] = reason if side == 'Buy' else 'SellPlan'
        else:
            raise ValueError(f'重复或无效的计划记录 {line}')
    if strict:
        if not reviews or plans.keys() - reviews.keys():
            raise ValueError('计划缺少账户评估入口')
        for key, expected in reviews.items():
            if len(plans[key]) != expected:
                raise ValueError(f'账户评估遗漏或多计计划 {key}')
            for stock in range(len(CODES)):
                if stock not in plans[key]:
                    plans[key][stock] = 'NoPlan'
    for (tick, owner), branch in plans.items():
        for stock, reason in branch.items():
            yield tick, owner, stock, reason


def collect(rows):
    return Counter((window(t), s, reason) for t, _, s, reason in events(rows, strict=False))


def per_seed(args):
    root, seed = args
    with (root / f'{seed}.csv').open() as source:
        daily = list(csv.DictReader(source))
    dates = sorted({row['date'] for row in daily})
    if len(dates) != 25 or len(daily) != 125 or {(r['seed'],r['date'],r['code']) for r in daily} != {
            (str(seed), d, c) for d in dates for c in CODES}:
        raise ValueError('日历缺失或重复')
    with (root / f'{seed}.log').open() as source:
        counts = Counter((seed, dates[(t-1)//255], owner, CODES[s], window(t), reason)
                         for t, owner, s, reason in events(source))
    if {key[1] for key in counts} != set(dates):
        raise ValueError('缺少完整交易日')
    return counts


def archive(root):
    with ProcessPoolExecutor(max_workers=7) as pool:
        data = list(pool.map(per_seed, [(root, s) for s in SEEDS]))
    # 临时目录与分表同一文件系统，避免并行复核读取尚未写完的 gzip。
    with TemporaryDirectory(dir=HERE) as tmp:
        path = Path(tmp) / 'decisions.csv.gz'
        write_archive(path, data)
        path.replace(HERE / path.name)


def write_archive(path, data):
    with gzip.GzipFile(path, 'wb', mtime=0) as binary:
        with io.TextIOWrapper(binary, encoding='utf-8', newline='') as dest:
            out = csv.writer(dest, lineterminator='\n')
            out.writerow('seed date account code window reason n'.split())
            for counts in data:
                out.writerows((*key, n) for key,n in sorted(counts.items()))


if __name__ == '__main__':
    archive(Path(sys.argv[1]))
