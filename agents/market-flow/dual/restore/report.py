"""每组标注可完整观察的五分钟窗口数，首个补单来源按全部耗尽事件计算。"""
import csv
import sys


def metrics(rows):
    full = [r for r in rows if int(r['tick']) <= 247]
    result = dict(n=len(rows), full=len(full))
    for k in ('quote', 'price', 'external', 'maker'):
        result[k + '0'] = sum(r[k] == '0' for r in rows)
        result[k + '5'] = sum(r[k] != '' and int(r[k]) <= 5 for r in full)
        result[k + '_day'] = sum(r[k] != '' for r in rows)
    for source in ('InstitutionIntraday', 'InstitutionPlan', 'Retail', 'Hot'):
        result[source] = sum(r['source'] == source for r in rows)
    return result


if __name__ == '__main__':
    with open(sys.argv[1]) as f:
        events = list(csv.DictReader(f))
    if not events:
        raise ValueError('无耗尽事件')
    result = [dict(state=state, **metrics([e for e in events if e['state'] == state]))
              for state in sorted({r['state'] for r in events})]
    out = csv.DictWriter(sys.stdout, fieldnames=list(result[0]), lineterminator='\n')
    out.writeheader()
    out.writerows(result)
