"""仅比较相同种子、股票、日期都封涨的两条路径，按各自前收计算振幅。"""
import csv
import gzip
import sys


def paired(rows):
    samples = {'rqfull': {}, 'lsseal': {}}
    for r in rows:
        if r['variant'] not in samples:
            continue
        sample = samples[r['variant']]
        key = (int(r['seed']), r['date'], r['code'])
        if key in sample:
            raise ValueError('重复股票日')
        sample[key] = r
    base, trial = samples.values()
    if not base or base.keys() != trial.keys():
        raise ValueError('两组股票日不完整')
    for key in sorted(base):
        pair = base[key], trial[key]
        if all(int(r['sealed_ticks']) > 0 for r in pair):
            for r in pair:
                amp = ''
                if r['after_low']:
                    amp = round(100 * (int(r['post_break_high']) - int(r['after_low'])) / int(r['prev']), 6)
                yield [*key, r['variant'], r['reopened'], r['post_seal_upper_qty'], r['upper_inst'], amp]


if __name__ == '__main__':
    with gzip.open(sys.argv[1], 'rt') as source:
        result = list(paired(csv.DictReader(source)))
    writer = csv.writer(sys.stdout, lineterminator='\n')
    writer.writerow('seed date code variant reopened post_seal_upper_qty upper_inst post_amp_pct'.split())
    writer.writerows(result)
