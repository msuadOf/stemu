"""复用 R31 的离线分时模板，按逐笔顺序补成交价和对手账户。"""

import json
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r31.lab import cards  # noqa: E402

CASES = [
    (
        "keep",
        16,
        7,
        1,
        "300260",
        10,
        "散户 · 原因与方向",
        "首拍 58 户原想加仓 30,000 股，原股评分 −286。基线改报卖 2,300 股，日终未成。保留原意后目标缩到加仓 15,000 股，报买 2,300 股，开盘集合以 36.72 元买到 1,300 股。",
    ),
    (
        "guard",
        316,
        7,
        1,
        "600610",
        172,
        "散户 · 等到成交",
        "第 17 拍 72 户原本观望，复核后报买 400 股。提高预算使报价从 203.26 到 203.30 元，到达时卖一已空。基线未成，右图第 172 拍才被 510 户主动卖中。",
    ),
    (
        "combo",
        316,
        2018,
        20,
        "300260",
        131,
        "散户 · 两项叠加后断档",
        "同日仅保留意图成交 24,600 股，仅改变预算成交 52,700 股。组合路径全天 237 个连续竞价拍末都缺买一，只在第 131 拍成交 2,100 股。两边此前已经分叉。",
    ),
    (
        "exit_noval",
        316,
        7,
        1,
        "600101",
        26,
        "机构 · 评分翻正后仍卖",
        "第 11 拍 523 户综合分 −3,169，计划卖出全部 1,858,536 股。第 26 拍已回升到 +3,040，旧计划仍报卖 6,700 股，主动卖给 522 户 2,400 股。",
    ),
    (
        "ext_book",
        16,
        13,
        8,
        "300260",
        231,
        "游资 · 扣掉自己的余单",
        "第 231 拍，526 户在 11.39 元的 29,300 股是唯一买盘。基线撤买后反手卖，右图扣掉本人余量后保留原单，本拍接到 528 户卖出的 4,600 股。",
    ),
    (
        "ext_book",
        16,
        2001,
        21,
        "300260",
        40,
        "游资 · 下档还有买家",
        "530 户独占 24.96 元的买一。扣本人后外部买一为 24.95 元，仍决定卖出 9,700 股。基线当拍未成，右图向 17 户主动卖出 2,300 股。",
    ),
    (
        "ext_book",
        16,
        13,
        22,
        "300260",
        227,
        "游资 · 失去最后一笔买单",
        "两边全天 237 个连续竞价拍末都缺买一，游资均无申报。基线仅 257 户在第 227 拍主动买入 1,300 股。右图全天零成交，没有最新成交线。",
    ),
    (
        "review",
        16,
        89,
        8,
        "002156",
        93,
        "机构 · 价差两端交替成交",
        "右图第 93 拍 335 户先后买入 300 和 2,000 股，450 户随后卖出 1,200 股。三笔执行前的买卖一均为 25.16 和 25.42 元。本日该股无复核撤报。",
    ),
    (
        "keep",
        316,
        503,
        1,
        "600610",
        141,
        "散户 · 否决后旧单仍成交",
        "2 户第 73 拍挂买 300 股，第 139 拍再次想买 4,300 股，却被 −3,215 分否决。旧买单没有撤回，第 141 拍仍以 203.04 元接到 510 户卖出的 300 股。",
    ),
]


def legs(lines, day, stock, points):
    rows = [
        r
        for r in lines
        if r.startswith(f"O,{day},") and int(r.split(",", 4)[3]) == stock
    ]
    out = cards.trace(rows, day, stock, points)
    index = {p[0]: i for i, p in enumerate(points)}
    offset = [0] * len(out)
    last = {}
    for line in rows:
        r = line.split(",")
        if r[4] == "N":
            continue
        i = index[int(r[2])]
        price = int(r[12])
        last[i] = price
        if r[4] != "A":
            out[i][offset[i]].extend([price, int(r[9 if r[4] == "B" else 8])])
            offset[i] += 1
    if any(points[i][1] != px for i, px in last.items()):
        raise ValueError("拍末成交价格不符")
    return out


def load(job):
    root, v, a, s, d, c = job
    folder = (root.parent / "astra-r31" if v == "review" else root) / v
    _, charts = cards.read((folder, a, s, 25))
    day = charts[s, d, c]
    with (folder / f"arm-{a}" / f"{s}.log").open() as f:
        day["legs"] = legs(f, d, cards.CODES.index(c), day["pts"])
    return day


def main(root, out):
    jobs = [
        (root, v, a, s, d, c) for name, a, s, d, c, *_ in CASES for v in ("base", name)
    ]
    print(f"{len(jobs)} 路对账", flush=True)
    with ProcessPoolExecutor(len(jobs)) as p:
        results = list(p.map(load, jobs))
    pairs = []
    for i, case in enumerate(CASES):
        left, right = results[2 * i : 2 * i + 2]
        if left["date"] != right["date"] or [p[0] for p in left["pts"]] != [
            p[0] for p in right["pts"]
        ]:
            raise ValueError(case)
        pairs.append([case, left, right])
    html = (
        Path(cards.__file__).with_name("cards.html").read_text().replace("R31", "R32")
    )
    for old, new in [
        (
            'sole:"保留唯一自有买单"',
            'keep:"保留原始意图",combo:"意图与预算组合",ext_book:"重算外部承接",exit_noval:"无估值减仓"',
        ),
        ("[id,r,n]", "[id,r,n,px,other]"),
        (
            '+qty(Math.abs(n))+"</span>"',
            '+qty(Math.abs(n))+" 股 × "+money(px)+" 元（对手 "+other+"）</span>"',
        ),
        ("从开局起只改变一项机制", "从开局起按选项改变机制"),
        ("__DATA__", json.dumps(pairs, separators=(",", ":"))),
    ]:
        if html.count(old) != 1:
            raise ValueError(f"模板已变化 {old[:40]}")
        html = html.replace(old, new)
    if len(html.encode()) >= 2_000_000:
        raise ValueError("图廊过大")
    out.mkdir()
    (out / "index.html").write_text(html)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
